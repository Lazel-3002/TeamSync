//! Screen sharing and call recording (port of renderer.js L11507-11690 and
//! getVideoConstraints/limitVideoBitrate).
//!
//! Electron's desktopCapturer source list is gone: WebView2 shows its own
//! screen/window picker from `getDisplayMedia`, so the share modal now only
//! offers the "share system audio" choice and a button that opens it.

use crate::i18n::{t, tv};
use crate::settings::{USER_SHARE_SYSTEM_AUDIO_KEY, USER_STREAM_FPS_KEY, USER_STREAM_PREVIEWS_KEY};
use crate::{dom, js, rtc, state, storage, video};
use serde_json::json;
use std::cell::{Cell, RefCell};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::*;

/// Kaydın karıştırıcısı. Düğümler burada tutulur: çöp toplayıcı alırsa ses kesilir.
struct Mix {
    ctx: AudioContext,
    dest: MediaStreamAudioDestinationNode,
    nodes: Vec<(String, MediaStreamAudioSourceNode)>,
}

thread_local! {
    static MIX: RefCell<Option<Mix>> = const { RefCell::new(None) };
    static STARTING: Cell<bool> = const { Cell::new(false) };
}

/// Ekran seçici açık: ikinci bir paylaşım başlatılmaz.
pub fn is_share_starting() -> bool {
    STARTING.with(|s| s.get())
}

/// Paylaşılan tüm ekran mı? Tek pencere paylaşılırken denetim verilmez: fare
/// konumu ekranın tamamına göre uygulanır, başka pencerelere tıklanırdı.
pub fn shares_whole_screen() -> bool {
    let Some(stream) = state::with(|s| s.screen_stream.clone()) else { return false };
    let track = stream.get_video_tracks().get(0);
    if js::is_nullish(&track) {
        return false;
    }
    let surface = js::call(&track, "getSettings", &[]).ok().and_then(|s| js::get_str(&s, "displaySurface"));
    // Bildirmeyen sürümde eskisi gibi izin verilir.
    surface.is_none_or(|s| s.is_empty() || s == "monitor")
}

fn quality() -> String {
    dom::by_id_as::<HtmlSelectElement>("quality-select").map(|s| s.value()).unwrap_or_default()
}

/// (width, height, fps) ideals for the selected quality.
pub fn video_constraints() -> (u32, u32, u32) {
    match quality().as_str() {
        "high" => (1920, 1080, 60),
        "low" => (854, 480, 15),
        _ => (1280, 720, 30),
    }
}

pub fn limit_video_bitrate(sender: &RtcRtpSender) {
    let max = match quality().as_str() {
        "high" => 4_000_000,
        "low" => 500_000,
        _ => 1_500_000,
    };
    let Ok(params) = js::call(sender.as_ref(), "getParameters", &[]) else { return };
    let enc = js::get(&params, "encodings");
    let arr = if enc.is_instance_of::<js_sys::Array>() && js_sys::Array::from(&enc).length() > 0 {
        js_sys::Array::from(&enc)
    } else {
        let a = js_sys::Array::of1(&js::obj());
        js::set(&params, "encodings", a.clone());
        a
    };
    js::set(&arr.get(0), "maxBitrate", max);
    let sender = sender.clone();
    dom::spawn(async move {
        if let Err(e) = js::call_async(sender.as_ref(), "setParameters", &[params]).await {
            crate::warn!("Bitrate limit error: {}", js::js_err(e));
        }
    });
}

