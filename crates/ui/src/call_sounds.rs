//! Arama sesleri (js/call-sounds.js): Ayarlar > Ses > "Arama sesleri".
//!
//! Gelen arama ("ring") ve çalma sesi ("ringback") için ayrı seçim: Web Audio
//! ile üretilen dört hazır ses, "Kendi sesim" (+ gelen için "Sessiz"). Kendi
//! ses dosyası YALNIZCA bu cihazda, IndexedDB `ts-call-sounds` içinde durur:
//! yüklenmez, gönderilmez, yedeğe girmez. Bütün ziller `sounds.rs` üzerinden
//! buraya gelir.

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc};
use crate::{dom, idb, js, jsobj, storage};
use std::cell::RefCell;
use std::rc::Rc;
use teamsync_core::pmedia::sniff_audio;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

const KEY_VOLUME: &str = "teamsync_call_sound_vol";
const MAX_BYTES: f64 = 2.0 * 1024.0 * 1024.0;
const MAX_SECONDS: f64 = 30.0;
const PREVIEW_MS: f64 = 5000.0;
const BUILTIN: [&str; 4] = ["normal", "soft", "classic", "digital"];
const EXTENSIONS: [&str; 10] = ["mp3", "ogg", "oga", "opus", "wav", "m4a", "aac", "mp4", "webm", "weba"];

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    In,
    Out,
}

impl Slot {
    fn id(self) -> &'static str {
        if self == Slot::In { "in" } else { "out" }
    }
    fn key(self) -> String {
        format!("teamsync_call_sound_{}", self.id())
    }
    fn of_row(row: &Element) -> Self {
        if dom::data(row, "csSlot").as_deref() == Some("out") { Slot::Out } else { Slot::In }
    }
}

#[derive(Clone)]
struct Meta {
    name: String,
    size: f64,
    duration: f64,
}

#[derive(Default)]
struct SlotState {
    meta: Option<Meta>,
    /// Çözülmüş ses önbelleği.
    buffer: Option<AudioBuffer>,
    msg: String,
    uploads: u32,
}

struct Session {
    id: u32,
    slot: Slot,
    sound: String,
    preview: bool,
    fallback: bool,
    timer: i32,
    stop_timer: i32,
    audio: Option<(AudioContext, GainNode)>,
    src: Option<AudioBufferSourceNode>,
}

#[derive(Default)]
struct Mem {
    session: Option<Session>,
    seq: u32,
    slots: [SlotState; 2],
    ctx: Option<AudioContext>,
    sink: Option<String>,
    db: Option<IdbDatabase>,
    warned: bool,
}

thread_local! {
    static MEM: RefCell<Mem> = RefCell::new(Mem::default());
}

fn mem<R>(f: impl FnOnce(&mut Mem) -> R) -> R {
    MEM.with(|m| f(&mut m.borrow_mut()))
}

fn slot_state<R>(slot: Slot, f: impl FnOnce(&mut SlotState) -> R) -> R {
    mem(|m| f(&mut m.slots[slot as usize]))
}

// ------------------------------------------------------------------ ayarlar

fn choice(slot: Slot) -> String {
    let v = storage::get(&slot.key()).unwrap_or_default();
    if BUILTIN.contains(&v.as_str()) || v == "custom" || (slot == Slot::In && v == "silent") {
        v
    } else {
        "normal".into()
    }
}

fn volume() -> f64 {
    match storage::get(KEY_VOLUME) {
        None => 80.0,
        Some(v) if v.trim().is_empty() => 0.0,
        Some(v) => v.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map_or(80.0, |n| n.round().clamp(0.0, 100.0)),
    }
}

fn set_volume(v: f64) {
    storage::set(KEY_VOLUME, &(v.round().clamp(0.0, 100.0) as i32).to_string());
    if let Some((_, master)) = mem(|m| m.session.as_ref().and_then(|s| s.audio.clone())) {
        master.gain().set_value((volume() / 100.0) as f32);
    }
}

// ------------------------------------------------------------- yerel depo

async fn db() -> Result<IdbDatabase, JsValue> {
    if let Some(d) = mem(|m| m.db.clone()) {
        return Ok(d);
    }
    let d = idb::open("ts-call-sounds", 1, |db, _| {
        let _ = db.create_object_store("files");
    })
    .await?;
    mem(|m| m.db = Some(d.clone()));
    Ok(d)
}

