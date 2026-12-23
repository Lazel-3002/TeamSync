//! Shortcut centre: Settings → Shortcuts panel and the single suppression
//! gate (port of renderer.js L14260-14775).
//!
//! Design (unchanged):
//! 1. The gate is the only place app shortcuts run. M/D/S/R/F are always
//!    swallowed here (stopImmediatePropagation), so nothing else acts on them.
//! 2. Safety exceptions: Ctrl+X ×2 kill switch (native), Escape (never
//!    swallowed), push-to-talk (exempt from suppression, only rebindable).

use crate::i18n::t;
use crate::{dom, state, storage, toast};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{Event, HtmlElement, HtmlInputElement, KeyboardEvent};

const ENABLED_KEY: &str = "teamsync_shortcuts_enabled";
const BINDINGS_KEY: &str = "teamsync_shortcut_bindings";
const LEGACY_CODES: &[&str] = &["KeyM", "KeyD", "KeyS", "KeyR", "KeyF"];
/// Uygulamada kamera yok: satır gizli, tuş serbest.
const HIDDEN: &[&str] = &["camera"];
const ACTIVITY_CARD_IDS: &[&str] = &["wb-card", "wt-card", "sb-card", "uno-card", "poll-card", "lvs-card", "wheel-card", "vampire-card", "namecity-card"];
const MODIFIER_CODES: &[&str] = &["ControlLeft", "ControlRight", "AltLeft", "AltRight", "ShiftLeft", "ShiftRight", "MetaLeft", "MetaRight"];

struct Def {
    id: &'static str,
    name_key: &'static str,
    desc_key: &'static str,
    code: &'static str,
    toggleable: bool,
    run: Option<fn()>,
}

fn shell_target(shell_id: &str, room_id: &str) {
    dom::click_id(if crate::shell::core::is_active() { shell_id } else { room_id });
}

const DEFS: &[Def] = &[
    Def { id: "mic", name_key: "shortcut.mic", desc_key: "shortcut.micDesc", code: "KeyM", toggleable: true, run: Some(|| shell_target("up-mic", "mic")) },
    Def { id: "deafen", name_key: "shortcut.deafen", desc_key: "shortcut.deafenDesc", code: "KeyD", toggleable: true, run: Some(|| shell_target("up-deaf", "deaf")) },
    Def { id: "camera", name_key: "shortcut.camera", desc_key: "shortcut.cameraDesc", code: "KeyC", toggleable: true, run: None },
    Def {
        id: "share",
        name_key: "shortcut.share",
        desc_key: "shortcut.shareDesc",
        code: "KeyS",
        toggleable: true,
        run: Some(|| {
            if crate::shell::core::is_call_visible() {
                dom::click_id("share")
            }
        }),
    },
    Def {
        id: "record",
        name_key: "shortcut.record",
        desc_key: "shortcut.recordDesc",
        code: "KeyR",
        toggleable: true,
        run: Some(|| {
            if crate::shell::core::is_call_visible() {
                dom::click_id("rec")
            }
        }),
    },
    Def {
        id: "fullscreen",
        name_key: "shortcut.fullscreen",
        desc_key: "shortcut.fullscreenDesc",
        code: "KeyF",
        toggleable: true,
        run: Some(|| {
            if crate::focus::focused().is_some() {
                crate::focus::toggle_focus_fullscreen()
            }
        }),
    },
    // Registered natively (global hook); only the key is stored here.
    Def { id: "ptt", name_key: "shortcut.ptt", desc_key: "shortcut.pttDesc", code: "Space", toggleable: false, run: None },
];

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Binding {
    pub code: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub enabled: bool,
}

struct Rebind {
    id: &'static str,
    button: HtmlElement,
    previous: String,
    key: dom::Listener,
    blur: dom::Listener,
}

thread_local! {
    static REBIND: RefCell<Option<Rebind>> = const { RefCell::new(None) };
    static BADGE: RefCell<Option<bool>> = const { RefCell::new(None) };
}

fn def(id: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.id == id)
}

pub fn master_enabled() -> bool {
    storage::get(ENABLED_KEY).as_deref() != Some("0")
}

