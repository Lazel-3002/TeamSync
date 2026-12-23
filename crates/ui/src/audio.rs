//! Local microphone pipeline (port of setupLocalAudio / applyRoomNoiseSuppression /
//! setupVUMeter / applySpeakerTo / setupDeviceList and js/rnnoise-noise-suppression.js).
//!
//! Graph: mic → vuAnalyser
//!            → gate gain → mic-volume gain → [RNNoise worklet | HP80 → LP12k →
//!              compressor → gain | direct] → MediaStreamDestination (+ uiAnalyser)
//!
//! The RNNoise denoiser is the Rust `teamsync-rnnoise` crate compiled to a
//! standalone wasm and run inside `rnnoise/worklet.js`.

use crate::i18n::t;
use crate::settings;
use crate::{dom, js, state, storage, toast};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::*;

const PROCESSOR_NAME: &str = "teamsync-rnnoise";
const WORKLET_URL: &str = "rnnoise/worklet.js";
const WASM_URL: &str = "rnnoise/teamsync_rnnoise.wasm";

#[derive(Default, Clone, Copy)]
pub struct SetupOptions {
    pub force_system_suppression: bool,
    /// Odaya giriş: mikrofon açılamıyorsa hata yerine sessiz parça kullanılır.
    pub allow_silent: bool,
}

#[derive(Default)]
struct Local {
    gate_ctx: Option<AudioContext>,
    vu_analyser: Option<AnalyserNode>,
    ui_analyser: Option<AnalyserNode>,
    gate_gain: Option<GainNode>,
    raw_mic: Option<MediaStream>,
    /// Keeps every node of the current graph reachable.
    nodes: Vec<AudioNode>,
    wasm: Option<js_sys::ArrayBuffer>,
    fallback_notified: bool,
    speaking_locally: bool,
    echo_shield: bool,
    applying: bool,
    device_change_hooked: bool,
    /// Odaya mikrofonsuz girildi: ses parçası sessiz bir yer tutucu.
    mic_missing: bool,
    speaker_toast_at: f64,
}

thread_local! {
    static L: RefCell<Local> = RefCell::new(Local::default());
    static VU: dom::Interval = const { dom::Interval::new() };
    static MIC_RETURN: dom::Timer = const { dom::Timer::new() };
    static DEVICE_LIST: dom::Timer = const { dom::Timer::new() };
}

const GATE_HOLD_MS: f64 = 250.0;

pub fn gate_ctx() -> Option<AudioContext> {
    L.with(|l| l.borrow().gate_ctx.clone())
}
pub fn vu_analyser() -> Option<AnalyserNode> {
    L.with(|l| l.borrow().vu_analyser.clone())
}
pub fn raw_mic_stream() -> Option<MediaStream> {
    L.with(|l| l.borrow().raw_mic.clone())
}
pub fn is_speaking_locally() -> bool {
    L.with(|l| l.borrow().speaking_locally)
}
pub fn echo_shield() -> bool {
    L.with(|l| l.borrow().echo_shield)
}
pub fn set_echo_shield(on: bool) {
    L.with(|l| l.borrow_mut().echo_shield = on);
}

fn ctx_open(ctx: &AudioContext) -> bool {
    ctx.state() != AudioContextState::Closed
}

pub fn resume_if_suspended(ctx: &AudioContext) {
    if ctx.state() == AudioContextState::Suspended {
        if let Ok(p) = ctx.resume() {
            dom::spawn(async move {
                let _ = JsFuture::from(p).await;
            });
        }
    }
}

pub fn stop_stream(s: &MediaStream) {
    for t in s.get_tracks().iter() {
        if let Ok(t) = t.dyn_into::<MediaStreamTrack>() {
            t.stop();
        }
    }
}

fn set_tracks_enabled(s: &MediaStream, audio_only: bool, on: bool) {
    let tracks = if audio_only { s.get_audio_tracks() } else { s.get_tracks() };
    for t in tracks.iter() {
        if let Ok(t) = t.dyn_into::<MediaStreamTrack>() {
            t.set_enabled(on);
        }
    }
}

// ---------------------------------------------------------------- RNNoise

fn can_compile_wasm() -> bool {
    let bytes = js_sys::Uint8Array::from(&[0u8, 97, 115, 109, 1, 0, 0, 0][..]);
    match js_sys::WebAssembly::Module::new(&bytes) {
        Ok(_) => true,
        Err(e) => {
            crate::warn!("WebAssembly compilation blocked (CSP wasm-unsafe-eval missing?): {}", js::js_err(e));
            false
        }
    }
}