/// Kayıt: `{ name, size, duration, type, bytes, savedAt }`.
async fn load(slot: Slot) -> Option<JsValue> {
    let tx = db().await.ok()?.transaction_with_str("files").ok()?;
    let rec = idb::req(&tx.object_store("files").ok()?.get(&slot.id().into()).ok()?).await.ok()?;
    js::get(&rec, "bytes").is_instance_of::<js_sys::ArrayBuffer>().then_some(rec)
}

async fn write(f: impl FnOnce(&IdbObjectStore) -> Result<IdbRequest, JsValue>) -> Result<(), JsValue> {
    let tx = db().await?.transaction_with_str_and_mode("files", IdbTransactionMode::Readwrite)?;
    f(&tx.object_store("files")?)?;
    idb::done(&tx).await
}

/// Ses cihazı tutmayan bir bağlamda çözülür.
async fn decode(bytes: &js_sys::ArrayBuffer) -> Option<AudioBuffer> {
    let ctor: js_sys::Function = js::get(&js::global(), "OfflineAudioContext").dyn_into().ok()?;
    let args: js_sys::Array = [1.0, 1.0, 44_100.0].iter().map(|n| JsValue::from_f64(*n)).collect();
    let off = js_sys::Reflect::construct(&ctor, &args).ok()?;
    // decodeAudioData verilen tamponu boşaltır: kopyası gider.
    js::call_async(&off, "decodeAudioData", &[bytes.slice(0).into()]).await.ok()?.dyn_into().ok()
}

async fn custom_buffer(slot: Slot) -> Option<AudioBuffer> {
    if let Some(b) = slot_state(slot, |s| s.buffer.clone()) {
        return Some(b);
    }
    let bytes = js::get(&load(slot).await?, "bytes").dyn_into::<js_sys::ArrayBuffer>().ok()?;
    let buf = decode(&bytes).await?;
    slot_state(slot, |s| s.buffer = Some(buf.clone()));
    Some(buf)
}

// -------------------------------------------------------- dosya doğrulama

fn mb(n: f64) -> String {
    let text = format!("{:.1}", n / 1_048_576.0);
    // Ondalık ayracı arayüz diline göre.
    let comma = String::from(js_sys::Number::from(1.5).to_locale_string(&crate::i18n::lang())).contains(',');
    if comma { text.replace('.', ",") } else { text }
}

async fn store_custom(slot: Slot, file: &File) -> Result<(), String> {
    if file.size() > MAX_BYTES {
        return Err(tv("callSounds.errSize", &[("size", &mb(file.size()))]));
    }
    let bytes: js_sys::ArrayBuffer = js::await_promise(file.array_buffer()).await.ok().and_then(|b| b.dyn_into().ok()).ok_or_else(|| t("callSounds.errSave"))?;
    let head = js_sys::Uint8Array::new_with_byte_offset_and_length(&bytes, 0, bytes.byte_length().min(16)).to_vec();
    let ext = file.name().rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let kind = sniff_audio(&head).filter(|_| EXTENSIONS.contains(&ext.as_str())).ok_or_else(|| t("callSounds.errType"))?;
    let buf = decode(&bytes).await.filter(|b| b.duration() > 0.0).ok_or_else(|| t("callSounds.errDecode"))?;
    if buf.duration() > MAX_SECONDS + 0.05 {
        return Err(t("callSounds.errLong"));
    }
    let meta = Meta { name: file.name().chars().take(120).collect(), size: file.size(), duration: buf.duration() };
    let rec = jsobj! {
        "name" => meta.name.as_str(), "size" => meta.size, "duration" => meta.duration,
        "type" => kind, "bytes" => bytes, "savedAt" => dom::now()
    };
    write(|s| s.put_with_key(&rec, &slot.id().into())).await.map_err(|_| t("callSounds.errSave"))?;
    slot_state(slot, |s| {
        s.meta = Some(meta);
        s.buffer = Some(buf);
    });
    storage::set(&slot.key(), "custom");
    Ok(())
}