fn read_bindings() -> Map<String, Value> {
    match storage::get_value(BINDINGS_KEY) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn write_bindings(m: &Map<String, Value>) {
    storage::set_json(BINDINGS_KEY, m);
}

/// Saved value merged over the default.
pub fn binding(id: &str) -> Option<Binding> {
    let d = def(id)?;
    let saved = read_bindings().get(id).cloned().unwrap_or(Value::Null);
    let flag = |k: &str| saved.get(k).map(|v| v.as_bool().unwrap_or(false)).unwrap_or(false);
    Some(Binding {
        code: saved["code"].as_str().filter(|c| !c.is_empty()).unwrap_or(d.code).to_string(),
        ctrl: flag("ctrl"),
        alt: flag("alt"),
        shift: flag("shift"),
        enabled: !d.toggleable || saved["enabled"] != json!(false),
    })
}

fn combo(e: &KeyboardEvent) -> Binding {
    Binding { code: e.code(), ctrl: e.ctrl_key() || e.meta_key(), alt: e.alt_key(), shift: e.shift_key(), enabled: true }
}

fn matches(b: &Binding, c: &Binding) -> bool {
    !b.code.is_empty() && b.code == c.code && b.ctrl == c.ctrl && b.alt == c.alt && b.shift == c.shift
}

pub fn key_label(code: &str) -> String {
    if let Some(k) = code.strip_prefix("Key").filter(|k| k.len() == 1) {
        return k.into();
    }
    if let Some(d) = code.strip_prefix("Digit").filter(|k| k.len() == 1) {
        return d.into();
    }
    if let Some(d) = code.strip_prefix("Numpad").filter(|k| k.len() == 1 && k.chars().all(|c| c.is_ascii_digit())) {
        return format!("Num {d}");
    }
    if is_fkey(code) {
        return code.into();
    }
    match code {
        "Space" => "Space", "Escape" => "Esc", "Enter" => "Enter", "NumpadEnter" => "Num Enter", "Tab" => "Tab",
        "Backspace" => "Backspace", "Delete" => "Delete", "Insert" => "Insert", "Home" => "Home", "End" => "End",
        "PageUp" => "PgUp", "PageDown" => "PgDn", "ArrowUp" => "↑", "ArrowDown" => "↓", "ArrowLeft" => "←",
        "ArrowRight" => "→", "Minus" => "-", "Equal" => "=", "BracketLeft" => "[", "BracketRight" => "]",
        "Backslash" => "\\", "Semicolon" => ";", "Quote" => "'", "Comma" => ",", "Period" => ".", "Slash" => "/",
        "Backquote" => "`", "CapsLock" => "CapsLock",
        other => other,
    }
    .into()
}

fn is_fkey(code: &str) -> bool {
    code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| (1..=24).contains(&n))
}

pub fn combo_label(b: &Binding) -> String {
    if b.code.is_empty() {
        return t("settings.shortcutUnassigned");
    }
    let mut parts: Vec<String> = Vec::new();
    if b.ctrl {
        parts.push("Ctrl".into());
    }
    if b.alt {
        parts.push("Alt".into());
    }
    if b.shift {
        parts.push("Shift".into());
    }
    parts.push(key_label(&b.code));
    parts.join(" + ")
}

/// Accelerator key name understood by the native hook (`parse_accelerator`).
pub fn accelerator_key(code: &str) -> Option<String> {
    if let Some(k) = code.strip_prefix("Key").filter(|k| k.len() == 1) {
        return Some(k.into());
    }
    if let Some(d) = code.strip_prefix("Digit").filter(|k| k.len() == 1) {
        return Some(d.into());
    }
    if let Some(d) = code.strip_prefix("Numpad").filter(|k| k.len() == 1 && k.chars().all(|c| c.is_ascii_digit())) {
        return Some(format!("num{d}"));
    }
    if is_fkey(code) {
        return Some(code.into());
    }
    let k = match code {
        "Space" => "Space", "Escape" => "Escape", "Enter" | "NumpadEnter" => "Return", "Tab" => "Tab",
        "Backspace" => "Backspace", "Delete" => "Delete", "Insert" => "Insert", "Home" => "Home", "End" => "End",
        "PageUp" => "PageUp", "PageDown" => "PageDown", "ArrowUp" => "Up", "ArrowDown" => "Down",
        "ArrowLeft" => "Left", "ArrowRight" => "Right", "Minus" => "-", "Equal" => "=", "BracketLeft" => "[",
        "BracketRight" => "]", "Backslash" => "\\", "Semicolon" => ";", "Quote" => "'", "Comma" => ",",
        "Period" => ".", "Slash" => "/", "Backquote" => "`",
        _ => return None,
    };
    Some(k.into())
}