pub fn rnnoise_supported() -> bool {
    let w = js::global();
    !js::get(&w, "AudioWorkletNode").is_undefined() && !js::get(&w, "WebAssembly").is_undefined() && can_compile_wasm()
}

async fn load_wasm() -> Result<js_sys::ArrayBuffer, JsValue> {
    if let Some(b) = L.with(|l| l.borrow().wasm.clone()) {
        return Ok(b);
    }
    let resp: Response = JsFuture::from(dom::window().fetch_with_str(WASM_URL)).await?.dyn_into()?;
    if !resp.ok() {
        return Err(JsValue::from_str(&format!("RNNoise WASM could not be loaded ({})", resp.status())));
    }
    let buf: js_sys::ArrayBuffer = JsFuture::from(resp.array_buffer()?).await?.dyn_into()?;
    L.with(|l| l.borrow_mut().wasm = Some(buf.clone()));
    Ok(buf)
}

async fn create_noise_filter(ctx: &AudioContext, on_error: impl FnMut(Event) + 'static) -> Result<AudioWorkletNode, JsValue> {
    if !rnnoise_supported() {
        return Err(JsValue::from_str("AudioWorklet is not supported on this system"));
    }
    if (ctx.sample_rate() - 48000.0).abs() > 0.5 {
        return Err(JsValue::from_str(&format!("RNNoise needs 48 kHz (got {} Hz)", ctx.sample_rate())));
    }
    let wasm = load_wasm().await?;
    // addModule once per context; the flag lives on the context object itself.
    if !js::get_bool(ctx.as_ref(), "__tsRnnoise").unwrap_or(false) {
        let worklet = ctx.audio_worklet()?;
        JsFuture::from(worklet.add_module(WORKLET_URL)?).await?;
        js::set(ctx.as_ref(), "__tsRnnoise", true);
    }
    let opts = AudioWorkletNodeOptions::new();
    opts.set_number_of_inputs(1);
    opts.set_number_of_outputs(1);
    opts.set_output_channel_count(&js::arr([JsValue::from(1)]));
    opts.set_channel_count(1);
    opts.set_channel_count_mode(ChannelCountMode::Explicit);
    opts.set_processor_options(Some(&crate::jsobj! { "wasmBinary" => wasm }.unchecked_into()));
    let node = AudioWorkletNode::new_with_options(ctx, PROCESSOR_NAME, &opts)?;
    let cb = Closure::<dyn FnMut(Event)>::new(on_error);
    node.set_onprocessorerror(Some(cb.as_ref().unchecked_ref()));
    cb.forget();
    Ok(node)
}

fn release_filter(node: &AudioWorkletNode) {
    if let Ok(port) = node.port() {
        let _ = port.post_message(&JsValue::from_str("destroy"));
    }
    let _ = node.disconnect();
}

// ------------------------------------------------------------ local audio

fn audio_constraints(device: Option<&str>, system_processing: bool) -> MediaTrackConstraints {
    let c = MediaTrackConstraints::new();
    if let Some(id) = device {
        c.set_device_id(&crate::jsobj! { "exact" => id });
    }
    c.set_echo_cancellation(&JsValue::TRUE);
    c.set_noise_suppression(&crate::jsobj! { "ideal" => system_processing });
    c.set_auto_gain_control(&crate::jsobj! { "ideal" => system_processing });
    js::set(c.as_ref(), "sampleRate", crate::jsobj! { "ideal" => 48000 });
    // AEC is only reliable on mono capture in Chromium (crbug 1071108).
    c.set_channel_count(&crate::jsobj! { "ideal" => 1 });
    c
}

async fn get_user_media_audio(c: &MediaTrackConstraints) -> Result<MediaStream, JsValue> {
    let md = dom::window().navigator().media_devices()?;
    let mc = MediaStreamConstraints::new();
    mc.set_audio(c.as_ref());
    let s = JsFuture::from(md.get_user_media_with_constraints(&mc)?).await?;
    s.dyn_into::<MediaStream>()
}

fn new_gate_ctx() -> AudioContext {
    let o = AudioContextOptions::new();
    o.set_sample_rate(48000.0);
    o.set_latency_hint(&JsValue::from_str("interactive"));
    AudioContext::new_with_context_options(&o).or_else(|_| AudioContext::new()).expect("AudioContext")
}

