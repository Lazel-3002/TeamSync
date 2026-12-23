//! User settings: storage keys, the unsaved-preview state and the audio
//! device helpers (port of renderer.js L8106-8180 and L10241-10340).
//! The settings window itself (open/save/revert, language, mic test,
//! account, DNS) is at the bottom; themes live in theme.rs.

use crate::i18n::t;
use crate::{dom, state, storage};
use std::cell::{Cell, RefCell};
use wasm_bindgen::JsCast;
use web_sys::*;

pub const USER_THEME_KEY: &str = "teamsync_theme";
pub const USER_SIMPLE_UI_KEY: &str = "teamsync_simple_ui";
pub const USER_QUALITY_KEY: &str = "teamsync_media_quality";
pub const USER_MIC_DEVICE_KEY: &str = "teamsync_mic_device_id";
pub const USER_NOISE_SUPPRESSION_KEY: &str = "teamsync_noise_suppression";
pub const USER_MIC_VOLUME_KEY: &str = "teamsync_mic_volume";
pub const USER_SPEAKER_VOLUME_KEY: &str = "teamsync_speaker_volume";
pub const USER_STREAM_PREVIEWS_KEY: &str = "teamsync_stream_previews";
pub const USER_STREAM_FPS_KEY: &str = "teamsync_stream_fps";
/// v2: eski anahtar varsayılan AÇIK'tı ve her Kaydet '1' yazıyordu; yankı
/// düzeltmesi (varsayılan KAPALI) mevcut kullanıcılara da ulaşsın.
pub const USER_SHARE_SYSTEM_AUDIO_KEY: &str = "teamsync_share_system_audio_v2";
pub const USER_MOTION_FX_KEY: &str = "teamsync_motion_fx";
pub const USER_SPEAKER_DEVICE_KEY: &str = "teamsync_speaker_id";

/// Nothing in the settings window is saved instantly; these hold the live
/// preview until Save. `None` = no pending choice, `Some("")` = system default.
#[derive(Default)]
pub struct Preview {
    pub mic_device_id: Option<String>,
    pub speaker_device_id: Option<String>,
    pub language: Option<String>,
    pub time_format: Option<String>,
    pub dirty: bool,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::new(Preview::default());
    static METER_LAST: Cell<i32> = const { Cell::new(-1) };
}

pub fn with_preview<R>(f: impl FnOnce(&mut Preview) -> R) -> R {
    PREVIEW.with(|p| f(&mut p.borrow_mut()))
}

pub fn clear_settings_preview() {
    with_preview(|p| *p = Preview::default());
    crate::i18n::set_preview_language(None);
}

pub fn mark_settings_dirty() {
    with_preview(|p| p.dirty = true);
}

pub fn clear_mic_preview() {
    with_preview(|p| p.mic_device_id = None);
}

pub fn clear_speaker_preview() {
    with_preview(|p| p.speaker_device_id = None);
}

pub fn active_mic_device_id(fallback: &str) -> String {
    if let Some(v) = with_preview(|p| p.mic_device_id.clone()) {
        return v;
    }
    storage::get(USER_MIC_DEVICE_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| fallback.to_string())
}

pub fn active_speaker_device_id() -> String {
    if let Some(v) = with_preview(|p| p.speaker_device_id.clone()) {
        return v;
    }
    storage::get(USER_SPEAKER_DEVICE_KEY).unwrap_or_default()
}

pub fn read_percent_preference(key: &str, fallback: i32) -> i32 {
    match storage::get(key) {
        None => fallback,
        Some(s) if s.is_empty() => fallback,
        Some(s) => match s.trim().parse::<f64>() {
            Ok(v) if v.is_finite() => v.round().clamp(0.0, 100.0) as i32,
            _ => fallback,
        },
    }
}

fn clamp_percent(v: f64) -> i32 {
    if v.is_finite() { v.round().clamp(0.0, 100.0) as i32 } else { 0 }
}

pub fn update_settings_range(id: &str, value: f64) {
    let v = clamp_percent(value);
    if let Some(input) = dom::input(id) {
        input.set_value(&v.to_string());
        dom::set_style(&input, "--range-progress", &format!("{v}%"));
    }
    if let Some(out) = dom::by_id(&format!("{id}-value")) {
        crate::js::set(out.as_ref(), "value", format!("{v}%"));
    }
}

pub fn apply_microphone_volume(value: f64, persist: bool) {
    let p = clamp_percent(value);
    if persist {
        storage::set(USER_MIC_VOLUME_KEY, &p.to_string());
    }
    update_settings_range("user-mic-volume", p as f64);
    let node = state::with(|s| s.mic_volume_gain_node.clone());
    if let (Some(node), Some(ctx)) = (node, crate::audio::gate_ctx()) {
        if ctx.state() != AudioContextState::Closed {
            let _ = node.gain().set_target_at_time(p as f32 / 100.0, ctx.current_time(), 0.02);
        }
    }
}

pub fn apply_speaker_volume(value: f64, persist: bool) {
    let p = clamp_percent(value);
    if persist {
        storage::set(USER_SPEAKER_VOLUME_KEY, &p.to_string());
    }
    state::with_mut(|s| s.volume = p as f64 / 100.0);
    update_settings_range("user-speaker-volume", p as f64);
    if let Some(sl) = dom::input("volslider") {
        sl.set_value(&p.to_string());
    }
    dom::set_text_id("volval", &format!("{p}%"));
    for (id, _) in state::peers() {
        crate::volume::apply_peer_volume(&id, None);
    }
}