pub fn accelerator(b: &Binding) -> Option<String> {
    let key = accelerator_key(&b.code)?;
    let mut parts: Vec<String> = Vec::new();
    if b.ctrl {
        parts.push("CommandOrControl".into());
    }
    if b.alt {
        parts.push("Alt".into());
    }
    if b.shift {
        parts.push("Shift".into());
    }
    parts.push(key);
    Some(parts.join("+"))
}

// ------------------------------------------------------------------ gate

fn remote_control_engaged() -> bool {
    state::with(|s| s.active_control.is_some() || s.controlled_by.is_some())
}

pub fn is_typing_target(el: Option<web_sys::Element>) -> bool {
    let Some(el) = el else { return false };
    if matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT" | "WEBVIEW" | "IFRAME") {
        return true;
    }
    el.dyn_ref::<HtmlElement>().is_some_and(|h| h.is_content_editable())
}

/// An activity card is in the foreground (its own keys win).
fn activity_foreground() -> bool {
    // With the call view in the background (DM/friends page) cards don't count.
    if !crate::shell::core::is_call_visible() {
        return false;
    }
    if crate::focus::focused().is_some_and(|c| ACTIVITY_CARD_IDS.contains(&c.id().as_str())) {
        return true;
    }
    let active = dom::active_element();
    for id in ACTIVITY_CARD_IDS {
        let Some(card) = dom::by_id(id) else { continue };
        if dom::has_class(&card, "hidden") {
            continue;
        }
        // Vampire Villager covers the whole screen: visible = foreground.
        if *id == "vampire-card" {
            return true;
        }
        if active.as_ref().is_some_and(|a| card.contains(Some(a))) {
            return true;
        }
    }
    false
}

fn overlay_foreground() -> bool {
    dom::by_id("img-lightbox").is_some_and(|l| !dom::has_class(&l, "hidden")) || dom::qs(".modal:not(.hidden)").is_some()
}

pub fn is_suppressed(e: &Event) -> bool {
    remote_control_engaged()
        || is_typing_target(dom::event_target_el(e))
        || is_typing_target(dom::active_element())
        || activity_foreground()
        || overlay_foreground()
}

/// The single decision point.
pub fn allowed(id: &str, e: &Event) -> bool {
    let Some(b) = binding(id) else { return false };
    if id == "ptt" {
        return true;
    }
    master_enabled() && b.enabled && !is_suppressed(e)
}