fn release_current_filter() {
    if let Some(node) = state::with_mut(|s| s.rnnoise_filter_node.take()) {
        release_filter(&node);
    }
}

/// Builds (or rebuilds) the processed microphone stream and swaps it into
/// every peer connection. Boxed so the RNNoise fallback can recurse.
pub fn setup_local_audio(opts: SetupOptions) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        if let Err(e) = setup_local_audio_inner(opts).await {
            crate::error!("setupLocalAudio: {}", js::js_err(e));
        }
    })
}

fn mic_track(raw: &MediaStream) -> Option<MediaStreamTrack> {
    raw.get_audio_tracks().get(0).dyn_into().ok()
}

fn is_current_raw(raw: &MediaStream) -> bool {
    raw_mic_stream().is_some_and(|r| r == *raw)
}

async fn rebuild_local_audio() -> Result<(), JsValue> {
    setup_local_audio_inner(SetupOptions::default()).await?;
    setup_vu_meter();
    Ok(())
}

/// USB/Bluetooth kulaklık çıkarılınca ya da yeniden bağlanınca mikrofon parçası
/// 'ended' olur ve karşı taraf hiçbir şey duymaz: zincir yeniden kurulur, yeni
/// parça bağlantılara replaceTrack ile verilir. (Kendi `stop()` çağrılarımız
/// 'ended' tetiklemez.)
fn watch_mic_ended(raw: &MediaStream) {
    hook_device_changes();
    let Some(track) = mic_track(raw) else { return };
    let raw = Clone::clone(raw);
    dom::on_el(track.as_ref(), "ended", move |_| {
        let raw = Clone::clone(&raw);
        dom::spawn(async move {
            dom::sleep(800).await;
            for attempt in 1..=5 {
                if !is_current_raw(&raw) || !crate::room::in_room() {
                    return;
                }
                crate::warn!("microphone stopped, reopening (attempt {attempt})");
                match rebuild_local_audio().await {
                    Ok(()) => return,
                    Err(e) => crate::warn!("microphone could not be reopened: {}", js::js_err(e)),
                }
                dom::sleep(2000 * attempt).await;
            }
        });
    });
}

/// Aygıt listesi değişti: hoparlör yeniden uygulanır, listeler tazelenir; kayıtlı
/// mikrofon geri geldiyse ya da elde çalışan mikrofon yoksa zincir kurulur.
fn hook_device_changes() {
    if L.with(|l| std::mem::replace(&mut l.borrow_mut().device_change_hooked, true)) {
        return;
    }
    let Ok(md) = dom::window().navigator().media_devices() else { return };
    dom::on_el(md.as_ref(), "devicechange", |_| {
        apply_speaker_to_all();
        DEVICE_LIST.with(|t| t.set(600, || dom::spawn(fill_device_lists())));
        MIC_RETURN.with(|t| t.set(1000, || dom::spawn(return_to_wanted_mic())));
    });
}

async fn return_to_wanted_mic() {
    if !crate::room::in_room() {
        return;
    }
    let Some(raw) = raw_mic_stream() else { return };
    let missing = L.with(|l| l.borrow().mic_missing);
    let track = mic_track(&raw);
    let dead = missing || track.as_ref().is_none_or(|t| t.ready_state() == MediaStreamTrackState::Ended);
    let devices = enumerate_devices().await;
    let mics = || devices.iter().filter(|d| d.kind() == MediaDeviceKind::Audioinput);
    if dead {
        if mics().next().is_none() {
            return;
        }
    } else {
        let wanted = wanted_mic();
        let current = track.map(|t| js::get_str(&t.get_settings(), "deviceId").unwrap_or_default()).unwrap_or_default();
        if wanted.is_empty() || wanted == "default" || current == wanted || !mics().any(|d| d.device_id() == wanted) {
            return;
        }
    }
    if !is_current_raw(&raw) {
        return;
    }
    if let Err(e) = rebuild_local_audio().await {
        crate::warn!("could not switch to the saved microphone: {}", js::js_err(e));
    }
}

fn wanted_mic() -> String {
    let shown = dom::by_id_as::<HtmlSelectElement>("mic-select").map(|s| s.value()).unwrap_or_default();
    settings::active_mic_device_id(&shown)
}

/// Same as `setup_local_audio` but reports getUserMedia failures.
pub async fn try_setup_local_audio(opts: SetupOptions) -> Result<(), JsValue> {
    setup_local_audio_inner(opts).await
}