async fn remove_custom(slot: Slot) {
    if mem(|m| m.session.as_ref().is_some_and(|s| s.slot == slot && s.sound == "custom")) {
        stop();
    }
    let _ = write(|s| s.delete(&slot.id().into())).await;
    slot_state(slot, |s| {
        s.meta = None;
        s.buffer = None;
    });
    if choice(slot) == "custom" {
        storage::set(&slot.key(), "normal");
    }
}

// ----------------------------------------------------------- çalma motoru

fn audio_ctx() -> Option<AudioContext> {
    let ac = match mem(|m| m.ctx.clone()).filter(|c| c.state() != AudioContextState::Closed) {
        Some(c) => c,
        None => {
            let c = AudioContext::new().ok()?;
            mem(|m| {
                m.ctx = Some(c.clone());
                m.sink = None;
            });
            c
        }
    };
    crate::audio::resume_if_suspended(&ac);
    // Arama sesi de odadaki sesler gibi Ayarlar'da seçilen hoparlörden çıkar.
    let id = crate::settings::active_speaker_device_id();
    if js::get(&ac, "setSinkId").is_function() && mem(|m| m.sink.as_deref() != Some(id.as_str())) {
        mem(|m| m.sink = Some(id.clone()));
        let ac = ac.clone();
        dom::spawn(async move {
            if js::call_async(&ac, "setSinkId", &[id.into()]).await.is_err() {
                mem(|m| m.sink = Some(String::new()));
                let _ = js::call_async(&ac, "setSinkId", &["".into()]).await;
            }
        });
    }
    Some(ac)
}

struct Note {
    kind: OscillatorType,
    peak: f32,
    attack: f64,
    /// Alçak geçiren süzgecin kesim frekansı (Hz), 0 = yok.
    filter: f32,
}

const PLAIN: Note = Note { kind: OscillatorType::Sine, peak: 0.5, attack: 0.02, filter: 0.0 };

/// Tek nota: yumuşak atak + üstel sönüm.
fn note(ac: &AudioContext, dest: &GainNode, freq: f64, at: f64, dur: f64, o: &Note) -> Result<(), JsValue> {
    let (osc, env) = (ac.create_oscillator()?, ac.create_gain()?);
    osc.set_type(o.kind);
    osc.frequency().set_value_at_time(freq as f32, at)?;
    let g = env.gain();
    g.set_value_at_time(0.0, at)?;
    g.linear_ramp_to_value_at_time(o.peak, at + o.attack)?;
    g.exponential_ramp_to_value_at_time(0.001, at + dur)?;
    osc.connect_with_audio_node(&env)?;
    if o.filter > 0.0 {
        let lp = ac.create_biquad_filter()?;
        lp.set_type(BiquadFilterType::Lowpass);
        lp.frequency().set_value(o.filter);
        env.connect_with_audio_node(&lp)?;
        lp.connect_with_audio_node(dest)?;
    } else {
        env.connect_with_audio_node(dest)?;
    }
    osc.start_with_when(at)?;
    osc.stop_with_when(at + dur + 0.05)
}

/// Klasik zil: iki metal tını 25 ms aralıkla titreşir (eski telefon çanı).
fn bell(ac: &AudioContext, d: &GainNode, at: f64) -> Result<(), JsValue> {
    for i in 0..8 {
        let x = at + i as f64 * 0.05;
        note(ac, d, 1180.0, x, 0.045, &Note { kind: OscillatorType::Triangle, peak: 0.22, attack: 0.004, filter: 0.0 })?;
        note(ac, d, 1480.0, x + 0.025, 0.045, &Note { kind: OscillatorType::Triangle, peak: 0.16, attack: 0.004, filter: 0.0 })?;
    }
    Ok(())
}

fn period_ms(name: &str, slot: Slot) -> i32 {
    match (name, slot) {
        ("digital", Slot::Out) => 2500,
        (_, Slot::Out) | ("classic", _) => 3000,
        ("soft", _) => 2600,
        ("digital", _) => 2000,
        _ => 2200,
    }
}