fn gate_keydown(e: Event) {
    if REBIND.with(|r| r.borrow().is_some()) {
        return;
    }
    let Some(k) = dom::as_kb(&e).cloned() else { return };
    // Escape is never swallowed (safety exit).
    if k.code() == "Escape" {
        return;
    }
    if dom::event_target_el(&e).is_some_and(|t| matches!(t.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")) {
        return;
    }
    let c = combo(&k);
    let m = DEFS.iter().find(|d| d.run.is_some() && binding(d.id).is_some_and(|b| matches(&b, &c)));
    // Ctrl/Cmd+F aşağıda yutulurdu; ekrandaki arama burada açılır.
    if m.is_none() && c.code == "KeyF" && c.ctrl && !c.alt && !c.shift {
        e.stop_immediate_propagation();
        if dom::by_id("file-preview-modal").is_some_and(|p| !dom::has_class(&p, "hidden")) {
            if dom::by_id("fp-search").is_some_and(|s| !dom::has_class(&s, "hidden")) {
                e.prevent_default();
                if let Some(i) = dom::input("fp-search-input") {
                    let _ = i.focus();
                    i.select();
                }
            }
        } else if crate::shell::core::current_view() == "dm" && !overlay_foreground() {
            e.prevent_default();
            crate::teams::shell_teams::open_find();
        }
        return;
    }
    if m.is_none() && !LEGACY_CODES.contains(&k.code().as_str()) {
        return;
    }
    e.stop_immediate_propagation();
    let Some(d) = m else { return };
    // Basılı tutulan tuş aç/kapat kısayolunu tekrar tekrar çevirmesin.
    if k.repeat() {
        return;
    }
    if allowed(d.id, &e) {
        if let Some(run) = d.run {
            run();
        }
    }
}

pub fn ptt_accelerator() -> String {
    binding("ptt").and_then(|b| accelerator(&b)).unwrap_or_else(|| "Space".into())
}

/// The key by position, for the native hook.
pub fn ptt_hook_binding() -> Option<Value> {
    let b = binding("ptt").filter(|b| !b.code.is_empty())?;
    Some(json!({ "code": b.code, "ctrl": b.ctrl, "alt": b.alt, "shift": b.shift }))
}

pub fn matches_ptt_release_key(e: &KeyboardEvent) -> bool {
    binding("ptt").is_some_and(|b| !b.code.is_empty() && e.code() == b.code)
}

fn apply_ptt_shortcut() {
    if state::with(|s| s.ptt_mode && !s.room.is_empty()) {
        crate::bridge::register_ptt(&ptt_accelerator(), ptt_hook_binding().as_ref());
    }
}

/// Ses sekmesindeki Bas-Konuş tuşu satırı ve açıklaması: Kısayollar sayfasıyla
/// aynı kaydı kullanır, biri değişince ikisi de tazelenir.
pub fn sync_ptt_key_ui() {
    let Some(b) = binding("ptt") else { return };
    let label = combo_label(&b);
    let desc = crate::i18n::tv("settings.pttDesc", &[("key", &label)]);
    dom::set_text_id("user-settings-ptt-desc", &desc);
    dom::set_text_id("settings-ptt-desc", &desc);
    let enabled = dom::checked("user-settings-ptt");
    dom::class_id("user-ptt-key-row", "is-disabled", !enabled);
    if let Some(btn) = dom::by_id_as::<web_sys::HtmlButtonElement>("user-ptt-key") {
        if !is_rebinding(&btn) {
            dom::set_text(&btn, &label);
        }
        btn.set_disabled(!enabled);
        btn.set_title(&t("settings.shortcutRebind"));
        dom::set_attr(&btn, "aria-label", &format!("{}: {label} — {}", t("settings.pttKey"), t("settings.shortcutRebind")));
    }
    if let Some(reset) = dom::by_id_as::<web_sys::HtmlButtonElement>("user-ptt-key-reset") {
        let default = def("ptt").is_some_and(|d| b.code == d.code && !b.ctrl && !b.alt && !b.shift);
        reset.set_disabled(!enabled || default);
    }
    if !enabled {
        set_ptt_key_message("");
    }
}

fn is_rebinding(button: &web_sys::Element) -> bool {
    REBIND.with(|r| r.borrow().as_ref().is_some_and(|r| r.button.is_same_node(Some(button))))
}

fn set_ptt_key_message(text: &str) {
    if let Some(msg) = dom::by_id("user-ptt-key-msg") {
        dom::set_text(&msg, text);
        dom::toggle_class(&msg, "hidden", text.is_empty());
        dom::set_attr(&msg, "data-tone", "warn");
    }
}

/// Kısayol kaydı değişti: iki ekran da aynı anda güncellenir.
fn bindings_changed(id: &str) {
    render_settings();
    sync_ptt_key_ui();
    if id == "ptt" {
        set_ptt_key_message("");
        apply_ptt_shortcut();
    }
}

// --------------------------------------------------------------- settings

fn set_enabled(id: &str, on: bool) {
    let mut m = read_bindings();
    let e = m.entry(id.to_string()).or_insert_with(|| json!({}));
    if !e.is_object() {
        *e = json!({});
    }
    e["enabled"] = json!(on);
    write_bindings(&m);
    render_settings();
}

fn reset_one(id: &str) {
    let mut m = read_bindings();
    m.remove(id);
    write_bindings(&m);
    bindings_changed(id);
}

fn reset_all() {
    storage::remove(BINDINGS_KEY);
    storage::remove(ENABLED_KEY);
    bindings_changed("ptt");
    toast::ok(&t("settings.shortcutUpdated"));
}

fn cancel_rebind() {
    if let Some(r) = REBIND.with(|r| r.borrow_mut().take()) {
        r.key.remove();
        r.blur.remove();
        dom::remove_class(&r.button, "listening");
        dom::set_text(&r.button, &r.previous);
    }
}

fn on_rebind_key(e: Event) {
    let Some(id) = REBIND.with(|r| r.borrow().as_ref().map(|r| r.id)) else { return };
    // Window capture: no other listener (lightbox, modal Esc) sees this key.
    e.prevent_default();
    e.stop_immediate_propagation();
    let Some(k) = dom::as_kb(&e).cloned() else { return };
    if MODIFIER_CODES.contains(&k.code().as_str()) {
        return;
    }
    if k.code() == "Escape" {
        cancel_rebind();
        return;
    }
    let c = combo(&k);
    if accelerator_key(&c.code).is_none() {
        cancel_rebind();
        return;
    }
    if let Some(clash) = DEFS.iter().find(|d| d.id != id && !HIDDEN.contains(&d.id) && binding(d.id).is_some_and(|b| matches(&b, &c))) {
        cancel_rebind();
        let message = format!("{}: {}", t("settings.shortcutConflict"), t(clash.name_key));
        if id == "ptt" {
            set_ptt_key_message(&message);
        }
        toast::warn(&message);
        return;
    }
    let mut m = read_bindings();
    let entry = m.entry(id.to_string()).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    entry["code"] = json!(c.code);
    entry["ctrl"] = json!(c.ctrl);
    entry["alt"] = json!(c.alt);
    entry["shift"] = json!(c.shift);
    write_bindings(&m);
    cancel_rebind();
    bindings_changed(id);
    toast::ok(&t("settings.shortcutUpdated"));
}

fn begin_rebind(id: &'static str, button: HtmlElement) {
    cancel_rebind();
    let previous = dom::text_of(&button);
    dom::add_class(&button, "listening");
    dom::set_text(&button, &t("settings.shortcutListening"));
    let key = dom::Listener::new(dom::window().as_ref(), "keydown", true, on_rebind_key);
    let blur = dom::Listener::new(dom::window().as_ref(), "blur", false, |_| cancel_rebind());
    REBIND.with(|r| *r.borrow_mut() = Some(Rebind { id, button, previous, key, blur }));
}

pub fn render_settings() {
    let Some(list) = dom::by_id("user-shortcuts-list") else { return };
    cancel_rebind();
    let master = master_enabled();
    dom::set_checked("user-shortcuts-enabled", master);
    dom::toggle_class(&list, "shortcuts-list-off", !master);
    list.set_inner_html("");
    for d in DEFS {
        let Some(b) = binding(d.id) else { continue };
        let row = dom::create_with("div", "shortcut-row", "");
        dom::set_attr(&row, "data-shortcut-id", d.id);
        if HIDDEN.contains(&d.id) {
            dom::set_display(&row, "none");
        }
        let info = dom::create_with("div", "shortcut-info", "");
        let name = dom::create("strong");
        dom::set_text(&name, &t(d.name_key));
        let desc = dom::create("p");
        dom::set_text(&desc, &t(d.desc_key));
        let _ = info.append_child(&name);
        let _ = info.append_child(&desc);
        let key_btn = dom::create_with("button", "shortcut-key", "");
        dom::set_attr(&key_btn, "type", "button");
        dom::set_text(&key_btn, &combo_label(&b));
        key_btn.set_title(&t("settings.shortcutRebind"));
        dom::set_attr(&key_btn, "aria-label", &format!("{} — {}", t(d.name_key), t("settings.shortcutRebind")));
        let (id, kb) = (d.id, key_btn.clone());
        dom::on_el(&key_btn, "click", move |_| begin_rebind(id, kb.clone()));
        let reset = dom::create_with("button", "shortcut-reset", "");
        dom::set_attr(&reset, "type", "button");
        dom::set_text(&reset, "⟲");
        reset.set_title(&t("settings.shortcutReset"));
        dom::set_attr(&reset, "aria-label", &t("settings.shortcutReset"));
        dom::on_el(&reset, "click", move |_| reset_one(id));
        let _ = row.append_child(&info);
        let _ = row.append_child(&key_btn);
        let _ = row.append_child(&reset);
        if !d.toggleable {
            let note = dom::create_with("span", "shortcut-note", "");
            dom::set_text(&note, &t("settings.shortcutsPttNote"));
            let _ = row.append_child(&note);
        } else {
            let label = dom::create("label");
            label.set_class_name("switch");
            let cb: HtmlInputElement = dom::create("input").unchecked_into();
            cb.set_type("checkbox");
            cb.set_checked(b.enabled);
            let c2 = cb.clone();
            dom::on_el(&cb, "change", move |_| set_enabled(id, c2.checked()));
            let slider = dom::create_with("span", "slider round", "");
            let _ = label.append_child(&cb);
            let _ = label.append_child(&slider);
            let _ = row.append_child(&label);
            dom::toggle_class(&row, "shortcut-row-off", !b.enabled);
        }
        let _ = list.append_child(&row);
    }
}

fn update_paused_badge() {
    let Some(badge) = dom::by_id("shortcuts-paused-badge") else { return };
    let show = master_enabled() && remote_control_engaged();
    if BADGE.with(|b| b.replace(Some(show))) == Some(show) {
        return;
    }
    dom::toggle_class(&badge, "hidden", !show);
}

/// Registered at startup, before the room UI binds its own key listeners.
pub fn init() {
    dom::on_el(dom::document().as_ref(), "keydown", gate_keydown);
    if let Some(m) = dom::input("user-shortcuts-enabled") {
        let m2 = m.clone();
        dom::on_el(&m, "change", move |_| {
            storage::set(ENABLED_KEY, if m2.checked() { "1" } else { "0" });
            render_settings();
            update_paused_badge();
            toast::info(&t(if m2.checked() { "settings.shortcutsAllOn" } else { "settings.shortcutsAllOff" }));
        });
    }
    dom::on_click("user-shortcuts-reset-all", |_| reset_all());
    if let Some(p) = dom::qs("[data-settings-panel=\"shortcuts\"]") {
        dom::on_el(&p, "click", |_| render_settings());
    }
    dom::on_click("user-ptt-key", |_| {
        if let Some(b) = dom::by_id("user-ptt-key") {
            set_ptt_key_message("");
            begin_rebind("ptt", b);
        }
    });
    dom::on_click("user-ptt-key-reset", |_| reset_one("ptt"));
    dom::on_id("user-settings-ptt", "change", |_| {
        if dom::by_id("user-ptt-key").is_some_and(|b| is_rebinding(&b)) {
            cancel_rebind();
        }
        sync_ptt_key_ui();
    });
    if let Some(p) = dom::qs("[data-settings-panel=\"voice\"]") {
        dom::on_el(&p, "click", |_| sync_ptt_key_ui());
    }
    render_settings();
    sync_ptt_key_ui();
    update_paused_badge();
    dom::set_interval(700, update_paused_badge);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerators() {
        let b = |code: &str, ctrl, alt, shift| Binding { code: code.into(), ctrl, alt, shift, enabled: true };
        assert_eq!(accelerator(&b("Space", false, false, false)).as_deref(), Some("Space"));
        assert_eq!(accelerator(&b("KeyV", true, false, true)).as_deref(), Some("CommandOrControl+Shift+V"));
        assert_eq!(accelerator(&b("Numpad5", false, true, false)).as_deref(), Some("Alt+num5"));
        assert_eq!(accelerator(&b("F13", false, false, false)).as_deref(), Some("F13"));
        assert_eq!(accelerator(&b("IntlRo", false, false, false)), None);
        assert_eq!(key_label("ArrowUp"), "↑");
        assert_eq!(key_label("Digit7"), "7");
    }
}