async fn setup_local_audio_inner(opts: SetupOptions) -> Result<(), JsValue> {
    let force_system = opts.force_system_suppression;
    let (generation, previous_local, use_ai) = state::with_mut(|s| {
        s.audio_setup_generation += 1;
        (s.audio_setup_generation, s.local_stream.clone(), s.use_ai)
    });
    let current = move || state::with(|s| s.audio_setup_generation) == generation;

    release_current_filter();
    state::with_mut(|s| {
        s.rnnoise_active = false;
        s.rnnoise_status = if use_ai { if force_system { "fallback" } else { "loading" } } else { "off" }.into();
    });
    let (old_ctx, old_raw) = L.with(|l| {
        let l = l.borrow();
        (l.gate_ctx.clone(), l.raw_mic.clone())
    });
    if let Some(c) = old_ctx.filter(ctx_open) {
        let _ = c.close();
    }
    if let Some(c) = state::with(|s| s.audio_ctx.clone()).filter(ctx_open) {
        let _ = c.close();
    }
    if let Some(r) = old_raw {
        stop_stream(&r);
    }

    let selected_mic = wanted_mic();
    let mut use_rnnoise = use_ai && !force_system && rnnoise_supported();
    if use_ai && !use_rnnoise && !force_system {
        state::with_mut(|s| s.rnnoise_status = "fallback".into());
        let first = L.with(|l| !std::mem::replace(&mut l.borrow_mut().fallback_notified, true));
        if first {
            toast::warn(&t("toast.rnnoiseUnsupported"));
        }
    }
    if !current() {
        return Ok(());
    }

    let system_processing = use_ai && !use_rnnoise;
    let mut opened = get_user_media_audio(&audio_constraints((!selected_mic.is_empty()).then_some(selected_mic.as_str()), system_processing)).await;
    if opened.is_err() && !selected_mic.is_empty() {
        // Seçili mikrofon şu an açılamıyor: bu aramada varsayılan kullanılır ama
        // seçim SİLİNMEZ; aygıt geri gelince ona dönülür.
        opened = get_user_media_audio(&audio_constraints(None, system_processing)).await;
    }
    if !current() {
        if let Ok(raw) = &opened {
            stop_stream(raw);
        }
        return Ok(());
    }
    if let (Err(e), false) = (&opened, opts.allow_silent) {
        return Err(e.clone());
    }

    let ctx = new_gate_ctx();
    resume_if_suspended(&ctx);
    // Mikrofonu olmayan biri de odaya girip dinleyebilsin: sessiz bir parça
    // bağlantının ses/görüntü satırlarını yine doğru sırada kurar.
    let (raw, missing) = match opened {
        Ok(raw) => (raw, false),
        Err(e) => {
            crate::warn!("no microphone, joining silently: {}", js::js_err(e));
            (ctx.create_media_stream_destination()?.stream(), true)
        }
    };
    if missing {
        use_rnnoise = false;
        toast::warn(&t("toast.micMissing"));
    }
    L.with(|l| {
        let mut l = l.borrow_mut();
        l.raw_mic = Some(Clone::clone(&raw));
        l.gate_ctx = Some(ctx.clone());
        l.mic_missing = missing;
    });
    watch_mic_ended(&raw);
    let src = ctx.create_media_stream_source(&raw)?;
    let vu = ctx.create_analyser()?;
    vu.set_fft_size(512);
    src.connect_with_audio_node(&vu)?;
    let gate = ctx.create_gain()?;
    src.connect_with_audio_node(&gate)?;
    let mic_vol = ctx.create_gain()?;
    mic_vol.gain().set_value(settings::read_percent_preference(settings::USER_MIC_VOLUME_KEY, 100) as f32 / 100.0);
    gate.connect_with_audio_node(&mic_vol)?;
    L.with(|l| {
        let mut l = l.borrow_mut();
        l.vu_analyser = Some(vu.clone());
        l.gate_gain = Some(gate.clone());
    });
    state::with_mut(|s| s.mic_volume_gain_node = Some(mic_vol.clone()));

    let dest = ctx.create_media_stream_destination()?;
    let mut nodes: Vec<AudioNode> = vec![src.clone().into(), vu.clone().into(), gate.clone().into(), mic_vol.clone().into(), dest.clone().into()];
    let last: AudioNode;

    if use_rnnoise {
        let on_error = move |_e: Event| {
            crate::error!("RNNoise runtime error");
            // 'loading' counts too: the worklet's async wasm setup can fail
            // before the status reads 'active'; swallowing that would leave a
            // filter producing silence forever.
            if !current() {
                return;
            }
            let st = state::with(|s| s.rnnoise_status.clone());
            if st != "active" && st != "loading" {
                return;
            }
            state::with_mut(|s| s.rnnoise_status = "fallback".into());
            toast::warn(&t("toast.rnnoiseStopped"));
            dom::set_timeout(0, move || {
                if current() {
                    dom::spawn(setup_local_audio(SetupOptions { force_system_suppression: true, ..Default::default() }));
                }
            });
        };
        match create_noise_filter(&ctx, on_error).await {
            Ok(node) => {
                if !current() {
                    release_filter(&node);
                    stop_stream(&raw);
                    let _ = ctx.close();
                    return Ok(());
                }
                mic_vol.connect_with_audio_node(&node)?;
                node.connect_with_audio_node(&dest)?;
                nodes.push(node.clone().into());
                last = node.clone().into();
                state::with_mut(|s| {
                    s.rnnoise_filter_node = Some(node);
                    s.rnnoise_active = true;
                    s.rnnoise_status = "active".into();
                });
            }
            Err(e) => {
                crate::warn!("RNNoise filter failed to start; falling back to system suppression: {}", js::js_err(e));
                stop_stream(&raw);
                let _ = ctx.close();
                state::with_mut(|s| s.rnnoise_status = "fallback".into());
                let first = L.with(|l| !std::mem::replace(&mut l.borrow_mut().fallback_notified, true));
                if first {
                    toast::warn(&t("toast.rnnoiseStartFailed"));
                }
                if current() {
                    setup_local_audio(SetupOptions { force_system_suppression: true, ..opts }).await;
                }
                return Ok(());
            }
        }
    } else if use_ai {
        let hp = ctx.create_biquad_filter()?;
        hp.set_type(BiquadFilterType::Highpass);
        hp.frequency().set_value(80.0);
        let lp = ctx.create_biquad_filter()?;
        lp.set_type(BiquadFilterType::Lowpass);
        lp.frequency().set_value(12000.0);
        let comp = ctx.create_dynamics_compressor()?;
        comp.threshold().set_value(-24.0);
        comp.knee().set_value(30.0);
        comp.ratio().set_value(4.0);
        comp.attack().set_value(0.01);
        comp.release().set_value(0.25);
        let g = ctx.create_gain()?;
        g.gain().set_value(1.0);
        mic_vol.connect_with_audio_node(&hp)?;
        hp.connect_with_audio_node(&lp)?;
        lp.connect_with_audio_node(&comp)?;
        comp.connect_with_audio_node(&g)?;
        g.connect_with_audio_node(&dest)?;
        nodes.extend([hp.into(), lp.into(), comp.into(), g.clone().into()]);
        last = g.into();
    } else {
        mic_vol.connect_with_audio_node(&dest)?;
        last = mic_vol.clone().into();
    }
    let processed = dest.stream();
    state::with_mut(|s| s.processed_stream = Some(Clone::clone(&processed)));

    // A disabled 1×1 canvas track keeps a video m-line available for later
    // renegotiation-free replaceTrack (camera/screen).
    let canvas: HtmlCanvasElement = dom::create("canvas").unchecked_into();
    canvas.set_width(1);
    canvas.set_height(1);
    let final_stream = MediaStream::new()?;
    for tr in processed.get_audio_tracks().iter() {
        final_stream.add_track(tr.unchecked_ref());
    }
    if let Ok(cs) = js::call(canvas.as_ref(), "captureStream", &[]) {
        let cs: MediaStream = cs.unchecked_into();
        if let Ok(vt) = cs.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>() {
            vt.set_enabled(false);
            final_stream.add_track(&vt);
        }
    }
    state::with_mut(|s| s.local_stream = Some(Clone::clone(&final_stream)));

    let ui = ctx.create_analyser()?;
    ui.set_fft_size(512);
    last.connect_with_audio_node(&ui)?;
    nodes.push(ui.clone().into());
    L.with(|l| {
        let mut l = l.borrow_mut();
        l.ui_analyser = Some(ui);
        l.nodes = nodes;
    });

    if let Ok(track) = final_stream.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>() {
        let mut waits = Vec::new();
        for (_, p) in state::peers() {
            let pc = p.borrow().pc.clone();
            let Some(pc) = pc else { continue };
            for sender in pc.get_senders().iter() {
                let sender: RtcRtpSender = sender.unchecked_into();
                if sender.track().is_some_and(|t| t.kind() == "audio") {
                    waits.push(JsFuture::from(sender.replace_track(Some(&track))));
                    break;
                }
            }
        }
        for w in waits {
            let _ = w.await;
        }
    }

    if let Some(prev) = previous_local {
        if prev != final_stream {
            stop_stream(&prev);
        }
    }
    if let Some(track) = mic_track(&final_stream) {
        crate::screen::recording_add_track(&track); // süren kayıt yeni parçayla devam etsin
    }
    if !state::with(|s| s.mic_enabled) {
        set_tracks_enabled(&final_stream, true, false);
        set_tracks_enabled(&raw, true, false);
    }
    Ok(())
}