fn play_once(name: &str, slot: Slot, ac: &AudioContext, d: &GainNode) -> Result<(), JsValue> {
    use OscillatorType::{Square, Triangle};
    let at = ac.current_time() + 0.02;
    match (name, slot) {
        ("soft", Slot::In) => {
            // Yükselen, marimba benzeri dörtlü; uzun ve yumuşak sönüm.
            for (i, f) in [523.25, 659.25, 783.99, 1046.5].into_iter().enumerate() {
                let x = at + i as f64 * 0.18;
                note(ac, d, f, x, 0.9, &Note { kind: Triangle, peak: 0.32, attack: 0.03, filter: 2400.0 })?;
                note(ac, d, f * 2.0, x, 0.35, &Note { peak: 0.05, attack: 0.03, ..PLAIN })?;
            }
        }
        ("soft", Slot::Out) => {
            let o = Note { kind: Triangle, peak: 0.3, attack: 0.04, filter: 2000.0 };
            note(ac, d, 659.25, at, 0.8, &o)?;
            note(ac, d, 523.25, at + 0.35, 1.0, &o)?;
        }
        ("classic", Slot::In) => {
            bell(ac, d, at)?;
            bell(ac, d, at + 0.6)?;
        }
        // Avrupa çalma sesi: 425 Hz, 1 sn.
        ("classic", Slot::Out) => note(ac, d, 425.0, at, 1.0, &Note { peak: 0.45, attack: 0.03, ..PLAIN })?,
        ("digital", Slot::In) => {
            for x in [0.0, 0.12, 0.24, 0.6, 0.72, 0.84] {
                note(ac, d, 1318.5, at + x, 0.09, &Note { kind: Square, peak: 0.16, attack: 0.005, filter: 3200.0 })?;
            }
        }
        ("digital", Slot::Out) => {
            for x in [0.0, 0.2] {
                note(ac, d, 880.0, at + x, 0.12, &Note { kind: Square, peak: 0.14, attack: 0.005, filter: 2600.0 })?;
            }
        }
        (_, Slot::In) => {
            for (i, f) in [784.0, 659.0, 784.0, 659.0].into_iter().enumerate() {
                note(ac, d, f, at + i as f64 * 0.25, 0.2, &PLAIN)?;
            }
        }
        (_, Slot::Out) => {
            note(ac, d, 440.0, at, 0.9, &PLAIN)?;
            note(ac, d, 480.0, at, 0.9, &PLAIN)?;
        }
    }
    Ok(())
}

fn is_current(id: u32) -> bool {
    mem(|m| m.session.as_ref().is_some_and(|s| s.id == id))
}

fn stop_if(id: u32) {
    if is_current(id) {
        stop();
    }
}

/// Çalan zili susturur.
pub fn stop() {
    let Some(s) = mem(|m| m.session.take()) else { return };
    dom::clear_interval(s.timer);
    dom::clear_timeout(s.stop_timer);
    if let Some(src) = s.src {
        let _ = js::call(&src, "stop", &[]);
    }
    if let Some((_, master)) = s.audio {
        let _ = master.gain().cancel_scheduled_values(0.0);
        master.gain().set_value(0.0);
        let _ = master.disconnect();
    }
    sync_play_buttons();
}

fn start_tone(id: u32, name: &str) {
    let Some((slot, (ac, master))) = mem(|m| {
        let s = m.session.as_mut().filter(|s| s.id == id)?;
        s.sound = name.to_string();
        Some((s.slot, s.audio.clone()?))
    }) else {
        return;
    };
    let name = name.to_string();
    let period = period_ms(&name, slot);
    let once: Rc<dyn Fn()> = Rc::new(move || {
        if let Err(e) = play_once(&name, slot, &ac, &master) {
            crate::error!("Ring error: {}", js::js_err(e));
            stop_if(id);
        }
    });
    once();
    let timer = dom::set_interval(period, move || {
        if is_current(id) {
            once();
        }
    });
    let kept = mem(|m| m.session.as_mut().filter(|s| s.id == id).map(|s| s.timer = timer)).is_some();
    if !kept {
        dom::clear_interval(timer);
    }
}

/// Zili başlatır (`kind`: "ring" | "ringback"), en çok `max_ms` çalar.
pub fn start(kind: &str, max_ms: f64) {
    begin(if kind == "ringback" { Slot::Out } else { Slot::In }, max_ms, false);
}