pub fn fill_audio_device_select(select: Option<&HtmlSelectElement>, devices: &[MediaDeviceInfo], kind: MediaDeviceKind, default_label: &str, saved: &str) {
    let Some(select) = select else { return };
    select.set_inner_html("");
    let add = |value: &str, label: &str| {
        let o: HtmlOptionElement = dom::create("option").unchecked_into();
        o.set_value(value);
        o.set_text_content(Some(label));
        let _ = select.append_child(&o);
    };
    add("", default_label);
    let base = if kind == MediaDeviceKind::Audioinput { t("settings.microphone") } else { t("settings.speaker") };
    let mut found = false;
    for (i, d) in devices.iter().filter(|d| d.kind() == kind && !d.device_id().is_empty() && d.device_id() != "default").enumerate() {
        let label = d.label();
        let label = if label.is_empty() { format!("{base} {}", i + 1) } else { label };
        add(&d.device_id(), &label);
        found |= !saved.is_empty() && d.device_id() == saved;
    }
    if found {
        select.set_value(saved);
    }
}

pub async fn populate_settings_audio_devices() {
    let devices = crate::audio::enumerate_devices().await;
    let sel_val = |id: &str| dom::by_id_as::<HtmlSelectElement>(id).map(|s| s.value()).unwrap_or_default();
    // A pending (unsaved) choice survives a list refresh.
    let saved_mic = active_mic_device_id(&sel_val("mic-select"));
    let saved_speaker = with_preview(|p| p.speaker_device_id.clone()).unwrap_or_else(|| {
        storage::get(USER_SPEAKER_DEVICE_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| sel_val("speaker-select"))
    });
    fill_audio_device_select(
        dom::by_id_as::<HtmlSelectElement>("user-mic-select").as_ref(),
        &devices,
        MediaDeviceKind::Audioinput,
        &t("settings.defaultMicrophone"),
        &saved_mic,
    );
    fill_audio_device_select(
        dom::by_id_as::<HtmlSelectElement>("user-speaker-select").as_ref(),
        &devices,
        MediaDeviceKind::Audiooutput,
        &t("settings.defaultSpeaker"),
        &saved_speaker,
    );
}

/// Bar meter in the settings window; dirty-checked because the VU loop calls
/// it 20 times a second.
pub fn update_settings_mic_meter(percent: f64) {
    let Some(meter) = dom::by_id("user-mic-meter") else { return };
    let pct = if state::with(|s| s.settings_mic_test_active) { percent.clamp(0.0, 100.0) } else { 0.0 };
    let bars = meter.children();
    let n = bars.length();
    let active = ((pct / 100.0) * n as f64).round() as i32;
    if METER_LAST.with(|c| c.replace(active)) == active {
        return;
    }
    let hot_from = (n as f64 * 0.82).round() as i32;
    for i in 0..n {
        if let Some(b) = bars.item(i) {
            let idx = i as i32;
            dom::toggle_class(&b, "active", idx < active);
            dom::toggle_class(&b, "hot", idx < active && idx >= hot_from);
        }
    }
    dom::set_attr(&meter, "aria-valuenow", &(pct.round() as i32).to_string());
}

// ---------------------------------------------------------------------------
// Settings window (renderer.js L9576-9642, L10065-10886)
// ---------------------------------------------------------------------------

use crate::i18n::{self, tv, USER_LANGUAGE_KEY, USER_TIME_FORMAT_KEY};
use crate::{bridge, theme, toast};

thread_local! {
    static ACCOUNT_CODE: RefCell<Option<String>> = const { RefCell::new(None) };
    static DEVICE_INFO_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static HW_PENDING: RefCell<Option<bool>> = const { RefCell::new(None) };
}

fn select_value(id: &str) -> String {
    dom::by_id_as::<HtmlSelectElement>(id).map(|s| s.value()).unwrap_or_default()
}