/// Closes the microphone graph (on leaving the room).
pub fn teardown_local_audio() {
    VU.with(|v| v.clear());
    let (raw, ctx) = L.with(|l| {
        let mut l = l.borrow_mut();
        l.vu_analyser = None;
        l.ui_analyser = None;
        l.gate_gain = None;
        l.nodes.clear();
        l.speaking_locally = false;
        l.mic_missing = false;
        (l.raw_mic.take(), l.gate_ctx.take())
    });
    if let Some(r) = raw {
        stop_stream(&r);
    }
    release_current_filter();
    let (actx, remote) = state::with_mut(|s| {
        s.rnnoise_active = false;
        s.rnnoise_status = "off".into();
        s.mic_volume_gain_node = None;
        (s.audio_ctx.take(), s.remote_audio_ctx.take())
    });
    for c in [ctx, actx, remote].into_iter().flatten() {
        if ctx_open(&c) {
            let _ = c.close();
        }
    }
}

/// Settings mic test teardown: drops the analyser graph but leaves room state.
pub fn close_preview_graph() {
    VU.with(|v| v.clear());
    let (raw, ctx) = L.with(|l| {
        let mut l = l.borrow_mut();
        l.vu_analyser = None;
        l.ui_analyser = None;
        l.gate_gain = None;
        l.nodes.clear();
        (l.raw_mic.take(), l.gate_ctx.take())
    });
    if let Some(c) = ctx.filter(ctx_open) {
        let _ = c.close();
    }
    if let Some(r) = raw {
        stop_stream(&r);
    }
}