fn begin(slot: Slot, max_ms: f64, preview: bool) {
    stop();
    let sound = choice(slot);
    let id = mem(|m| {
        m.seq = m.seq.wrapping_add(1);
        m.seq
    });
    let stop_timer = dom::set_timeout(max_ms as i32, move || stop_if(id));
    mem(|m| m.session = Some(Session { id, slot, sound: sound.clone(), preview, fallback: false, timer: 0, stop_timer, audio: None, src: None }));
    if sound == "silent" {
        return sync_play_buttons();
    }
    let audio = audio_ctx().and_then(|ac| {
        let master = ac.create_gain().ok()?;
        master.gain().set_value((volume() / 100.0) as f32);
        master.connect_with_audio_node(&ac.destination()).ok()?;
        Some((ac, master))
    });
    if audio.is_none() {
        crate::error!("Ring error: ses bağlamı açılamadı");
        return stop();
    }
    mem(|m| {
        if let Some(s) = m.session.as_mut() {
            s.audio = audio;
        }
    });
    if sound != "custom" {
        start_tone(id, &sound);
        return sync_play_buttons();
    }
    // Kendi sesim: önbellekteyse hemen, değilse IndexedDB'den çözülüp başlar.
    match slot_state(slot, |s| s.buffer.clone()) {
        Some(b) => play_custom(id, Some(b)),
        None => dom::spawn(async move {
            let b = custom_buffer(slot).await;
            play_custom(id, b);
        }),
    }
    sync_play_buttons();
}

fn play_custom(id: u32, buf: Option<AudioBuffer>) {
    let Some((ac, master)) = mem(|m| m.session.as_ref().filter(|s| s.id == id).and_then(|s| s.audio.clone())) else { return };
    let src = buf.and_then(|b| {
        let src = ac.create_buffer_source().ok()?;
        src.set_buffer(Some(&b));
        src.set_loop(true);
        src.connect_with_audio_node(&master).ok()?;
        src.start_with_when(ac.current_time() + 0.01).ok()?;
        Some(src)
    });
    if let Some(src) = src {
        mem(|m| {
            if let Some(s) = m.session.as_mut() {
                s.src = Some(src);
            }
        });
    } else {
        if !mem(|m| std::mem::replace(&mut m.warned, true)) {
            crate::warn!("[call-sounds] kendi arama sesi okunamadı, Normal sese dönüldü");
        }
        mem(|m| {
            if let Some(s) = m.session.as_mut() {
                s.fallback = true;
            }
        });
        start_tone(id, "normal");
    }
    sync_play_buttons();
}

// ------------------------------------------------------- Ayarlar arayüzü

fn host() -> Option<HtmlElement> {
    dom::by_id("settings-call-sounds")
}

fn previewing(slot: Slot) -> bool {
    mem(|m| m.session.as_ref().is_some_and(|s| s.preview && s.slot == slot))
}

fn play_label(playing: bool) -> String {
    format!("{}<span>{}</span>", ui::icon(if playing { "stop" } else { "play" }, 14), esc(&t(if playing { "callSounds.stop" } else { "callSounds.listen" })))
}