fn checked_value(name: &str) -> Option<String> {
    dom::qs(&format!(r#"input[name="{name}"]:checked"#)).map(|i| dom::el_value(&i))
}

fn check_radio(name: &str, value: &str) {
    if let Some(r) = dom::qs(&format!(r#"input[name="{name}"][value="{value}"]"#)) {
        r.unchecked_ref::<HtmlInputElement>().set_checked(true);
    }
}

/// Changes made while the window is open are only a preview; closing without
/// Save goes back to the last saved values.
pub fn revert_unsaved_settings_preview() {
    let (dirty, had_mic, had_speaker, had_lang) = with_preview(|p| (p.dirty, p.mic_device_id.is_some(), p.speaker_device_id.is_some(), p.language.is_some()));
    if !dirty {
        return;
    }
    clear_settings_preview();
    theme::apply_simple_ui(theme::simple_ui_enabled(), false);
    theme::apply_motion_fx(theme::motion_fx_enabled(), false);
    // Renk kutuları da kayıtlı değere dönmeli; yoksa atılan renkler sonraki
    // Kaydet'te yazılırdı.
    let saved = theme::custom_colors();
    theme::set_editor(&saved);
    theme::apply_custom_colors(&saved, false);
    theme::apply_user_theme(&theme::user_theme(), false);
    apply_microphone_volume(read_percent_preference(USER_MIC_VOLUME_KEY, 100) as f64, false);
    apply_speaker_volume(read_percent_preference(USER_SPEAKER_VOLUME_KEY, 100) as f64, false);
    sync_audio_device_selects();
    if had_speaker {
        crate::audio::apply_speaker_to_all();
    }
    if had_mic && (!state::with(|s| s.room.is_empty()) || crate::audio::raw_mic_stream().is_some()) {
        dom::spawn(async {
            if crate::audio::try_setup_local_audio(Default::default()).await.is_ok() {
                crate::audio::setup_vu_meter();
            }
        });
    }
    if had_lang {
        apply_user_language(&i18n::saved_language(), false);
    }
    sync_time_format_selection();
    sync_hardware_acceleration_checkbox();
}

/// Saved device choices into both the settings and the in-room lists.
pub fn sync_audio_device_selects() {
    let mic = storage::get(USER_MIC_DEVICE_KEY).unwrap_or_default();
    let speaker = storage::get(USER_SPEAKER_DEVICE_KEY).unwrap_or_default();
    for (id, value) in [("user-mic-select", &mic), ("mic-select", &mic), ("user-speaker-select", &speaker), ("speaker-select", &speaker)] {
        if let Some(sel) = dom::by_id_as::<HtmlSelectElement>(id) {
            let opts = sel.options();
            if (0..opts.length()).filter_map(|i| opts.item(i)).any(|o| o.unchecked_ref::<HtmlOptionElement>().value() == *value) {
                sel.set_value(value);
            }
        }
    }
}

fn sync_time_format_selection() {
    check_radio("settings-time-format", &i18n::saved_time_format());
    update_settings_time_preview();
}

fn sync_hardware_acceleration_checkbox() {
    HW_PENDING.with(|h| *h.borrow_mut() = None);
    if dom::input("user-settings-hwaccel").is_none() {
        return;
    }
    dom::spawn(async {
        let on = bridge::get_hardware_acceleration().await;
        dom::set_checked("user-settings-hwaccel", on);
    });
}

pub fn update_settings_time_preview() {
    let fmt = with_preview(|p| p.time_format.clone()).unwrap_or_else(i18n::saved_time_format);
    dom::set_text_id("settings-time-preview", &i18n::format_time(dom::now(), Some(&fmt)));
}

pub fn render_language_options() {
    let Some(container) = dom::qs(".language-options") else { return };
    let active = i18n::lang();
    let check = crate::shell::ui::icon_stroke("check", 14, 2.5);
    let html = i18n::with(|i| {
        let option = |l: &String| {
            let m = i.meta.get(l);
            format!(
                r#"<label class="language-option"><input type="radio" name="settings-language" value="{}" {} /><span class="language-flag">{}</span><span><strong>{}</strong><small>{}</small></span><i>{check}</i></label>"#,
                dom::esc(l),
                if *l == active { "checked" } else { "" },
                // Bayrak emojisi yerine dil kodu.
                dom::esc(&l.split('-').next().unwrap_or("").to_uppercase()),
                dom::esc(m.map(|m| m.name.as_str()).unwrap_or(l)),
                dom::esc(m.map(|m| m.native.as_str()).unwrap_or(""))
            )
        };
        let mut out = format!(r#"<div class="language-group-title">{}</div>"#, dom::esc(&t("settings.languageDevelopedGroup")));
        out.extend(i.developed.iter().map(option));
        let others: Vec<&String> = i.supported.iter().filter(|l| !i.developed.contains(l)).collect();
        if !others.is_empty() {
            out.push_str(&format!(r#"<div class="language-group-title language-group-title-warn">{}</div>"#, dom::esc(&t("settings.languageOtherGroup"))));
            out.extend(others.into_iter().map(option));
        }
        out
    });
    container.set_inner_html(&html);
}

fn refresh_audio_device_default_labels() {
    for (id, key) in [("mic-select", "settings.defaultMicrophone"), ("user-mic-select", "settings.defaultMicrophone"), ("speaker-select", "settings.defaultSpeaker"), ("user-speaker-select", "settings.defaultSpeaker")] {
        if let Some(o) = dom::by_id(id).and_then(|s| dom::qs_in(&s, r#"option[value=""]"#)) {
            dom::set_text(&o, &t(key));
        }
    }
}

/// Activity-picker cover labels per language (and the Vampire cover art).
pub fn refresh_activity_cover_locale() {
    let lang = i18n::lang();
    let labels = i18n::with(|i| i.covers.get(&lang).or_else(|| i.covers.get("en")).cloned()).unwrap_or_default();
    for el in dom::qsa("[data-activity-cover-label]") {
        if let Some(v) = dom::data(&el, "activityCoverLabel").and_then(|k| labels.get(&k).and_then(|v| v.as_str().map(str::to_string))) {
            dom::set_text(&el, &v);
        }
    }
    let city = labels.get("nameCityCity").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if let Some(letter) = dom::qs("[data-activity-cover-letter]") {
        dom::set_text(&letter, &city.chars().next().map(|c| i18n::upper_first(&c.to_string())).unwrap_or_else(|| "A".into()));
    }
    if let Some(img) = dom::qs("[data-activity-cover-image]") {
        let tr = lang == "tr";
        let src = if tr { "assets/vampire-villager-cover-v3.png" } else { "assets/vampire-villager-cover-v2.png" };
        if dom::data(&img, "coverSource").as_deref() != Some(src) {
            dom::set_attr(&img, "src", src);
            dom::set_attr(&img, "data-cover-source", src);
        }
        if let Some(title) = dom::qs(".activity-vampire-cover-title") {
            title.set_hidden(tr);
        }
    }
}

/// Applies a language to the whole document; `persist=false` is a settings preview.
pub fn apply_user_language(language: &str, persist: bool) {
    let supported = i18n::with(|i| i.supported.clone());
    let lang = if supported.iter().any(|l| l == language) { language.to_string() } else { "en".into() };
    if persist {
        storage::set(USER_LANGUAGE_KEY, &lang);
        with_preview(|p| p.language = None);
        i18n::set_preview_language(None);
    } else {
        let pv = (lang != i18n::saved_language()).then(|| lang.clone());
        with_preview(|p| p.language = pv.clone());
        i18n::set_preview_language(pv);
    }
    let _ = dom::html().set_attribute("lang", &lang);
    i18n::apply_structured(&lang);
    i18n::translate_legacy_static_ui(&lang, dom::document().as_ref());
    bridge::set_app_language(&lang);
    theme::refresh_preset_labels();
    crate::shortcuts::sync_ptt_key_ui();
    refresh_activity_cover_locale();
    crate::activities::refresh_locale();
    crate::startup::refresh_locale();
    crate::focus::update_lock_btn();
    crate::focus::update_fullscreen_btn();
    crate::focus::update_exit_btn();
    render_language_options();
    if let Some(cn) = dom::input("create-name") {
        if i18n::with(|i| i.all_values("menu.gameRoom")).contains(&cn.value()) {
            cn.set_value(&t("menu.gameRoom"));
        }
    }
    let my = state::my_name();
    if let Some(sn) = dom::qs(r#"[data-uid="self"] .uname-text"#) {
        if !my.is_empty() {
            dom::set_text(&sn, &format!("{my} ({})", t("common.you")));
        }
    }
    update_settings_time_preview();
    set_mic_test_button_state(state::with(|s| s.settings_mic_test_active));
    dom::spawn(populate_settings_audio_devices());
    refresh_audio_device_default_labels();
    dom::spawn(crate::media::refresh_surfaces());
    // Kabuk listeleri metinlerini çizerken yazar: dil değişince yeniden çizilir.
    crate::shell::dm::render_list();
    crate::shell::friends::render();
    crate::call_sounds::render();
}

fn set_mic_test_button_state(active: bool) {
    if let Some(b) = dom::by_id("user-mic-test") {
        dom::toggle_class(&b, "testing", active);
        dom::set_text(&b, &t(if active { "settings.stopMicTest" } else { "settings.micTest" }));
    }
}

pub fn stop_settings_mic_test() {
    let owns = state::with_mut(|s| {
        s.settings_mic_test_request_id += 1;
        s.settings_mic_test_active = false;
        std::mem::replace(&mut s.settings_mic_test_owns_stream, false)
    });
    set_mic_test_button_state(false);
    update_settings_mic_meter(0.0);
    // Test oda dışında başladı ama bu arada bir aramaya girildiyse akış artık
    // aramanın mikrofonudur; kapatmak kullanıcıyı herkese sessiz bırakıyordu.
    if !owns || !state::with(|s| s.room.is_empty()) {
        return;
    }
    let local = state::with_mut(|s| {
        s.audio_setup_generation += 1;
        s.processed_stream = None;
        s.mic_volume_gain_node = None;
        s.local_stream.take()
    });
    if let Some(l) = local {
        crate::audio::stop_stream(&l);
    }
    crate::audio::close_preview_graph();
}

async fn toggle_settings_mic_test() {
    if state::with(|s| s.settings_mic_test_active) {
        stop_settings_mic_test();
        return;
    }
    let owned = state::with(|s| s.room.is_empty()) && crate::audio::raw_mic_stream().is_none();
    let req = state::with_mut(|s| {
        s.settings_mic_test_request_id += 1;
        s.settings_mic_test_owns_stream = owned;
        s.settings_mic_test_request_id
    });
    // Arama bitince mikrofon kapanır ama eski ölçer kalır; yalnızca ona
    // bakılınca test açılıyor, çubuk hiç oynamıyordu.
    let ready = crate::audio::vu_analyser().is_some() && crate::audio::raw_mic_stream().is_some();
    let ok = ready || crate::audio::try_setup_local_audio(Default::default()).await.is_ok();
    if state::with(|s| s.settings_mic_test_request_id) != req {
        return;
    }
    if ok {
        // Oda dışındaki test kimseye gitmez: kendini susturmuş kullanıcı da
        // mikrofonunu deneyebilsin.
        if owned && state::with(|s| s.room.is_empty()) {
            if let Some(raw) = crate::audio::raw_mic_stream() {
                for track in raw.get_audio_tracks().iter() {
                    track.unchecked_into::<MediaStreamTrack>().set_enabled(true);
                }
            }
        }
        state::with_mut(|s| s.settings_mic_test_active = true);
        set_mic_test_button_state(true);
        crate::audio::setup_vu_meter();
    } else {
        state::with_mut(|s| s.settings_mic_test_owns_stream = false);
        toast::warn(&t("settings.micPermissionError"));
    }
}

pub fn set_settings_panel(name: &str) {
    for b in dom::qsa("[data-settings-panel]") {
        dom::toggle_class(&b, "active", dom::data(&b, "settingsPanel").as_deref() == Some(name));
    }
    for p in dom::qsa("[data-settings-content]") {
        dom::toggle_class(&p, "active", dom::data(&p, "settingsContent").as_deref() == Some(name));
    }
    if name != "voice" && state::with(|s| s.settings_mic_test_active) {
        stop_settings_mic_test();
    }
    if name == "media" {
        dom::spawn(crate::media::render_settings());
    } else {
        crate::media::release_settings_urls();
    }
    match name {
        "profile" => crate::shell::profile::render_editor(),
        "activity" => dom::spawn(crate::shell::activity::render_settings()),
        "account" => dom::spawn(render_account_settings()),
        "network" => crate::net_settings::open(),
        _ => {}
    }
}

fn date_value_ms(v: &serde_json::Value) -> Option<f64> {
    let ms = match v {
        serde_json::Value::Number(n) => n.as_f64()?,
        serde_json::Value::String(s) => js_sys::Date::new(&s.as_str().into()).get_time(),
        _ => return None,
    };
    (!ms.is_nan()).then_some(ms)
}

pub fn format_user_date_time(v: &serde_json::Value) -> String {
    let Some(ms) = date_value_ms(v) else { return "—".into() };
    let date = js_sys::Date::new(&ms.into());
    let opts = crate::jsobj! { "day" => "numeric", "month" => "long", "year" => "numeric" };
    let d = crate::js::call(&date, "toLocaleDateString", &[i18n::locale_tag(&i18n::lang()).into(), opts]).ok().and_then(|v| v.as_string()).unwrap_or_default();
    format!("{d} {}", i18n::format_time(ms, None))
}

/// 40 hex chars → readable groups of four (copy uses the raw value).
fn group_device_id(id: &str) -> String {
    id.chars().collect::<Vec<_>>().chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

const MASK: &str = "••••••••••••••••••••••••••••••••";

fn info_str(v: &serde_json::Value, k: &str) -> String {
    match &v[k] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub async fn render_account_settings() {
    let (Some(id_el), Some(code_el)) = (dom::by_id("settings-device-id"), dom::by_id("settings-login-code")) else { return };
    // Aşağıdaki beklemeler sürerken önceki hesabın kodu görünmesin, kopyalanmasın.
    ACCOUNT_CODE.with(|c| *c.borrow_mut() = None);
    set_login_code_visible(&code_el, None, false);
    let legacy = state::with(|s| s.account_kind == "legacy");
    let info = bridge::get_device_info().await;
    let set = |id: &str, text: &str| dom::set_text_id(id, if text.is_empty() { "—" } else { text });
    let s = info_str;
    if let Some(info) = &info {
        let did = s(info, "deviceId");
        dom::set_attr(&id_el, "data-raw", &did);
        dom::set_text(&id_el, &group_device_id(&did));
        set("settings-device-name", &s(info, "deviceName"));
        let release = s(info, "osRelease");
        let os = [s(info, "osName"), if release.is_empty() { String::new() } else { format!("({release})") }, s(info, "arch")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
        set("settings-device-os", &os);
        set("settings-device-cpu", &if s(info, "cpu").is_empty() { String::new() } else { format!("{} · {}", s(info, "cpu"), tv("settings.cpuCores", &[("n", &s(info, "cpuCores"))])) });
        set("settings-device-ram", &if info["ramGb"].as_f64().unwrap_or(0.0) > 0.0 { format!("{} GB", s(info, "ramGb")) } else { String::new() });
        set("settings-device-app", &s(info, "appVersion"));
        set("settings-device-first", &if info["firstSeen"].is_null() { String::new() } else { format_user_date_time(&info["firstSeen"]) });
    }
    let mut cloud_text = t("settings.cloudNotRegistered");
    let mut cloud_ok = false;
    if legacy {
        cloud_text = t("settings.cloudLegacy");
    } else if let Some(info) = info.as_ref().filter(|_| crate::supabase::available()) {
        if let Ok(rows) = crate::supabase::from("device_accounts").eq("device_id", &s(info, "deviceId")).order("last_seen", false).limit(1).select("last_seen").await {
            if let Some(row) = rows.as_array().and_then(|a| a.first()) {
                cloud_ok = true;
                cloud_text = tv("settings.cloudRegistered", &[("time", &format_user_date_time(&row["last_seen"]))]);
            }
        }
    }
    if let Some(c) = dom::by_id("settings-device-cloud") {
        dom::set_text(&c, &cloud_text);
        dom::toggle_class(&c, "is-ok", cloud_ok);
        dom::toggle_class(&c, "is-warn", !cloud_ok);
    }
    let text = info
        .as_ref()
        .map(|i| {
            [
                format!("{}: {}", t("settings.deviceId"), s(i, "deviceId")),
                format!("{}: {}", t("settings.deviceName"), s(i, "deviceName")),
                format!("{}: {} ({}) {}", t("settings.os"), s(i, "osName"), s(i, "osRelease"), s(i, "arch")),
                format!("{}: {} ({})", t("settings.cpu"), s(i, "cpu"), tv("settings.cpuCores", &[("n", &s(i, "cpuCores"))])),
                format!("{}: {} GB", t("settings.ram"), s(i, "ramGb")),
                format!("{}: {}", t("settings.appVersion"), s(i, "appVersion")),
                format!("{}: {}", t("settings.firstSeen"), if s(i, "firstSeen").is_empty() { "—".into() } else { s(i, "firstSeen") }),
                format!("{}: {}", t("settings.cloudStatus"), cloud_text),
            ]
            .join("\n")
        })
        .unwrap_or_default();
    DEVICE_INFO_TEXT.with(|d| *d.borrow_mut() = text);
    // Sayaç yalnızca sunucu hesabı yerlerini sayar; eski tip hesaplar sınıra
    // dahil değildir ve ayrı başlıkta listelenir.
    dom::set_text_id(
        "settings-device-accounts",
        &tv("settings.accountsServerCount", &[("n", &crate::accounts::device_accounts().len().to_string()), ("max", &crate::accounts::MAX_DEVICE_ACCOUNTS.to_string())]),
    );
    if let Some(list) = dom::by_id("settings-device-accounts-list") {
        let rows = crate::accounts::list_for_settings().await;
        let group = |title: &str, legacy: bool| {
            let items: String = rows.iter().filter(|a| (a["kind"] == "legacy") == legacy).map(account_row_html).collect();
            if items.is_empty() {
                items
            } else {
                format!(r#"<div class="settings-device-accounts-group">{}</div>{items}"#, dom::esc(&t(title)))
            }
        };
        list.set_inner_html(&format!("{}{}", group("settings.accountsServer", false), group("settings.accountsLegacyHead", true)));
    }
    dom::class_id("settings-login-code-cloud", "hidden", legacy);
    dom::class_id("settings-login-code-legacy", "hidden", !legacy);
    set_login_code_visible(&code_el, dom::by_id("settings-login-code-toggle"), false);
    load_account_code().await;
    crate::msg_backup::render_card();
}

fn account_row_html(acc: &serde_json::Value) -> String {
    let (kind, id) = (acc["kind"].as_str().unwrap_or("local"), acc["id"].as_str().unwrap_or(""));
    let active = acc["active"].as_bool().unwrap_or(false);
    let copy = t("settings.copyAccountId");
    format!(
        r#"<div class="settings-device-account{}"><div class="settings-device-account-main"><strong>{}</strong><code class="settings-device-account-id" title="{id}">{}</code></div><div class="settings-device-account-badges">{}<span class="settings-account-kind kind-{}">{}</span></div><button type="button" class="settings-icon-button settings-device-account-copy" title="{copy}" aria-label="{copy}: {id}" data-copy-account="{id}" {}>{}</button></div>"#,
        if active { r#" is-active" aria-current="true"# } else { "" },
        dom::esc(acc["name"].as_str().unwrap_or("")),
        if id.is_empty() { "—".into() } else { dom::esc(id) },
        if active { format!(r#"<span class="settings-account-active">{}</span>"#, dom::esc(&t("settings.accountActive"))) } else { String::new() },
        dom::esc(kind),
        dom::esc(&t(match kind {
            "code" => "settings.accountKindCode",
            "legacy" => "settings.accountKindLegacy",
            _ => "settings.accountKindLocal",
        })),
        if id.is_empty() { "disabled" } else { "" },
        crate::shell::ui::icon("copy", 14),
        id = dom::esc(id),
        copy = dom::esc(&copy)
    )
}

// Giriş kodu: "Hesap ve Cihaz" ile "Bağlantılar > Yeni cihaz bağlama" aynı
// önbelleği ve aynı göster/gizle mantığını kullanır.

/// Etkin sunucu hesabının giriş kodunu yükler; `false`: kod yok.
pub async fn load_account_code() -> bool {
    ACCOUNT_CODE.with(|c| *c.borrow_mut() = None);
    if state::with(|s| s.account_kind != "cloud") {
        return false;
    }
    let owner = state::friend_id();
    let code = bridge::get_account_code(crate::accounts::current_slot()).await.filter(|c| !c.is_empty());
    // Yanıt beklerken hesap değiştiyse kod başkasınındır.
    if state::friend_id() == owner {
        ACCOUNT_CODE.with(|c| *c.borrow_mut() = code);
    }
    ACCOUNT_CODE.with(|c| c.borrow().is_some())
}

pub fn copy_account_code() {
    copy_settings_text(&ACCOUNT_CODE.with(|c| c.borrow().clone()).unwrap_or_default());
}

fn set_login_code_visible(code_el: &Element, button: Option<HtmlElement>, show: bool) {
    let code = ACCOUNT_CODE.with(|c| c.borrow().clone()).filter(|_| show);
    dom::toggle_class(code_el, "is-masked", code.is_none());
    dom::set_text(code_el, code.as_deref().unwrap_or(MASK));
    if let Some(b) = button {
        let key = if code.is_some() { "settings.hide" } else { "settings.show" };
        dom::set_attr(&b, "data-i18n", key);
        dom::set_text(&b, &t(key));
    }
}

pub fn toggle_login_code(code_id: &str, button_id: &str) {
    if let Some(el) = dom::by_id(code_id).filter(|_| ACCOUNT_CODE.with(|c| c.borrow().is_some())) {
        set_login_code_visible(&el, dom::by_id(button_id), dom::has_class(&el, "is-masked"));
    }
}

fn copy_settings_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let p = dom::copy_to_clipboard(text);
    dom::spawn(async move {
        match crate::js::await_promise(p).await {
            Ok(_) => toast::ok(&t("settings.copied")),
            Err(_) => toast::danger(&t("settings.copyFailed")),
        }
    });
}

fn init_account_settings() {
    dom::on_click("settings-device-id-copy", |_| {
        let raw = dom::by_id("settings-device-id").and_then(|e| dom::data(&e, "raw")).unwrap_or_default();
        if raw.len() == 40 && raw.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
            copy_settings_text(&raw);
        }
    });
    dom::on_click("settings-device-copy-all", |_| copy_settings_text(&DEVICE_INFO_TEXT.with(|d| d.borrow().clone())));
    dom::on_click("settings-migrate-legacy", |e| {
        let Some(btn) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) else { return };
        dom::spawn(async move {
            let (name, id) = (Some(state::my_name()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Anonim".into()), Some(state::friend_id()).filter(|f| !f.is_empty()).unwrap_or_else(|| "—".into()));
            // Madde madde açıklama ortalanınca okunmuyor: bu onayda sola hizalı.
            let align = |v: &str| {
                if let Some(m) = dom::by_id("generic-confirm-message") {
                    dom::set_style(&m, "text-align", v);
                }
            };
            align("left");
            let ok = crate::modals::confirm_with(&t("settings.migrateLegacy"), &tv("settings.migrateConfirm", &[("name", &name), ("id", &id)]), false, "").await;
            align("");
            if !ok {
                return;
            }
            let _ = btn.toggle_attribute_with_force("disabled", true);
            match crate::accounts::migrate_legacy_account().await {
                Ok(_) => {
                    toast::ok(&t("settings.migrateDone"));
                    render_account_settings().await;
                }
                Err(err) => toast::danger(&format!("{}{err}", t("settings.migrateFailed"))),
            }
            let _ = btn.toggle_attribute_with_force("disabled", false);
        });
    });
    dom::on_click("settings-login-code-copy", |_| copy_account_code());
    dom::on_click("settings-login-code-toggle", |_| toggle_login_code("settings-login-code", "settings-login-code-toggle"));
    dom::on_click("settings-device-accounts-list", |e| {
        if let Some(b) = dom::closest(&e, "[data-copy-account]") {
            copy_settings_text(&dom::data(&b, "copyAccount").unwrap_or_default());
        }
    });
}

fn update_dns_provider_desc() {
    let key = match select_value("user-dns-provider").as_str() {
        "quad9" => "settings.dnsDescQuad9",
        "google" => "settings.dnsDescGoogle",
        "system" => "settings.dnsDescSystem",
        _ => "settings.dnsDescCloudflare",
    };
    dom::set_text_id("dns-provider-desc", &t(key));
}

fn sync_dns_provider_select() {
    if dom::by_id("user-dns-provider").is_none() {
        return;
    }
    dom::spawn(async {
        if let Some(p) = bridge::get_dns_provider().await {
            if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("user-dns-provider") {
                sel.set_value(&p);
            }
        }
        update_dns_provider_desc();
    });
}

pub fn open_user_settings(panel: &str) {
    let Some(modal) = dom::by_id("settings-modal") else { return };
    if with_preview(|p| p.dirty) {
        revert_unsaved_settings_preview();
    }
    dom::remove_class(&modal, "hidden");
    set_settings_panel(panel);
    let profile_name = {
        let my = state::my_name();
        if !my.is_empty() {
            my
        } else {
            storage::get("teamsync_profile").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["name"].as_str().map(str::to_string)).unwrap_or_else(|| "Kankord".into())
        }
    };
    dom::set_text_id("settings-profile-name", &profile_name);
    for (id, key) in [("user-turn-url", "teamsync_turn_url"), ("user-turn-user", "teamsync_turn_user"), ("user-turn-pass", "teamsync_turn_pass")] {
        dom::set_value(id, &storage::get(key).unwrap_or_default());
    }
    sync_dns_provider_select();
    dom::set_checked("user-settings-ptt", storage::get("teamsync_ptt_enabled").as_deref() == Some("1"));
    crate::shortcuts::sync_ptt_key_ui();
    dom::set_checked("user-settings-noise-suppression", storage::get(USER_NOISE_SUPPRESSION_KEY).as_deref() != Some("0"));
    let q = storage::get(USER_QUALITY_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let v = select_value("quality-select");
        if v.is_empty() { "medium".into() } else { v }
    });
    if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("user-quality-select") {
        sel.set_value(&q);
    }
    if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("user-stream-fps") {
        sel.set_value(&storage::get(USER_STREAM_FPS_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| "30".into()));
    }
    dom::set_checked("user-stream-previews", storage::get(USER_STREAM_PREVIEWS_KEY).as_deref() != Some("0"));
    dom::set_checked("user-share-system-audio", storage::get(USER_SHARE_SYSTEM_AUDIO_KEY).as_deref() == Some("1"));
    apply_microphone_volume(read_percent_preference(USER_MIC_VOLUME_KEY, 100) as f64, false);
    apply_speaker_volume(read_percent_preference(USER_SPEAKER_VOLUME_KEY, 100) as f64, false);
    dom::spawn(populate_settings_audio_devices());
    check_radio("settings-language", &i18n::lang());
    theme::apply_simple_ui(theme::simple_ui_enabled(), false);
    theme::apply_motion_fx(theme::motion_fx_enabled(), false);
    theme::sync_theme_selection(None);
    sync_audio_device_selects();
    sync_time_format_selection();
    sync_hardware_acceleration_checkbox();
}

fn close_settings_window(revert: bool) {
    stop_settings_mic_test();
    crate::media::release_settings_urls();
    if revert {
        revert_unsaved_settings_preview();
    }
    dom::class_id("settings-modal", "hidden", true);
}

async fn save_user_settings() {
    let turn_url = dom::value("user-turn-url").trim().to_string();
    let turn_user = dom::value("user-turn-user").trim().to_string();
    let turn_pass = dom::value("user-turn-pass").trim().to_string();
    let ptt = dom::checked("user-settings-ptt");
    let noise = dom::input("user-settings-noise-suppression").is_none_or(|i| i.checked());
    let quality = select_value("user-quality-select");
    let fps = select_value("user-stream-fps");
    let previews = dom::checked("user-stream-previews");
    let system_audio = dom::checked("user-share-system-audio");
    let theme_v = checked_value("settings-theme").unwrap_or_else(theme::user_theme);
    let simple = dom::input("user-settings-simple-ui").is_none_or(|i| i.checked());

    storage::set("teamsync_turn_url", &turn_url);
    storage::set("teamsync_turn_user", &turn_user);
    storage::set("teamsync_turn_pass", &turn_pass);
    storage::set("teamsync_ptt_enabled", if ptt { "1" } else { "0" });
    storage::set(USER_NOISE_SUPPRESSION_KEY, if noise { "1" } else { "0" });
    storage::set(USER_QUALITY_KEY, &quality);
    storage::set(USER_STREAM_FPS_KEY, &fps);
    storage::set(USER_STREAM_PREVIEWS_KEY, if previews { "1" } else { "0" });
    storage::set(USER_SHARE_SYSTEM_AUDIO_KEY, if system_audio { "1" } else { "0" });
    theme::apply_simple_ui(simple, true);
    theme::apply_motion_fx(dom::checked("user-settings-motion-fx"), true);
    theme::apply_user_theme(&theme_v, true);
    apply_microphone_volume(dom::value("user-mic-volume").parse().unwrap_or(100.0), true);
    apply_speaker_volume(dom::value("user-speaker-volume").parse().unwrap_or(100.0), true);

    // Yalnızca bu pencerede gerçekten seçilen cihaz yazılır: kayıtlı kulaklık o
    // an takılı değilse kutu "varsayılan"ı gösterir ve başka bir ayarı
    // kaydetmek kulaklık seçimini siliyordu.
    let chosen = with_preview(|p| [(p.mic_device_id.clone(), USER_MIC_DEVICE_KEY), (p.speaker_device_id.clone(), USER_SPEAKER_DEVICE_KEY)]);
    for (id, key) in chosen {
        match id.as_deref() {
            None => {}
            Some("") => storage::remove(key),
            Some(id) => storage::set(key, id),
        }
    }
    let time_format = checked_value("settings-time-format").unwrap_or_else(i18n::saved_time_format);
    storage::set(USER_TIME_FORMAT_KEY, &time_format);
    let language = checked_value("settings-language").unwrap_or_else(i18n::lang);
    if let Some(hw) = HW_PENDING.with(|h| h.borrow_mut().take()) {
        bridge::set_hardware_acceleration(hw).await;
        toast::info(&t("settings.hwSaved"));
    }
    clear_settings_preview();
    // Saved explicitly even when it looks unchanged: with nothing stored the
    // default is the system language, and choosing it would never be written.
    if language != i18n::saved_language() {
        apply_user_language(&language, true);
    } else {
        storage::set(USER_LANGUAGE_KEY, &language);
    }
    sync_audio_device_selects();
    crate::audio::apply_speaker_to_all();
    update_settings_time_preview();

    dom::set_value("turn-url", &turn_url);
    dom::set_value("turn-user", &turn_user);
    dom::set_value("turn-pass", &turn_pass);
    dom::set_checked("settings-ptt", ptt);
    if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("quality-select") {
        sel.set_value(&quality);
    }
    if !state::with(|s| s.room.is_empty()) {
        crate::mic::apply_ptt_mode(ptt);
    }
    crate::audio::apply_room_noise_suppression(noise).await;
    if dom::by_id("settings-save-status").is_some() {
        dom::set_text_id("settings-save-status", &t("settings.saved"));
        dom::set_timeout(1800, || dom::set_text_id("settings-save-status", &t("settings.savedLocally")));
    }
    toast::info(&t("settings.saved"));
    close_settings_window(false);
}

/// Wires the settings window once at startup.
pub fn init_user_settings() {
    if let Some(m) = dom::by_id("settings-modal") {
        if m.parent_element().is_none_or(|p| !p.is_same_node(Some(&dom::body()))) {
            let _ = dom::body().append_child(&m);
        }
    }
    state::with_mut(|s| s.use_ai = storage::get(USER_NOISE_SUPPRESSION_KEY).as_deref() != Some("0"));
    // Noise suppression is a personal setting now; hide the old room-level toggles.
    for id in ["join-useAI", "create-useAI"] {
        if let Some(o) = dom::by_id(id).and_then(|i| dom::closest_el(&i, ".premium-option")) {
            dom::set_display(&o, "none");
        }
    }
    if let Some(row) = dom::by_id("founder-noise-suppression").and_then(|i| dom::closest_el(&i, r#"div[style*="justify-content"]"#)) {
        dom::set_display(&row, "none");
        if let Some(n) = row.next_element_sibling().and_then(|n| n.dyn_into::<HtmlElement>().ok()) {
            dom::set_display(&n, "none");
        }
    }
    render_language_options();
    theme::init_editor();
    theme::bind_settings_inputs();
    theme::apply_simple_ui(theme::simple_ui_enabled(), false);
    theme::apply_motion_fx(theme::motion_fx_enabled(), false);
    theme::apply_user_theme(&theme::user_theme(), false);
    apply_user_language(&i18n::lang(), false);
    if let Some(q) = storage::get(USER_QUALITY_KEY).filter(|s| !s.is_empty()) {
        if let Some(sel) = dom::by_id_as::<HtmlSelectElement>("quality-select") {
            sel.set_value(&q);
        }
    }
    apply_microphone_volume(read_percent_preference(USER_MIC_VOLUME_KEY, 100) as f64, false);
    apply_speaker_volume(read_percent_preference(USER_SPEAKER_VOLUME_KEY, 100) as f64, false);

    for b in dom::qsa("[data-settings-panel]") {
        let b2 = b.clone();
        dom::on_el(&b, "click", move |_| set_settings_panel(&dom::data(&b2, "settingsPanel").unwrap_or_default()));
    }
    dom::on_click("menu-settings", |_| open_user_settings("general"));
    dom::on_click("settings", |_| open_user_settings("general"));
    dom::on_click("settings-v2-close", |_| close_settings_window(true));
    dom::on_click("settings-v2-save", |_| dom::spawn(save_user_settings()));
    init_account_settings();
    dom::on_click("user-mic-test", |_| dom::spawn(toggle_settings_mic_test()));
    dom::on_id("user-mic-volume", "input", |_| {
        mark_settings_dirty();
        apply_microphone_volume(dom::value("user-mic-volume").parse().unwrap_or(100.0), false);
    });
    dom::on_id("user-speaker-volume", "input", |_| {
        mark_settings_dirty();
        apply_speaker_volume(dom::value("user-speaker-volume").parse().unwrap_or(100.0), false);
    });
    dom::on_id("user-mic-select", "change", |_| {
        mark_settings_dirty();
        let v = select_value("user-mic-select");
        with_preview(|p| p.mic_device_id = Some(v));
        if !state::with(|s| s.room.is_empty()) || crate::audio::raw_mic_stream().is_some() {
            dom::spawn(async {
                let _ = crate::audio::try_setup_local_audio(Default::default()).await;
                crate::audio::setup_vu_meter();
            });
        }
    });
    dom::on_id("user-speaker-select", "change", |_| {
        mark_settings_dirty();
        let v = select_value("user-speaker-select");
        with_preview(|p| p.speaker_device_id = Some(v));
        crate::audio::apply_speaker_to_all();
    });
    dom::on_click("user-broadcast-advanced-toggle", |e| {
        let Some(b) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) else { return };
        let expanded = b.get_attribute("aria-expanded").as_deref() != Some("true");
        dom::set_attr(&b, "aria-expanded", &expanded.to_string());
        dom::class_id("user-broadcast-advanced", "hidden", !expanded);
    });
    // Language radios are re-rendered on every language change: delegate.
    if let Some(c) = dom::qs(".language-options") {
        dom::on_el(&c, "change", |e| {
            let Some(i) = dom::event_target_el(&e).and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
            if i.name() == "settings-language" && i.checked() {
                mark_settings_dirty();
                apply_user_language(&i.value(), false);
            }
        });
    }
    for r in dom::qsa(r#"input[name="settings-time-format"]"#) {
        let r2: HtmlInputElement = r.clone().unchecked_into();
        dom::on_el(&r, "change", move |_| {
            if r2.checked() {
                mark_settings_dirty();
                with_preview(|p| p.time_format = Some(r2.value()));
                update_settings_time_preview();
            }
        });
    }
    if let Some(hw) = dom::input("user-settings-hwaccel") {
        let h2 = hw.clone();
        dom::on_el(&hw, "change", move |_| {
            mark_settings_dirty();
            HW_PENDING.with(|h| *h.borrow_mut() = Some(h2.checked()));
        });
    }
    dom::on_id("user-dns-provider", "change", |_| {
        update_dns_provider_desc();
        let v = select_value("user-dns-provider");
        dom::spawn(async move {
            if bridge::set_dns_provider(&v).await {
                toast::info(&t("toast.dnsApplied"));
            }
        });
    });
    if let Ok(md) = dom::window().navigator().media_devices() {
        dom::on_el(&md, "devicechange", |_| dom::spawn(populate_settings_audio_devices()));
    }
    i18n::observe_legacy_text();
    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        if dom::as_kb(&e).is_some_and(|k| k.code() == "Escape") && dom::by_id("settings-modal").is_some_and(|m| !dom::has_class(&m, "hidden")) {
            close_settings_window(true);
        }
    });
}