/// Founder toggle: rebuild the chain and replaceTrack without dropping calls.
/// Rapid toggles coalesce; the last requested value always wins.
pub async fn apply_room_noise_suppression(enabled: bool) {
    let changed = state::with_mut(|s| std::mem::replace(&mut s.use_ai, enabled) != enabled);
    dom::set_checked("founder-noise-suppression", enabled);
    let active = || state::with(|s| !s.room.is_empty() && s.local_stream.is_some());
    if !active() {
        return;
    }
    // Ayar değişmediyse ve mikrofon sağlamsa zincire dokunulmaz: aramadayken
    // Ayarlar'da herhangi bir şeyi kaydetmek sesi kısa süre kesiyordu. Yedek
    // filtredeyken yeniden denenir.
    let live = raw_mic_stream().and_then(|r| mic_track(&r)).is_some_and(|t| t.ready_state() == MediaStreamTrackState::Live);
    if !changed && live && state::with(|s| s.rnnoise_status != "fallback") {
        return;
    }
    if L.with(|l| std::mem::replace(&mut l.borrow_mut().applying, true)) {
        return;
    }
    while active() {
        let requested = state::with(|s| s.use_ai);
        setup_local_audio(SetupOptions::default()).await;
        if requested == state::with(|s| s.use_ai) {
            break;
        }
    }
    L.with(|l| l.borrow_mut().applying = false);
}

// --------------------------------------------------------------- VU meter

fn level_pct(an: &AnalyserNode, buf: &mut Vec<u8>) -> (f64, f64) {
    let n = an.frequency_bin_count() as usize;
    if buf.len() != n {
        buf.resize(n, 0);
    }
    an.get_byte_frequency_data(buf);
    let sum: f64 = buf.iter().map(|&v| (v as f64) * (v as f64)).sum();
    let rms = (sum / n.max(1) as f64).sqrt();
    let ratio = rms / 255.0;
    let db = 20.0 * if ratio == 0.0 { 0.0001f64 } else { ratio }.log10();
    let pct = ((db + 60.0) * 100.0 / 60.0).clamp(0.0, 100.0);
    (db, pct)
}