pub async fn show_share_modal() {
    if is_share_starting() {
        return;
    }
    let Some(wrap) = dom::by_id("sources") else { return };
    let previews = storage::get(USER_STREAM_PREVIEWS_KEY).as_deref() != Some("0");
    // Varsayılan KAPALI: sistem sesi, uygulamanın çaldığı katılımcı seslerini de
    // yakalar; açıkken herkes kendi sesini yankı olarak duyar.
    if let Some(a) = dom::input("share-audio") {
        a.set_checked(storage::get(USER_SHARE_SYSTEM_AUDIO_KEY).as_deref() == Some("1"));
    }
    wrap.set_inner_html("");
    let div = dom::create("div");
    div.set_class_name(if previews { "src" } else { "src preview-hidden" });
    div.set_inner_html(&format!(
        r#"<div class="source-preview-placeholder"><span>▣</span><small>{}</small></div><div>{}</div>"#,
        dom::esc(&t("share.pickerHint")),
        dom::esc(&t("share.chooseSource"))
    ));
    dom::on_el(&div, "click", |_| {
        dom::class_id("share-modal", "hidden", true);
        dom::spawn(start_screen_share());
    });
    let _ = wrap.append_child(&div);
    dom::class_id("share-modal", "hidden", false);
}

fn attach_video(stream: &MediaStream) -> HtmlVideoElement {
    let v: HtmlVideoElement = dom::create("video").unchecked_into();
    v.set_src_object(Some(stream));
    v.set_autoplay(true);
    v.set_muted(true);
    js::set(v.as_ref(), "playsInline", true);
    v
}

pub async fn start_screen_share() {
    let room = state::with(|s| s.room.clone());
    if room.is_empty() || STARTING.with(|s| s.replace(true)) {
        return;
    }
    let r = try_start(&room).await;
    STARTING.with(|s| s.set(false));
    if let Err(e) = r {
        // Seçici "Vazgeç" ile kapatıldı: hata değildir. (Sistem izni yoksa ileti "by system" der.)
        let message = js::get_str(&e, "message").unwrap_or_default();
        if js::get_str(&e, "name").as_deref() == Some("NotAllowedError") && !message.contains("system") {
            return;
        }
        crate::modals::alert(&tv("share.failed", &[("error", &js::js_err(e))]));
    }
}

async fn try_start(room: &str) -> Result<(), JsValue> {
    // Yarım kalmış eski yakalama ezilmeden durdurulur.
    if let Some(old) = state::with_mut(|s| s.screen_stream.take()) {
        crate::audio::stop_stream(&old);
    }
    let (w, h, ideal_fps) = video_constraints();
    let share_audio = dom::checked("share-audio");
    let preferred = storage::get(USER_STREAM_FPS_KEY).and_then(|v| v.parse::<u32>().ok()).filter(|v| *v > 0).unwrap_or(ideal_fps);
    let fps = if state::with(|s| s.game_mode) { 15 } else { preferred.clamp(15, 60) };
    let c = DisplayMediaStreamConstraints::new();
    // restrictOwnAudio: destekleyen sürüm bu sayfanın kendi sesini yakalamaz.
    c.set_audio(&if share_audio { crate::jsobj! { "restrictOwnAudio" => true } } else { JsValue::FALSE });
    c.set_video(&crate::jsobj! {
        "width" => crate::jsobj! { "ideal" => w },
        "height" => crate::jsobj! { "ideal" => h },
        "frameRate" => crate::jsobj! { "ideal" => fps, "max" => fps }
    });
    let md = dom::window().navigator().media_devices()?;
    let stream: MediaStream = JsFuture::from(md.get_display_media_with_constraints(&c)?).await?.dyn_into()?;
    // Seçici açıkken odadan çıkıldıysa yakalama hemen bırakılır: yoksa sonraki
    // odada herkese giderdi.
    if state::with(|s| s.room != room) {
        crate::audio::stop_stream(&stream);
        return Ok(());
    }
    let track: MediaStreamTrack = stream.get_video_tracks().get(0).dyn_into()?;
    // The user may have unticked audio in the picker: then there is none.
    let audio_track = stream.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>().ok();
    state::with_mut(|s| s.screen_stream = Some(Clone::clone(&stream)));
    // Uzaktan kontrol hangi ekranın paylaşıldığını bilmeli (ikinci ekran, tek pencere).
    let shared: MediaStreamTrack = Clone::clone(&track);
    dom::spawn(async move {
        crate::bridge::set_shared_track(Some(&shared)).await;
    });
    for (_, p) in state::peers() {
        let pc = p.borrow().pc.clone();
        if let Some(sender) = pc.as_ref().and_then(rtc::video_sender) {
            let (t2, s2) = (Clone::clone(&track), sender.clone());
            dom::spawn(async move {
                match JsFuture::from(s2.replace_track(Some(&t2))).await {
                    Ok(_) => limit_video_bitrate(&s2),
                    Err(e) => crate::error!("replaceTrack: {}", js::js_err(e)),
                }
            });
        }
        // Same pre-opened sender + replaceTrack pattern; old clients → false.
        if let Some(a) = &audio_track {
            rtc::send_screen_audio_to_peer(&p, Some(Clone::clone(a)));
        }
    }
    state::with_mut(|s| s.is_sharing = true);
    dom::class_id("share", "off", true);
    rtc::broadcast(json!({ "type": "sharing", "sharing": true, "audio": audio_track.is_some() }));
    // Muted locally: the sharer hears system audio from their own speakers.
    video::add_video_card("self", &format!("{} ({})", state::my_name(), t("common.you")), &attach_video(&stream), true);
    // Yalnızca HÂLÂ etkin olan paylaşımın bitişi paylaşımı durdurur.
    let own = stream.id();
    let cb = Closure::<dyn FnMut()>::new(move || {
        if state::with(|s| s.screen_stream.as_ref().is_some_and(|x| x.id() == own)) {
            stop_screen_share();
        }
    });
    track.set_onended(Some(cb.as_ref().unchecked_ref()));
    cb.forget();
    Ok(())
}

