//! The Discord-style shell around the legacy start screen and call view
//! (port of js/shell-core.js): view routing, user panel, call side panel,
//! quick-call popover, Ctrl+K switcher, login/call state tracking.

use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::i18n::t;
use crate::{dom, state, storage, toast};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

const MIC_PREF: &str = "teamsync_prejoin_mute";
const DEAF_PREF: &str = "teamsync_prejoin_deaf";
const LAST_VIEW: &str = "teamsync_shell_last_view";
const LAST_CHAT: &str = "teamsync_shell_last_chat";
/// Kaldırılan görünümler (ör. eski "calendar") kayıttan gelse de Kişiler'e düşer.
const VIEWS: [&str; 5] = ["friends", "dm", "group", "server", "calls"];

#[derive(Clone, Default, PartialEq)]
struct ViewRef {
    view: String,
    param: Option<String>,
}

impl ViewRef {
    fn to_json(&self) -> Value {
        json!({ "view": self.view, "param": self.param })
    }
    fn from_json(v: &Value) -> Option<ViewRef> {
        Some(ViewRef { view: v["view"].as_str()?.to_string(), param: v["param"].as_str().map(str::to_string) })
    }
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static IN_CALL: Cell<bool> = const { Cell::new(false) };
    static VIEW: RefCell<ViewRef> = RefCell::new(ViewRef { view: "friends".into(), param: None });
    static LAST_HOME: RefCell<ViewRef> = RefCell::new(ViewRef { view: "friends".into(), param: None });
    static LAST_CHAT_REF: RefCell<Option<ViewRef>> = const { RefCell::new(None) };
    static CHAT_UNREAD: Cell<u32> = const { Cell::new(0) };
}

fn hidden(id: &str) -> bool {
    dom::by_id(id).is_none_or(|e| dom::has_class(&e, "hidden"))
}

pub fn is_active() -> bool {
    ACTIVE.with(|a| a.get())
}
pub fn in_call() -> bool {
    IN_CALL.with(|a| a.get())
}
pub fn current_view() -> String {
    if !is_active() {
        return "call".into();
    }
    VIEW.with(|v| v.borrow().view.clone())
}
pub fn view_param() -> Option<String> {
    VIEW.with(|v| v.borrow().param.clone())
}
pub fn is_call_visible() -> bool {
    !is_active() || current_view() == "call"
}

fn read_last_home() {
    if let Some(c) = ViewRef::from_json(&storage::get_value(LAST_CHAT)).filter(|c| c.view == "dm" || c.view == "group") {
        LAST_CHAT_REF.with(|l| *l.borrow_mut() = Some(c));
    }
    if let Some(v) = ViewRef::from_json(&storage::get_value(LAST_VIEW))
        .filter(|v| VIEWS.contains(&v.view.as_str()))
    {
        LAST_HOME.with(|l| *l.borrow_mut() = v);
    }
}

fn svg(s: &str) -> String {
    s.to_string()
}