#[derive(Default)]
struct VuCache {
    data: Vec<u8>,
    ui_data: Vec<u8>,
    last_bar: i32,
    last_muted: Option<bool>,
    last_db: String,
    last_gate_target: f32,
    last_gate_node: Option<GainNode>,
    gate_hold_until: f64,
    last_meter: i32,
    last_ui_active: bool,
}

/// Noise gate + level meter. MUST stay on setInterval, never rAF: rAF stops
/// while minimised/behind a game and a gate frozen at 0 makes you inaudible.
pub fn setup_vu_meter() {
    if vu_analyser().is_none() {
        return;
    }
    let vu_bar = dom::by_id("vu");
    let vu_text = dom::by_id("vu-text");
    let mut c = VuCache { last_bar: -1, last_gate_target: -1.0, last_meter: -1, last_ui_active: true, ..Default::default() };
    let update = move || {
        let (vu, ui, gate, ctx) = L.with(|l| {
            let l = l.borrow();
            (l.vu_analyser.clone(), l.ui_analyser.clone(), l.gate_gain.clone(), l.gate_ctx.clone())
        });
        let Some(vu) = vu else { return };
        let (db, pct) = level_pct(&vu, &mut c.data);
        let (test_active, threshold, speaking_peers, ui_active) =
            state::with(|s| (s.settings_mic_test_active, s.mic_threshold, !s.speaking_peers.is_empty(), s.ui_active));
        if test_active {
            let m = pct.round() as i32;
            if m != c.last_meter {
                c.last_meter = m;
                settings::update_settings_mic_meter(pct);
            }
        } else if c.last_meter != -1 {
            c.last_meter = -1;
            settings::update_settings_mic_meter(0.0);
        }
        // Kapı kapanmadan önce kısa süre bekler: hece sonları kesilmesin.
        let now = dom::now();
        if pct > threshold {
            c.gate_hold_until = now + GATE_HOLD_MS;
        }
        let speaking = now < c.gate_hold_until;
        // Echo shield: duck the mic while someone else talks (their audio may
        // leak from our speakers); loud barge-in is not ducked.
        let echo_duck = echo_shield() && speaking_peers && pct < threshold + 15.0;
        if let (Some(gate), Some(ctx)) = (gate, ctx) {
            if ctx_open(&ctx) {
                // A suspended context freezes the gate at its last value.
                resume_if_suspended(&ctx);
                let target: f32 = if !speaking { 0.0 } else if echo_duck { 0.1 } else { 1.0 };
                if c.last_gate_node.as_ref() != Some(&gate) {
                    c.last_gate_node = Some(gate.clone());
                    c.last_gate_target = -1.0;
                }
                if target != c.last_gate_target {
                    c.last_gate_target = target;
                    let _ = gate.gain().set_target_at_time(target, ctx.current_time(), 0.05);
                }
            }
        }
        let actually = match ui {
            Some(ui) => level_pct(&ui, &mut c.ui_data).1 > 2.0,
            None => speaking,
        };
        let changed = L.with(|l| {
            let mut l = l.borrow_mut();
            let ch = l.speaking_locally != actually;
            l.speaking_locally = actually;
            ch
        });
        if changed {
            crate::users::update_user_ui("self");
        }
        if ui_active {
            if !c.last_ui_active {
                c.last_bar = -1;
                c.last_muted = None;
                c.last_db.clear();
            }
            if let Some(bar) = &vu_bar {
                let b = pct.round() as i32;
                if b != c.last_bar {
                    c.last_bar = b;
                    dom::set_style(bar, "width", &format!("{b}%"));
                }
                let muted = !speaking;
                if c.last_muted != Some(muted) {
                    c.last_muted = Some(muted);
                    dom::toggle_class(bar, "muted-bar", muted);
                }
            }
            if let Some(txt) = &vu_text {
                let s = format!("{:.0} dB", db);
                if s != c.last_db {
                    dom::set_text(txt, &s);
                    c.last_db = s;
                }
            }
        }
        c.last_ui_active = ui_active;
    };
    VU.with(|v| v.set(50, update));
}

// ------------------------------------------------------- output devices