pub fn stop_screen_share() {
    let (was_sharing, stream) = state::with_mut(|s| (std::mem::replace(&mut s.is_sharing, false), s.screen_stream.take()));
    if let Some(s) = &stream {
        crate::audio::stop_stream(s);
    }
    if !was_sharing && stream.is_none() {
        return;
    }
    let blank = state::with(|s| s.local_stream.clone()).and_then(|l| l.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>().ok());
    for (_, p) in state::peers() {
        let pc = p.borrow().pc.clone();
        if let Some(sender) = pc.as_ref().and_then(rtc::video_sender) {
            let _ = sender.replace_track(blank.as_ref());
        }
        // The screen-audio transceiver stays (no renegotiation next time).
        rtc::send_screen_audio_to_peer(&p, None);
    }
    crate::control::on_share_stopped();
    dom::spawn(async {
        crate::bridge::set_shared_track(None).await;
    });
    dom::class_id("share", "off", false);
    rtc::broadcast(json!({ "type": "sharing", "sharing": false }));
    video::remove_video_card("self", true);
}

/// MediaRecorder only records the FIRST audio track of a stream, so mic and
/// all peers are mixed into one track first.
pub fn start_recording() {
    // Önceki kaydın dosyası yazılırken yenisi başlarsa parçaları ona karışırdı.
    if state::with(|s| s.is_recording || s.recorder.is_some()) {
        return;
    }
    let Some(local) = state::with(|s| s.local_stream.clone()) else { return };
    close_mix();
    let mixed = (|| -> Option<MediaStream> {
        let ctx = AudioContext::new().ok()?;
        let Ok(dest) = ctx.create_media_stream_destination() else {
            let _ = ctx.close();
            return None;
        };
        let out = dest.stream();
        MIX.with(|m| *m.borrow_mut() = Some(Mix { ctx, dest, nodes: Vec::new() }));
        let add = |t: JsValue| {
            if let Ok(t) = t.dyn_into::<MediaStreamTrack>() {
                recording_add_track(&t);
            }
        };
        local.get_audio_tracks().iter().for_each(add);
        for (_, p) in state::peers() {
            let src = {
                let p = p.borrow();
                p.mic_chain.raw.clone().or_else(|| p.mic_chain.el.as_ref().and_then(|e| e.src_object()))
            };
            if let Some(s) = src {
                s.get_audio_tracks().iter().for_each(add);
            }
        }
        Some(out)
    })();
    let stream = mixed.unwrap_or_else(|| MediaStream::new_with_tracks(&local.get_audio_tracks()).unwrap_or(Clone::clone(&local)));
    let opts = MediaRecorderOptions::new();
    opts.set_mime_type("audio/webm;codecs=opus");
    let rec = match MediaRecorder::new_with_media_stream_and_media_recorder_options(&stream, &opts) {
        Ok(r) => r,
        Err(e) => {
            close_mix();
            crate::modals::alert(&tv("rec.failed", &[("error", &js::js_err(e))]));
            return;
        }
    };
    let on_data = Closure::<dyn FnMut(BlobEvent)>::new(|e: BlobEvent| {
        if let Some(b) = e.data().filter(|b| b.size() > 0.0) {
            state::with_mut(|s| s.recorded_chunks.push(b));
        }
    });
    rec.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));
    on_data.forget();
    let on_stop = Closure::<dyn FnMut()>::new(|| {
        let chunks = state::with_mut(|s| {
            s.recorder = None;
            s.recording_stream = None;
            std::mem::take(&mut s.recorded_chunks)
        });
        let parts = js_sys::Array::new();
        for c in chunks {
            parts.push(&c);
        }
        let bag = BlobPropertyBag::new();
        bag.set_type("audio/webm");
        if let Ok(blob) = Blob::new_with_blob_sequence_and_options(&parts, &bag) {
            let url = crate::util::object_url(&blob);
            let a: HtmlAnchorElement = dom::create("a").unchecked_into();
            a.set_href(&url);
            a.set_download(&format!("record-{}.webm", dom::now() as i64));
            a.click();
            // The download reads the blob asynchronously; revoke later.
            dom::set_timeout(60_000, move || crate::util::revoke_url(&url));
        }
        close_mix();
    });
    rec.set_onstop(Some(on_stop.as_ref().unchecked_ref()));
    on_stop.forget();
    if let Err(e) = rec.start_with_time_slice(1000) {
        close_mix();
        crate::modals::alert(&tv("rec.failed", &[("error", &js::js_err(e))]));
        return;
    }
    state::with_mut(|s| {
        s.recorded_chunks.clear();
        s.recording_stream = Some(stream);
        s.recorder = Some(rec);
        s.is_recording = true;
        s.rec_start = dom::now();
    });
    dom::class_id("rec", "rec", true);
}