/// Moves the legacy markup into the shell layout once.
fn relocate() {
    if let Some(app) = dom::by_id("app") {
        let kids = app.children();
        let list: Vec<web_sys::Element> = (0..kids.length()).filter_map(|i| kids.item(i)).collect();
        for c in list {
            if !c.matches("aside.sidebar, main.main").unwrap_or(false) {
                let _ = dom::body().append_child(&c);
            }
        }
    }
    let mv = |id: &str, host: Option<HtmlElement>| {
        if let (Some(el), Some(h)) = (dom::by_id(id), host) {
            let _ = h.append_child(&el);
        }
    };
    mv("friends-list", dom::qs("#view-friends .friends-list-host"));
    if let Some(host) = dom::by_id("dm-main-host") {
        if let Some(m) = dom::by_id("dm-messages") {
            let _ = host.append_child(&m);
        }
        if let Some(i) = dom::qs(".menu-right .dm-input-area") {
            let _ = host.append_child(&i);
        }
    }
    if dom::by_id("add-friend-host").is_some() {
        mv("friend-id-input", dom::by_id("add-friend-host"));
        mv("btn-add-friend", dom::by_id("add-friend-host"));
        if let Some(i) = dom::by_id("friend-id-input") {
            dom::set_attr(&i, "data-i18n-placeholder", "friends.addPlaceholder");
        }
    }
    if let Some(rb) = dom::by_id("rail-bottom") {
        if let Some(u) = dom::by_id("update-btn") {
            let _ = rb.prepend_with_node_1(&u);
        }
        if let Some(b) = dom::by_id("btn-show-updates") {
            dom::remove_attr(&b, "style");
            b.set_class_name("rail-btn rail-action rail-updates");
            b.set_inner_html(&format!(r#"<span class="rail-icon">{}</span>"#, b.inner_html()));
            let _ = rb.insert_before(&b, dom::by_id("rail-settings").as_ref().map(|e| e.as_ref()));
        }
    }
    if let Some(top) = dom::qs("#app .top-bar") {
        let lead = dom::create_with(
            "div",
            "call-topbar-lead",
            &svg(r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg>"#),
        );
        for id in ["room-title", "conn"] {
            if let Some(e) = dom::by_id(id) {
                let _ = lead.append_child(&e);
            }
        }
        let _ = top.prepend_with_node_1(&lead);
        let chat = dom::create_with(
            "button",
            "call-chat-btn",
            r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg><span id="call-chat-badge" class="ts-count-badge hidden">0</span>"#,
        );
        chat.set_id("btn-call-chat");
        dom::set_attr(&chat, "type", "button");
        dom::set_attr(&chat, "data-i18n-title", "call.toggleChat");
        chat.set_title(&t("call.toggleChat"));
        let _ = top.append_child(&chat);
    }
    if let (Some(leave), Some(bar)) = (dom::by_id("leave"), dom::qs("#app .bar")) {
        let group = dom::create_with("div", "bar-group call-leave-group", "");
        dom::add_class(&leave, "call-leave-btn");
        dom::set_attr(&leave, "data-i18n-title", "shell.disconnect");
        leave.set_title(&t("shell.disconnect"));
        leave.set_inner_html(r#"<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67m-2.67-3.34a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91"/><line x1="23" y1="1" x2="1" y2="23"/></svg>"#);
        let _ = group.append_child(&leave);
        let _ = bar.append_child(&group);
    }
    if let Some(side) = dom::qs("#app > aside.sidebar") {
        dom::add_class(&side, "call-side");
        let header = dom::qs_in(&side, ".sidebar-header");
        if let Some(h) = &header {
            dom::add_class(h, "call-side-tabs");
            h.set_inner_html(&format!(
                r#"
          <button type="button" class="call-side-tab active" data-call-tab="chat" data-i18n="call.chat">{}</button>
          <button type="button" class="call-side-tab" data-call-tab="people" data-i18n="call.people">{}</button>
          <button type="button" class="call-side-close" data-i18n-title="common.close" title="Kapat">×</button>"#,
                esc(&t("call.chat")),
                esc(&t("call.people"))
            ));
        }
        let kids = side.children();
        for i in 0..kids.length() {
            let Some(c) = kids.item(i) else { continue };
            if header.as_ref().is_some_and(|h| h.is_same_node(Some(&c))) {
                continue;
            }
            let is_chat = c.class_list().contains("chat") || (c.class_list().contains("lbl") && c.get_attribute("data-i18n").as_deref() == Some("room.chat"));
            let _ = c.class_list().add_1(if is_chat { "cp-chat" } else { "cp-people" });
        }
        dom::set_attr(&side, "data-tab", "chat");
    }
}

pub fn open_chat_home() {
    // Daraltılmış "Sohbetler" listeyi boş gösteriyordu.
    crate::shell::dm::expand_sections();
    let ok = |c: &ViewRef| match (c.view.as_str(), &c.param) {
        ("dm", Some(p)) => state::is_friend(p),
        ("group", Some(p)) => crate::space::groups::exists(p),
        _ => false,
    };
    if let Some(c) = LAST_CHAT_REF.with(|l| l.borrow().clone()).filter(ok) {
        set_view(&c.view, c.param.as_deref());
        return;
    }
    match dom::qs("#dm-list .dm-row[data-fid]:not(.is-other), #dm-list .dm-row[data-gid]") {
        Some(f) if dom::data(&f, "gid").is_some() => set_view("group", dom::data(&f, "gid").as_deref()),
        Some(f) if dom::data(&f, "fid").is_some() => set_view("dm", dom::data(&f, "fid").as_deref()),
        _ => set_view("friends", None),
    }
}

pub fn set_view(next: &str, param: Option<&str>) {
    let mut next = next.to_string();
    let mut param = param.map(str::to_string);
    if next == "call" && !in_call() {
        let h = LAST_HOME.with(|l| l.borrow().clone());
        next = h.view;
        param = h.param;
    }
    let valid = match next.as_str() {
        "dm" => param.as_deref().is_some_and(state::is_friend),
        "group" => param.as_deref().is_some_and(crate::space::groups::exists),
        "server" => param.as_deref().is_some_and(crate::space::servers::exists),
        "friends" | "calls" | "call" => true,
        _ => false,
    };
    if !valid {
        next = "friends".into();
        param = None;
    }
    VIEW.with(|v| *v.borrow_mut() = ViewRef { view: next.clone(), param: param.clone() });
    if next != "call" {
        let h = ViewRef { view: next.clone(), param: param.clone() };
        storage::set_json(LAST_VIEW, &h.to_json());
        LAST_HOME.with(|l| *l.borrow_mut() = h);
    }
    for v in VIEWS {
        dom::class_id(&format!("view-{v}"), "hidden", next != v);
    }
    dom::class_id("view-call", "is-bg", next != "call");
    dom::set_attr(&dom::body(), "data-view", &next);
    let voice_in = if next == "call" { crate::space::servers::my_voice_server() } else { None };
    let home_server = if next == "server" { param.clone() } else { voice_in };
    dom::set_attr(&dom::body(), "data-home", if home_server.is_some() { "server" } else { "dm" });
    crate::space::server_view::set_active_server(home_server.as_deref());
    dom::class_id("rail-home", "active", next == "dm" || next == "group");
    dom::class_id("rail-call", "active", next == "call");
    dom::class_id("side-friends", "active", next == "friends");

    dom::class_id("rail-calls", "active", next == "calls");
    if next == "dm" || next == "group" {
        let c = ViewRef { view: next.clone(), param: param.clone() };
        storage::set_json(LAST_CHAT, &c.to_json());
        LAST_CHAT_REF.with(|l| *l.borrow_mut() = Some(c));
    }
    dom::remove_class(&dom::body(), "shell-drawer-open");
    match next.as_str() {
        "dm" => crate::shell::dm::show(param.as_deref().unwrap_or("")),
        "group" => crate::space::group_view::show(param.as_deref().unwrap_or("")),
        "server" => crate::space::server_view::show(param.as_deref().unwrap_or("")),
        _ => {}
    }
    crate::shell::dm::mark_active(
        if next == "dm" { param.as_deref() } else { None },
        if next == "group" { param.as_deref() } else { None },
    );
    if next == "call" {
        dom::raf(crate::focus::sync_focus_layout);
    }
    dom::dispatch_custom(dom::document().as_ref(), "ts:view", &crate::jsobj! { "view" => next.as_str(), "param" => param.clone() });
}

fn enter() {
    if ACTIVE.with(|a| a.replace(true)) {
        return;
    }
    read_last_home();
    dom::add_class(&dom::body(), "shell-active");
    dom::class_id("shell", "hidden", false);
    render_user_panel();
    crate::shell::friends::render();
    crate::shell::dm::render_list();
    let h = LAST_HOME.with(|l| l.borrow().clone());
    set_view(&h.view, h.param.as_deref());
    let h2 = h.clone();
    dom::spawn(async move {
        crate::space::groups::start().await;
        if h2.view == "group" && current_view() == "friends" {
            set_view("group", h2.param.as_deref());
        }
    });
    let want_server = (h.view == "server").then(|| h.param.clone()).flatten();
    dom::spawn(async move {
        crate::space::servers::start().await;
        if let Some(s) = want_server.filter(|_| current_view() == "friends") {
            set_view("server", Some(&s));
        }
        crate::space::server_dialogs::flush_pending_link();
    });
    crate::msg_backup::start();
}

fn exit() {
    if !ACTIVE.with(|a| a.replace(false)) {
        return;
    }
    ui::close_popover();
    crate::space::groups::stop();
    crate::space::servers::stop();
    crate::msg_backup::stop();
    for c in ["shell-active", "qc-open", "shell-drawer-open"] {
        dom::remove_class(&dom::body(), c);
    }
    dom::class_id("shell", "hidden", true);
}

fn on_call_start() {
    IN_CALL.with(|c| c.set(true));
    CHAT_UNREAD.with(|c| c.set(0));
    update_chat_badge();
    dom::class_id("rail-call", "hidden", false);
    dom::class_id("voice-mini", "hidden", false);
    update_voice_mini();
    set_view("call", None);
    render_user_panel();
    dom::dispatch_custom(dom::document().as_ref(), "ts:call", &crate::jsobj! { "active" => true });
}

fn on_call_end() {
    // Discord gibi: kullanıcının KENDİ tercihi korunur; kurucu susturması ve
    // Bas-Konuş `self_mic_on`u değiştirmez.
    let (muted, deaf) = state::with(|s| (!s.self_mic_on, s.deafened));
    save_prejoin(muted, deaf);
    IN_CALL.with(|c| c.set(false));
    dom::class_id("rail-call", "hidden", true);
    dom::class_id("voice-mini", "hidden", true);
    dom::class_id("app", "side-open", false);
    crate::shell::tiles::clear();
    let h = LAST_HOME.with(|l| l.borrow().clone());
    set_view(&h.view, h.param.as_deref());
    render_user_panel();
    dom::dispatch_custom(dom::document().as_ref(), "ts:call", &crate::jsobj! { "active" => false });
}

/// Arama dışındaki (sustur, sağır) tercihi.
fn prejoin() -> (bool, bool) {
    let on = |k| storage::get(k).as_deref() == Some("1");
    (on(MIC_PREF), on(DEAF_PREF))
}

fn save_prejoin(muted: bool, deaf: bool) {
    storage::set(MIC_PREF, if muted { "1" } else { "0" });
    storage::set(DEAF_PREF, if deaf { "1" } else { "0" });
}

fn update_voice_mini() {
    let name = state::with(|s| s.room_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| s.room.clone()));
    dom::set_text_id("vm-room", &name);
}

pub fn render_user_panel() {
    let Some(host) = dom::by_id("up-avatar") else { return };
    let st = crate::shell::status::effective();
    let prof = crate::shell::profile::mine();
    let (name, avatar, fid) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone(), s.friend_id.clone()));
    let av = |size| {
        ui::avatar_html(&Avatar {
            src: avatar.as_deref(),
            name: &name,
            seed: Some(&fid),
            size,
            status: Some(&st),
            frame: &prof.frame,
            color: Some(&prof.avatar_color),
            ..Default::default()
        })
    };
    host.set_inner_html(&av(32));
    if let Some(r) = dom::by_id("rail-account") {
        r.set_inner_html(&av(34));
        r.set_title(&if name.is_empty() { t("acc.title") } else { name.clone() });
    }
    if let Some(n) = dom::by_id("up-name") {
        dom::set_text(&n, &name);
        let user = state::with(|s| s.my_username.clone());
        n.set_title(&if user.is_empty() { user } else { format!("@{user}") });
    }
    if let Some(sub) = dom::by_id("up-sub") {
        dom::remove_class(&sub, "is-activity");
        if let Some(a) = crate::shell::activity::mine() {
            dom::add_class(&sub, "is-activity");
            sub.set_inner_html(&format!(r#"{}<span class="up-sub-text">{}</span>"#, ui::GAMEPAD_SVG, esc(&a.name)));
        } else if let Some(c) = crate::shell::status::custom_active() {
            dom::set_text(&sub, &format!("{}{}", if c.e.is_empty() { String::new() } else { format!("{} ", c.e) }, c.t));
        } else {
            dom::set_text(&sub, &ui::status_label(&st));
        }
    }
    let (mic_off, deaf_off) = if in_call() {
        state::with(|s| (!s.mic_enabled, s.deafened))
    } else {
        prejoin()
    };
    if let Some(m) = dom::by_id("up-mic") {
        dom::toggle_class(&m, "is-off", mic_off || deaf_off);
        m.set_title(&t(if mic_off { "shell.unmute" } else { "shell.mute" }));
    }
    if let Some(d) = dom::by_id("up-deaf") {
        dom::toggle_class(&d, "is-off", deaf_off);
        d.set_title(&t(if deaf_off { "shell.undeafen" } else { "shell.deafen" }));
    }
    dom::set_text_id("friends-my-id", &fid);
}

pub fn on_self_voice_state() {
    render_user_panel();
}

fn toggle_mic() {
    if in_call() {
        dom::click_id("mic");
        dom::set_timeout(0, render_user_panel);
        return;
    }
    let (muted, deaf) = prejoin();
    let muted = !deaf && !muted;
    save_prejoin(muted, false);
    crate::mic::set_preferences(muted, false);
    crate::sounds::play(if muted { "off" } else { "on" });
    render_user_panel();
}

fn toggle_deaf() {
    if in_call() {
        dom::click_id("deaf");
        dom::set_timeout(0, render_user_panel);
        return;
    }
    let (muted, deaf) = prejoin();
    save_prejoin(muted, !deaf);
    crate::mic::set_preferences(muted, !deaf);
    crate::sounds::play(if deaf { "on" } else { "off" });
    render_user_panel();
}

fn update_chat_badge() {
    let Some(b) = dom::by_id("call-chat-badge") else { return };
    let n = CHAT_UNREAD.with(|c| c.get());
    dom::set_text(&b, &if n > 99 { "99+".into() } else { n.to_string() });
    dom::toggle_class(&b, "hidden", n == 0);
}

pub fn set_call_side(open: bool, tab: Option<&str>) {
    let (Some(app), Some(side)) = (dom::by_id("app"), dom::qs("#app > aside.sidebar")) else { return };
    if let Some(tab) = tab {
        dom::set_attr(&side, "data-tab", tab);
        for b in dom::qsa_in(&side, ".call-side-tab") {
            dom::toggle_class(&b, "active", dom::data(&b, "callTab").as_deref() == Some(tab));
        }
    }
    dom::toggle_class(&app, "side-open", open);
    dom::class_id("btn-call-chat", "active", open);
    if open && dom::data(&side, "tab").as_deref() == Some("chat") {
        CHAT_UNREAD.with(|c| c.set(0));
        update_chat_badge();
        if let Some(m) = dom::by_id("msgs") {
            dom::scroll_to_bottom(&m);
        }
    }
    dom::raf(crate::focus::sync_focus_layout);
}

pub fn on_room_chat() {
    let open = dom::by_id("app").is_some_and(|a| dom::has_class(&a, "side-open"))
        && dom::qs("#app > aside.sidebar").is_some_and(|s| dom::data(&s, "tab").as_deref() == Some("chat"))
        && current_view() == "call";
    if open {
        return;
    }
    CHAT_UNREAD.with(|c| c.set(c.get() + 1));
    update_chat_badge();
}

pub fn open_quick_call(kind: &str) {
    ui::close_popover();
    dom::class_id("login", "hidden", false);
    dom::click_id(if kind == "join" { "btn-show-join" } else { "btn-show-create" });
    sync_state();
    let input = if kind == "join" { "join-id" } else { "create-name" };
    dom::set_timeout(50, move || dom::focus_id(input));
}

pub fn close_quick_call() {
    let visible = ["step-join", "step-create", "step-add-friend"].iter().find_map(|id| dom::by_id(id).filter(|e| !dom::has_class(e, "hidden")));
    match visible.and_then(|s| dom::qs_in(&s, ".btn-back")) {
        Some(b) => b.click(),
        None => dom::class_id("login", "hidden", true),
    }
    sync_state();
}

const ICON_CREATE: &str = r#"<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>"#;
const ICON_JOIN: &str = r#"<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>"#;
const ICON_SRV_CREATE: &str = r#"<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="5"/><line x1="12" y1="8" x2="12" y2="16"/><line x1="8" y1="12" x2="16" y2="12"/></svg>"#;
const ICON_SRV_JOIN: &str = r#"<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4"/><polyline points="10 17 15 12 10 7"/><line x1="15" y1="12" x2="3" y2="12"/></svg>"#;

fn menu_card(attr: &str, icon: &str, title: &str, desc: &str) -> String {
    format!(
        r#"<button type="button" class="ts-menu-card" {attr}><span class="ts-menu-card-icon">{icon}</span><span><strong>{}</strong><small>{}</small></span></button>"#,
        esc(&t(title)),
        esc(&t(desc))
    )
}

pub fn show_add_menu(anchor: web_sys::Element) {
    let html = format!(
        r#"<div class="ts-menu ts-add-menu"><div class="ts-menu-title">{}</div>{}{}<div class="ts-menu-title ts-menu-title-2">{}</div>{}{}</div>"#,
        esc(&t("shell.quickCall")),
        menu_card(r#"data-qc="create""#, ICON_CREATE, "shell.quickCallCreate", "shell.quickCallCreateDesc"),
        menu_card(r#"data-qc="join""#, ICON_JOIN, "shell.quickCallJoin", "shell.quickCallJoinDesc"),
        esc(&t("servers.servers")),
        menu_card(r#"data-srv="create""#, ICON_SRV_CREATE, "servers.create", "servers.createDesc"),
        menu_card(r#"data-srv="join""#, ICON_SRV_JOIN, "servers.join", "servers.joinDesc"),
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "ts-menu-pop", "right", None);
    dom::on_el(&pop, "click", |e| {
        if let Some(s) = dom::closest(&e, "[data-srv]") {
            ui::close_popover();
            if dom::data(&s, "srv").as_deref() == Some("create") {
                crate::space::server_dialogs::open_create();
            } else {
                crate::space::server_dialogs::open_join(None);
            }
            return;
        }
        let Some(b) = dom::closest(&e, "[data-qc]") else { return };
        if in_call() {
            toast::warn(&t("shell.youInCall"));
            ui::close_popover();
            set_view("call", None);
            return;
        }
        open_quick_call(&dom::data(&b, "qc").unwrap_or_default());
    });
}

/// Hızlı geçiş satırı: tür ("dm" | "group" | "server"), kimlik, avatar, ad, alt metin.
struct Hit {
    kind: &'static str,
    id: String,
    av: String,
    name: String,
    sub: String,
}

fn switcher_hits(q: &str) -> Vec<Hit> {
    let hit = |v: &str| q.is_empty() || v.to_lowercase().contains(q);
    let mut friends: Vec<(String, crate::state::Friend)> = state::with(|s| s.friends.iter().map(|(k, f)| (k.clone(), f.clone())).collect());
    friends.retain(|(fid, f)| hit(&f.name) || hit(fid));
    friends.sort_by_key(|(_, f)| !f.online);
    let mut out: Vec<Hit> = friends
        .into_iter()
        .take(8)
        .map(|(fid, f)| {
            let st = crate::shell::status::status_of(&fid);
            Hit {
                kind: "dm",
                av: ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(&fid), size: 24, status: Some(&st), ..Default::default() }),
                name: if f.name.is_empty() { fid.clone() } else { f.name },
                sub: fid.clone(),
                id: fid,
            }
        })
        .collect();
    out.extend(crate::space::groups::list().into_iter().filter(|g| hit(&g.title)).take(5).map(|g| Hit {
        kind: "group",
        av: crate::space::group_view::stack_html(&g.gid, &g.members, 24),
        sub: crate::i18n::tv("groups.memberCount", &[("n", &g.members.len())]),
        name: g.title,
        id: g.gid,
    }));
    out.extend(crate::space::servers::list().into_iter().filter(|s| hit(&s.name)).take(5).map(|s| Hit {
        kind: "server",
        av: format!(r#"<span class="ts-switcher-ico">{}</span>"#, ui::icon("server", 16)),
        sub: String::new(),
        name: s.name,
        id: s.sid,
    }));
    out.truncate(14);
    out
}

/// Ctrl+K: arkadaşlar, gruplar ve sunucular arasında hızlı geçiş.
pub fn open_switcher() {
    let overlay = dom::create("div");
    overlay.set_class_name("modal ts-switcher");
    dom::set_attr(&overlay, "data-i18n-ignore", "");
    overlay.set_inner_html(&format!(
        r#"
      <div class="ts-switcher-card" role="dialog" aria-modal="true">
        <input type="text" class="ts-switcher-input" autocomplete="off" placeholder="{}" />
        <div class="ts-switcher-list"></div>
      </div>"#,
        esc(&t("shell.switcherPlaceholder"))
    ));
    let _ = dom::body().append_child(&overlay);
    let (Some(input), Some(list)) = (dom::qs_in(&overlay, "input"), dom::qs_in(&overlay, ".ts-switcher-list")) else { return };
    let input: web_sys::HtmlInputElement = input.unchecked_into();
    let items: std::rc::Rc<RefCell<(Vec<(&'static str, String)>, usize)>> = Default::default();
    let render = {
        let (input, list, items) = (input.clone(), list.clone(), items.clone());
        std::rc::Rc::new(move || {
            let q = input.value().trim().to_lowercase();
            let v = switcher_hits(&q);
            let mut it = items.borrow_mut();
            it.1 = it.1.min(v.len().saturating_sub(1));
            let sel = it.1;
            it.0 = v.iter().map(|h| (h.kind, h.id.clone())).collect();
            if v.is_empty() {
                list.set_inner_html(&format!(r#"<div class="ts-switcher-empty">{}</div>"#, esc(&t("shell.switcherEmpty"))));
                return;
            }
            let html: String = v
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    format!(
                        r#"<button type="button" class="ts-switcher-item {}" data-index="{i}">{}<span>{}</span><small>{}</small><em class="ts-switcher-kind">{}</em></button>"#,
                        if i == sel { "sel" } else { "" },
                        h.av,
                        esc(&h.name),
                        esc(&h.sub),
                        esc(&t(match h.kind {
                            "group" => "switcher.group",
                            "server" => "switcher.server",
                            _ => "switcher.friend",
                        }))
                    )
                })
                .collect();
            list.set_inner_html(&html);
        })
    };
    let go = {
        let (o, items) = (overlay.clone(), items.clone());
        move |index: usize| {
            let Some((kind, id)) = items.borrow().0.get(index).cloned() else { return };
            o.remove();
            if kind == "dm" {
                crate::dm::open_dm(&id);
            } else {
                set_view(kind, Some(&id));
            }
        }
    };
    {
        let (r, items) = (render.clone(), items.clone());
        dom::on_el(&input, "input", move |_| {
            items.borrow_mut().1 = 0;
            r();
        });
    }
    {
        let (r, items, o, go) = (render.clone(), items.clone(), overlay.clone(), go.clone());
        dom::on_el(&input, "keydown", move |e| match dom::key_of(&e).as_str() {
            "Escape" => {
                e.stop_propagation();
                o.remove();
            }
            "ArrowDown" => {
                {
                    let mut it = items.borrow_mut();
                    it.1 = (it.1 + 1).min(it.0.len().saturating_sub(1));
                }
                r();
                e.prevent_default();
            }
            "ArrowUp" => {
                {
                    let mut it = items.borrow_mut();
                    it.1 = it.1.saturating_sub(1);
                }
                r();
                e.prevent_default();
            }
            "Enter" => {
                let sel = items.borrow().1;
                go(sel);
            }
            _ => {}
        });
    }
    {
        let go = go.clone();
        dom::on_el(&list, "click", move |e| {
            if let Some(i) = dom::closest(&e, "[data-index]").and_then(|b| dom::data(&b, "index")).and_then(|i| i.parse().ok()) {
                go(i);
            }
        });
    }
    let o2 = overlay.clone();
    dom::on_el(&overlay, "mousedown", move |e| {
        if dom::event_target_el(&e).is_some_and(|t| o2.is_same_node(Some(&t))) {
            o2.remove();
        }
    });
    render();
    dom::set_timeout(20, move || {
        let _ = input.focus();
    });
}

pub fn sync_state() {
    let logged_in = !state::friend_id().is_empty() && hidden("step-auth") && hidden("step-accounts") && hidden("step-name") && hidden("step-username");
    if logged_in && !is_active() {
        enter();
    } else if !logged_in && is_active() {
        exit();
    }
    let form_open = ["step-join", "step-create", "step-add-friend"].iter().any(|id| !hidden(id));
    dom::toggle_class(&dom::body(), "qc-open", is_active() && !hidden("login") && form_open);
    let call_visible = !hidden("app");
    if call_visible != in_call() {
        if call_visible {
            on_call_start();
        } else {
            on_call_end();
        }
    }
}

fn observe() {
    let cb = Closure::<dyn FnMut()>::new(sync_state);
    let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) else { return };
    cb.forget();
    let init = web_sys::MutationObserverInit::new();
    init.set_attributes(true);
    init.set_attribute_filter(&crate::js::arr([JsValue::from_str("class")]));
    for id in ["step-auth", "step-accounts", "step-name", "step-username", "step-action", "step-join", "step-create", "step-add-friend", "login", "app"] {
        if let Some(el) = dom::by_id(id) {
            let _ = mo.observe_with_options(&el, &init);
        }
    }
}

fn bind() {
    dom::on_click("rail-home", |_| open_chat_home());
    dom::on_click("rail-call", |_| set_view("call", None));
    dom::on_click("rail-add", |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
            show_add_menu(a);
        }
    });
    dom::on_click("rail-search", |_| crate::space::server_dialogs::open_discover());
    dom::on_click("side-friends", |_| set_view("friends", None));
    dom::on_click("side-search-btn", |_| open_switcher());
    dom::on_click("side-new-dm", |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
            crate::space::group_view::open_create(a);
        }
    });
    dom::on_click("vm-open", |_| set_view("call", None));
    dom::on_click("vm-leave", |_| crate::room::disconnect_app());
    dom::on_click("up-profile", |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
            crate::shell::profile::show_self_panel(a);
        }
    });
    dom::on_click("up-mic", |_| toggle_mic());
    dom::on_click("up-deaf", |_| toggle_deaf());
    dom::on_click("up-settings", |_| crate::settings::open_user_settings("general"));
    dom::on_click("friends-copy-id", |_| ui::copy_text(&state::friend_id()));
    dom::on_click("btn-call-chat", |_| {
        let open = dom::by_id("app").is_some_and(|a| dom::has_class(&a, "side-open"));
        let tab_chat = dom::qs("#app > aside.sidebar").is_some_and(|s| dom::data(&s, "tab").as_deref() == Some("chat"));
        if open && !tab_chat {
            set_call_side(true, Some("chat"));
        } else {
            set_call_side(!open, Some("chat"));
        }
    });
    if let Some(side) = dom::qs("#app > aside.sidebar") {
        dom::on_el(&side, "click", |e| {
            if let Some(tab) = dom::closest(&e, "[data-call-tab]") {
                set_call_side(true, dom::data(&tab, "callTab").as_deref());
            }
            if dom::closest(&e, ".call-side-close").is_some() {
                set_call_side(false, None);
            }
        });
    }
    dom::on_el(dom::document().as_ref(), "click", |e| {
        if dom::closest(&e, "[data-shell-drawer]").is_some() {
            let b = dom::body();
            dom::toggle_class(&b, "shell-drawer-open", !dom::has_class(&b, "shell-drawer-open"));
        }
    });
    if let Some(login) = dom::by_id("login") {
        let l2 = login.clone();
        dom::on_el(&login, "mousedown", move |e| {
            if dom::has_class(&dom::body(), "qc-open") && dom::event_target_el(&e).is_some_and(|t| l2.is_same_node(Some(&t))) {
                close_quick_call();
            }
        });
    }
    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        let Some(k) = dom::as_kb(&e) else { return };
        if k.key() == "Escape" && dom::has_class(&dom::body(), "qc-open") {
            close_quick_call();
        }
        if (k.ctrl_key() || k.meta_key()) && k.code() == "KeyK" && is_active() {
            e.prevent_default();
            open_switcher();
        }
    });
    for id in ["mic", "deaf"] {
        dom::on_click(id, |_| {
            dom::set_timeout(0, render_user_panel);
        });
    }
    let doc = dom::document();
    for ev in ["ts:status", "ts:activity"] {
        dom::on_el(doc.as_ref(), ev, |_| render_user_panel());
    }
    dom::on_el(doc.as_ref(), "ts:profile", |e| {
        let fid = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "fid"));
        if fid.is_none_or(|f| f == state::friend_id()) {
            render_user_panel();
        }
    });
    if let Some(title) = dom::by_id("room-title") {
        let cb = Closure::<dyn FnMut()>::new(update_voice_mini);
        if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
            let init = web_sys::MutationObserverInit::new();
            init.set_child_list(true);
            init.set_character_data(true);
            init.set_subtree(true);
            let _ = mo.observe_with_options(&title, &init);
        }
        cb.forget();
    }
}

pub fn on_friends_rendered() {
    crate::shell::friends::after_render();
    crate::shell::dm::render_list();
    render_user_panel();
}

pub fn init() {
    let (muted, deaf) = prejoin();
    crate::mic::set_preferences(muted, deaf);
    relocate();
    bind();
    observe();
    sync_state();
}