fn row_html(slot: Slot) -> String {
    let (cur, id, playing) = (choice(slot), slot.id(), previewing(slot));
    let (meta, msg) = slot_state(slot, |s| (s.meta.clone(), s.msg.clone()));
    let mut values = vec!["normal", "soft", "classic", "digital", "custom"];
    if slot == Slot::In {
        values.push("silent");
    }
    let options: String = values.iter().map(|v| format!(r#"<option value="{v}"{}>{}</option>"#, if cur == *v { " selected" } else { "" }, esc(&t(&format!("callSounds.{v}"))))).collect();
    let file = match &meta {
        Some(m) => {
            let secs = m.duration.round().max(1.0) as u32;
            let size = if m.size >= 1_048_576.0 { format!("{} MB", mb(m.size)) } else { format!("{} KB", (m.size / 1024.0).round().max(1.0)) };
            format!(
                r#"<span class="cs-file-name" title="{0}">{0}</span><span class="cs-file-info">{1}:{2:02} · {3}</span>"#,
                esc(&m.name),
                secs / 60,
                secs % 60,
                esc(&size)
            )
        }
        None => format!(r#"<span class="cs-file-name is-empty">{}</span>"#, esc(&t("callSounds.noFile"))),
    };
    let remove = if meta.is_some() {
        format!(r#"<button type="button" class="cs-remove" data-cs="remove">{}<span>{}</span></button>"#, ui::icon("trash", 14), esc(&t("callSounds.remove")))
    } else {
        String::new()
    };
    let (title, desc) = if slot == Slot::In { ("callSounds.incoming", "callSounds.incomingDesc") } else { ("callSounds.outgoing", "callSounds.outgoingDesc") };
    format!(
        r#"<div class="cs-row" data-cs-slot="{id}">
        <div class="cs-row-main">
          <div class="cs-row-copy">
            <label for="cs-select-{id}"><strong>{}</strong></label>
            <p>{}</p>
          </div>
          <div class="cs-controls">
            <select id="cs-select-{id}" class="settings-select cs-select" data-cs="select">{options}</select>
            <button type="button" class="settings-test-button cs-play{}" data-cs="play" aria-pressed="{playing}"{}>{}</button>
          </div>
        </div>
        <div class="cs-file{}">
          <span class="cs-file-ico">{}</span>
          <span class="cs-file-copy">{file}</span>
          <span class="cs-file-actions">
            <button type="button" class="settings-test-button cs-pick" data-cs="pick">{}<span>{}</span></button>
            {remove}
          </span>
          <input type="file" class="cs-input hidden" data-cs="input" accept=".mp3,.ogg,.oga,.opus,.wav,.m4a,.aac,.mp4,.webm,.weba,audio/*" tabindex="-1" aria-hidden="true">
        </div>
        <p class="cs-msg{}" role="alert">{}</p>
      </div>"#,
        esc(&t(title)),
        esc(&t(desc)),
        if playing { " is-playing" } else { "" },
        if cur == "silent" { " disabled" } else { "" },
        play_label(playing),
        if cur == "custom" { "" } else { " hidden" },
        ui::icon("music", 16),
        ui::icon("upload", 14),
        esc(&t("callSounds.pick")),
        if msg.is_empty() { " hidden" } else { "" },
        esc(&msg)
    )
}

/// Bölümü çizer (dil değişince de çağrılır).
pub fn render() {
    let Some(el) = host() else { return };
    let v = volume();
    el.set_inner_html(&format!(
        r#"<h3 class="settings-section-title">{}</h3>
      <p class="settings-help cs-lead">{}</p>
      {}
      {}
      <div class="cs-vol">
        <div class="settings-range-heading">
          <label for="cs-volume">{}</label>
          <output id="cs-volume-value">{v}%</output>
        </div>
        <input id="cs-volume" class="settings-range" type="range" min="0" max="100" value="{v}" style="--range-progress:{v}%">
      </div>"#,
        esc(&t("callSounds.title")),
        esc(&t("callSounds.lead")),
        row_html(Slot::In),
        row_html(Slot::Out),
        esc(&t("callSounds.volume"))
    ));
}

/// Yalnızca Dinle düğmeleri: tam çizim seçimi ve odağı kaybettirirdi.
fn sync_play_buttons() {
    let Some(el) = host() else { return };
    for row in dom::qsa_in(&el, ".cs-row") {
        let Some(b) = dom::qs_in(&row, "[data-cs=\"play\"]") else { continue };
        let playing = previewing(Slot::of_row(&row));
        if dom::has_class(&b, "is-playing") != playing {
            dom::toggle_class(&b, "is-playing", playing);
            dom::set_attr(&b, "aria-pressed", if playing { "true" } else { "false" });
            b.set_inner_html(&play_label(playing));
        }
    }
}

fn on_change(e: &Event) {
    let Some(target) = dom::event_target_el(e) else { return };
    let Some(row) = dom::closest_el(&target, ".cs-row") else { return };
    let slot = Slot::of_row(&row);
    match dom::data(&target, "cs").as_deref() {
        Some("select") => {
            storage::set(&slot.key(), &dom::el_value(&target));
            slot_state(slot, |s| s.msg.clear());
            if mem(|m| m.session.as_ref().is_some_and(|s| s.preview)) {
                stop();
            }
            render();
        }
        Some("input") => {
            let input: HtmlInputElement = target.unchecked_into();
            let file = input.files().and_then(|f| f.get(0));
            input.set_value("");
            let Some(file) = file else { return };
            dom::add_class(&row, "is-busy");
            let token = slot_state(slot, |s| {
                s.uploads += 1;
                s.uploads
            });
            dom::spawn(async move {
                let res = store_custom(slot, &file).await;
                dom::remove_class(&row, "is-busy");
                // Arka arkaya seçilen dosyalarda yalnızca sonuncunun mesajı görünür.
                slot_state(slot, |s| {
                    if s.uploads == token {
                        s.msg = res.err().unwrap_or_default();
                    }
                });
                render();
            });
        }
        _ => {}
    }
}

fn on_click(e: &Event) {
    let (Some(b), Some(row)) = (dom::closest(e, "[data-cs]"), dom::closest(e, ".cs-row")) else { return };
    let slot = Slot::of_row(&row);
    match dom::data(&b, "cs").as_deref() {
        Some("play") if previewing(slot) => stop(),
        Some("play") => begin(slot, PREVIEW_MS, true),
        Some("pick") => {
            if let Some(i) = dom::qs_in(&row, "[data-cs=\"input\"]") {
                i.click();
            }
        }
        Some("remove") => {
            slot_state(slot, |s| s.msg.clear());
            dom::spawn(async move {
                remove_custom(slot).await;
                render();
            });
        }
        _ => {}
    }
}

pub fn init() {
    render();
    if let Some(el) = host() {
        dom::on_el(&el, "change", |e| on_change(&e));
        dom::on_el(&el, "click", |e| on_click(&e));
        dom::on_el(&el, "input", |e| {
            let Some(target) = dom::event_target_el(&e).filter(|x| x.id() == "cs-volume") else { return };
            let v = dom::el_value(&target);
            set_volume(v.parse().unwrap_or(0.0));
            dom::set_style(target.unchecked_ref(), "--range-progress", &format!("{v}%"));
            dom::set_text_id("cs-volume-value", &format!("{v}%"));
        });
    }
    dom::spawn(async {
        for slot in [Slot::In, Slot::Out] {
            let meta = load(slot).await.map(|r| Meta {
                name: js::get_str(&r, "name").unwrap_or_default(),
                size: js::get_f64(&r, "size").unwrap_or(0.0),
                duration: js::get_f64(&r, "duration").unwrap_or(0.0),
            });
            slot_state(slot, |s| s.meta = meta);
        }
        render();
    });
    // Ayarlar kapanınca önizleme susar.
    if let Some(modal) = dom::by_id("settings-modal") {
        let m2 = modal.clone();
        let cb = Closure::<dyn FnMut()>::new(move || {
            if dom::has_class(&m2, "hidden") && mem(|m| m.session.as_ref().is_some_and(|s| s.preview)) {
                stop();
            }
        });
        if let Ok(mo) = MutationObserver::new(cb.as_ref().unchecked_ref()) {
            let init = MutationObserverInit::new();
            init.set_attributes(true);
            init.set_attribute_filter(&js_sys::Array::of2(&"class".into(), &"style".into()));
            let _ = mo.observe_with_options(&modal, &init);
        }
        cb.forget();
    }
    // Testler için: şu an ne çalıyor (yalnızca okuma).
    let debug = Closure::<dyn Fn() -> JsValue>::new(|| {
        mem(|m| match &m.session {
            None => jsobj! { "playing" => false },
            Some(s) => jsobj! {
                "playing" => true,
                "kind" => if s.slot == Slot::In { "ring" } else { "ringback" },
                "slot" => s.slot.id(),
                "sound" => s.sound.as_str(),
                "preview" => s.preview,
                "fallback" => s.fallback,
                "buffer" => s.src.is_some(),
                "bufferDuration" => s.src.as_ref().and_then(|n| n.buffer()).map_or(0.0, |b| b.duration()),
                "gain" => s.audio.as_ref().map_or(0.0, |(_, g)| g.gain().value() as f64)
            },
        })
    });
    js::set(&js::global(), "__tsRingDebug", debug.into_js_value());
}