/// Kayıt sürerken gelen ses parçası da kayda girer: sonradan katılanlar ve
/// değiştirilen mikrofon. Kayıt yoksa bir şey yapmaz.
pub fn recording_add_track(track: &MediaStreamTrack) {
    if track.kind() != "audio" {
        return;
    }
    let id = track.id();
    MIX.with(|m| {
        let mut m = m.borrow_mut();
        let Some(m) = m.as_mut().filter(|m| m.nodes.iter().all(|(n, _)| *n != id)) else { return };
        let node = MediaStream::new_with_tracks(&js_sys::Array::of1(track)).and_then(|ms| m.ctx.create_media_stream_source(&ms));
        if let Ok(node) = node {
            if node.connect_with_audio_node(&m.dest).is_ok() {
                m.nodes.push((id, node));
            }
        }
    });
}

fn close_mix() {
    if let Some(m) = MIX.with(|m| m.borrow_mut().take()) {
        let _ = m.ctx.close();
    }
}

pub fn stop_recording() {
    let rec = state::with_mut(|s| {
        if !s.is_recording {
            return None;
        }
        s.is_recording = false;
        s.recorder.clone()
    });
    if let Some(r) = rec {
        let _ = r.stop();
        dom::class_id("rec", "rec", false);
    }
}