/// Applies the chosen output device; '' = system default.
pub fn apply_speaker_to(el: &HtmlMediaElement) {
    if js::get(el.as_ref(), "setSinkId").is_undefined() {
        return;
    }
    let id = settings::active_speaker_device_id();
    let el = el.clone();
    dom::spawn(async move {
        let r = js::call_async(el.as_ref(), "setSinkId", &[JsValue::from_str(&id)]).await;
        if let Err(e) = r {
            crate::warn!("setSinkId failed, falling back to the default speaker: {}", js::js_err(e));
            if !id.is_empty() {
                // Seçim SİLİNMEZ: Bluetooth kulaklık yeniden bağlanırken kısa süre
                // görünmeyebilir; geri gelince 'devicechange' onu yeniden uygular.
                settings::clear_speaker_preview();
                let _ = js::call_async(el.as_ref(), "setSinkId", &[JsValue::from_str("")]).await;
                let now = dom::now();
                let due = L.with(|l| {
                    let mut l = l.borrow_mut();
                    let due = now - l.speaker_toast_at > 10_000.0;
                    if due {
                        l.speaker_toast_at = now;
                    }
                    due
                });
                if due {
                    toast::warn(&t("toast.audioDeviceNotFound"));
                }
            }
        }
    });
}

pub fn apply_speaker_to_all() {
    for el in dom::qsa("audio, video") {
        apply_speaker_to(el.unchecked_ref());
    }
}

pub async fn enumerate_devices() -> Vec<MediaDeviceInfo> {
    let Ok(md) = dom::window().navigator().media_devices() else { return Vec::new() };
    let Ok(p) = md.enumerate_devices() else { return Vec::new() };
    match JsFuture::from(p).await {
        Ok(list) => js_sys::Array::from(&list).iter().filter_map(|d| d.dyn_into().ok()).collect(),
        Err(_) => Vec::new(),
    }
}

fn select_has(sel: &HtmlSelectElement, v: &str) -> bool {
    let opts = sel.options();
    (0..opts.length()).any(|i| opts.item(i).and_then(|o| o.dyn_into::<HtmlOptionElement>().ok()).is_some_and(|o| o.value() == v))
}

/// Oda içindeki aygıt listeleri; kayıtlı aygıt şu an takılı olmasa da seçim silinmez.
async fn fill_device_lists() {
    let devices = enumerate_devices().await;
    for (id, kind, label, key) in [
        ("mic-select", MediaDeviceKind::Audioinput, "settings.defaultMicrophone", settings::USER_MIC_DEVICE_KEY),
        ("speaker-select", MediaDeviceKind::Audiooutput, "settings.defaultSpeaker", settings::USER_SPEAKER_DEVICE_KEY),
    ] {
        let saved = storage::get(key).unwrap_or_default();
        settings::fill_audio_device_select(dom::by_id_as::<HtmlSelectElement>(id).as_ref(), &devices, kind, &t(label), &saved);
    }
    settings::populate_settings_audio_devices().await;
}

pub async fn setup_device_list() {
    fill_device_lists().await;
    if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("mic-select") {
        let s2 = sel.clone();
        let cb = Closure::<dyn FnMut()>::new(move || {
            settings::clear_mic_preview();
            let v = s2.value();
            if v.is_empty() {
                storage::remove(settings::USER_MIC_DEVICE_KEY);
            } else {
                storage::set(settings::USER_MIC_DEVICE_KEY, &v);
            }
            if let Some(ss) = dom::by_id_as::<HtmlSelectElement>("user-mic-select") {
                if select_has(&ss, &v) {
                    ss.set_value(&v);
                }
            }
            dom::spawn(async {
                setup_local_audio(SetupOptions::default()).await;
                setup_vu_meter();
            });
        });
        sel.set_onchange(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }

    // Output device: echo usually comes from speakers leaking into the mic;
    // picking headphones here stops it.
    if let Some(spk) = dom::by_id_as::<HtmlSelectElement>("speaker-select") {
        let s2 = spk.clone();
        let cb = Closure::<dyn FnMut()>::new(move || {
            settings::clear_speaker_preview();
            let v = s2.value();
            if v.is_empty() {
                storage::remove(settings::USER_SPEAKER_DEVICE_KEY);
            } else {
                storage::set(settings::USER_SPEAKER_DEVICE_KEY, &v);
            }
            if let Some(ss) = dom::by_id_as::<HtmlSelectElement>("user-speaker-select") {
                if select_has(&ss, &v) {
                    ss.set_value(&v);
                }
            }
            apply_speaker_to_all();
            toast::info(&t("settings.deviceChanged"));
        });
        spk.set_onchange(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
        apply_speaker_to_all();
    }
    hook_device_changes();
}
