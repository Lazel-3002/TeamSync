//! Teams-inspired shell pieces on top of shell::core: rail (calls,
//! meeting menu, settings, account menu), DM header (call, add people, find
//! in chat, more menu, Chat / Files / Photos tabs) and the call screen
//! (labelled toolbar in the top bar, timer, "Calling…" stage when alone).

use super::svg;
use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::{dom, state, toast};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

mod icon {
    pub const VIDEO: &str = r#"<rect x="2" y="6" width="14" height="12" rx="3"/><path d="M16 10.5 22 7v10l-6-3.5"/>"#;
    pub const PHONE: &str = r#"<rect x="6" y="2" width="12" height="20" rx="2"/><path d="M11 18h2"/>"#;
    pub const USER: &str = r#"<circle cx="12" cy="8" r="4"/><path d="M4 21v-1a6 6 0 0 1 6-6h4a6 6 0 0 1 6 6v1"/>"#;
    pub const COPY: &str = r#"<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#;
    pub const GEAR: &str = r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#;
    pub const SWAP: &str = r#"<polyline points="17 1 21 5 17 9"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><polyline points="7 23 3 19 7 15"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/>"#;
    pub const PIN: &str = r#"<line x1="12" y1="17" x2="12" y2="22"/><path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z"/>"#;
    pub const BELL: &str = r#"<path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/>"#;
    pub const BELL_OFF: &str = r#"<path d="M13.73 21a2 2 0 0 1-3.46 0"/><path d="M18.63 13A17.89 17.89 0 0 1 18 8"/><path d="M6.26 6.26A5.86 5.86 0 0 0 6 8c0 7-3 9-3 9h14"/><path d="M18 8a6 6 0 0 0-9.33-5"/><line x1="1" y1="1" x2="23" y2="23"/>"#;
    pub const X: &str = r#"<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>"#;
    pub const PEOPLE: &str = r#"<path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M23 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>"#;
    pub const ADD_USER: &str = r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><line x1="19" y1="8" x2="19" y2="14"/><line x1="22" y1="11" x2="16" y2="11"/>"#;
    pub const FILE: &str = r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>"#;
    pub const DOWNLOAD: &str = r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>"#;
    pub const SEARCH: &str = r#"<circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>"#;
    pub const UP: &str = r#"<polyline points="18 15 12 9 6 15"/>"#;
    pub const DOWN: &str = r#"<polyline points="6 9 12 15 18 9"/>"#;
    pub const MORE: &str = r#"<circle cx="5" cy="12" r="1.4"/><circle cx="12" cy="12" r="1.4"/><circle cx="19" cy="12" r="1.4"/>"#;
}

thread_local! {
    static DM_TAB: RefCell<String> = RefCell::new("chat".into());
    static DM_TAB_FID: RefCell<Option<String>> = const { RefCell::new(None) };
    static FIND: RefCell<(Vec<HtmlElement>, i32)> = const { RefCell::new((Vec::new(), -1)) };
    static CONNECTED_AT: Cell<f64> = const { Cell::new(0.0) };
    static TIMER_ROOM: RefCell<String> = const { RefCell::new(String::new()) };
    static STAGE_KEY: RefCell<String> = const { RefCell::new(String::new()) };
}

fn in_call() -> bool {
    crate::shell::core::in_call()
}

fn el_of(e: &web_sys::Event) -> Option<Element> {
    e.current_target().and_then(|t| t.dyn_into::<Element>().ok())
}

// ---------- rail: meetings / account ----------

pub fn meet_now(title: &str) {
    if in_call() {
        toast::warn(&t("shell.youInCall"));
        crate::shell::core::set_view("call", None);
        return;
    }
    let title = title.to_string();
    dom::spawn(async move {
        super::direct_call::meet(&title, Vec::new()).await;
    });
}

/// Fills and submits the old "join by ID" form invisibly (same validation).
pub fn join_by_id(id: &str) -> bool {
    let id = id.trim();
    if id.is_empty() {
        toast::warn(&t("meet.needId"));
        return false;
    }
    if in_call() {
        toast::warn(&t("shell.youInCall"));
        crate::shell::core::set_view("call", None);
        return false;
    }
    dom::click_id("btn-show-join");
    if dom::input("join-id").is_none() {
        return false;
    }
    dom::set_value("join-id", id);
    dom::set_value("join-password", "");
    dom::click_id("btn-join");
    true
}

pub fn open_meet_menu(anchor: Element) {
    let html = format!(
        r#"
      <div class="ts-menu meet-menu" data-i18n-ignore>
        <div class="meet-head"><strong>{}</strong><small>{}</small></div>
        <button type="button" class="ts-menu-card meet-create" data-meet="create">
          <span class="ts-menu-card-icon">{}</span>
          <span><strong>{}</strong><small>{}</small></span>
        </button>
        <form class="meet-join" data-meet-form>
          <label for="meet-join-id">{}</label>
          <div class="meet-join-row">
            <input id="meet-join-id" type="text" autocomplete="off" spellcheck="false" placeholder="{}" />
            <button type="submit" class="ts-pill-btn is-primary">{}</button>
          </div>
        </form>
        <button type="button" class="ts-menu-row" data-meet="advanced">{}<span class="ts-menu-text"><span>{}</span><small>{}</small></span></button>
      </div>"#,
        esc(&t("meet.title")),
        esc(&t("meet.lead")),
        svg(icon::VIDEO, 22, 2.0),
        esc(&t("meet.create")),
        esc(&t("meet.createDesc")),
        esc(&t("meet.joinLabel")),
        esc(&t("meet.joinPlaceholder")),
        esc(&t("meet.joinBtn")),
        ui::icon("lock", 18),
        esc(&t("meet.advanced")),
        esc(&t("meet.advancedDesc"))
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "ts-menu-pop", "right", None);
    dom::on_el(&pop, "click", |e| {
        let Some(b) = dom::closest(&e, "[data-meet]") else { return };
        ui::close_popover();
        match dom::data(&b, "meet").as_deref() {
            Some("create") => meet_now(""),

            Some("advanced") => {
                if in_call() {
                    toast::warn(&t("shell.youInCall"));
                    return;
                }
                crate::shell::core::open_quick_call("join");
            }
            _ => {}
        }
    });
    if let Some(form) = dom::qs_in(&pop, "[data-meet-form]") {
        let p2 = pop.clone();
        dom::on_el(&form, "submit", move |e| {
            e.prevent_default();
            let v = dom::qs_in(&p2, "#meet-join-id").map(|i| dom::el_value(&i)).unwrap_or_default();
            if join_by_id(&v) {
                ui::close_popover();
            }
        });
    }
    dom::set_timeout(30, move || {
        if let Some(i) = dom::qs_in(&pop, "#meet-join-id") {
            let _ = i.focus();
        }
    });
}

pub fn open_account_menu(anchor: Element) {
    let st = crate::shell::status::effective();
    let prof = crate::shell::profile::mine();
    let custom = crate::shell::status::custom_active();
    let (name, fid, av) = state::with(|s| (s.my_name.clone(), s.friend_id.clone(), s.my_avatar.clone()));
    let row = |ic: &str, k: &str, label: &str, sub: Option<String>| {
        format!(
            r#"<button type="button" class="ts-menu-row" data-acc="{k}">{}<span class="ts-menu-text"><span>{}</span>{}</span></button>"#,
            svg(ic, 18, 2.0),
            esc(label),
            sub.map(|s| format!("<small>{}</small>", esc(&s))).unwrap_or_default()
        )
    };
    let html = format!(
        r#"
      <div class="ts-menu acc-menu" data-i18n-ignore>
        <div class="acc-head">
          {}
          <span class="acc-copy">
            <strong>{}</strong>
            <small class="acc-status s-{}">{}{}</small>
            <code>{}</code>
          </span>
        </div>
        {}{}{}
        <div class="ts-menu-sep"></div>
        {}
      </div>"#,
        ui::avatar_html(&Avatar { src: av.as_deref(), name: &name, seed: Some(&fid), size: 48, status: Some(&st), frame: &prof.frame, color: Some(&prof.avatar_color), ..Default::default() }),
        esc(&name),
        esc(&st),
        esc(&ui::status_label(&st)),
        custom.map(|c| format!(" · {}", esc(&format!("{}{}", if c.e.is_empty() { String::new() } else { format!("{} ", c.e) }, c.t)))).unwrap_or_default(),
        esc(&fid),
        row(icon::USER, "profile", &t("acc.editProfile"), Some(t("acc.status"))),
        row(icon::COPY, "copy", &t("acc.copyId"), None),
        row(icon::GEAR, "settings", &t("acc.settings"), None),
        row(icon::SWAP, "switch", &t("acc.switch"), Some(t("acc.switchDesc")))
    );
    let pop = ui::popover(&html, Anchor::El(anchor.clone()), "ts-menu-pop", "right", None);
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-acc]") else { return };
        ui::close_popover();
        match dom::data(&b, "acc").as_deref() {
            Some("profile") => crate::shell::profile::show_self_panel(anchor.clone()),
            Some("copy") => ui::copy_text(&state::friend_id()),
            Some("settings") => crate::settings::open_user_settings("general"),
            Some("switch") => dom::spawn(async {
                if !state::with(|s| s.room.is_empty()) {
                    if !crate::modals::confirm(&t("acc.switch"), &t("groups.leaveCurrentBody")).await {
                        return;
                    }
                    crate::room::disconnect_app();
                }
                dom::click_id("btn-logout");
            }),
            _ => {}
        }
    });
}

// ---------- DM header ----------

fn active_fid() -> Option<String> {
    state::with(|s| s.active_dm.clone())
}

pub fn set_dm_tab(tab: &str) {
    DM_TAB.with(|d| *d.borrow_mut() = tab.to_string());
    if let Some(v) = dom::by_id("view-dm") {
        dom::set_attr(&v, "data-dmtab", tab);
    }
    for b in dom::qsa("#dmh-tabs [data-dmtab]") {
        let on = dom::data(&b, "dmtab").as_deref() == Some(tab);
        dom::toggle_class(&b, "active", on);
        dom::set_attr(&b, "aria-selected", if on { "true" } else { "false" });
    }
    dom::class_id("dm-media-pane", "hidden", tab == "chat");
    if tab != "chat" {
        render_media_pane();
    } else {
        dom::set_timeout(20, || dom::focus_id("dm-input"));
    }
}

fn render_media_pane() {
    let (Some(host), Some(fid)) = (dom::by_id("dm-media-pane"), active_fid()) else { return };
    let f = super::friend(&fid).unwrap_or_default();
    let msgs: Vec<Value> = state::with(|s| s.dms.get(&fid).and_then(|v| v.as_array().cloned()).unwrap_or_default())
        .into_iter()
        .filter(|m| !m["expired"].as_bool().unwrap_or(false) && !m["isCensored"].as_bool().unwrap_or(false) && m["content"].as_str().is_some_and(|c| !c.is_empty()))
        .collect();
    let my = state::my_name();
    let who = |m: &Value| if m["sender"] == "me" { if my.is_empty() { t("dm.me") } else { my.clone() } } else if f.name.is_empty() { fid.clone() } else { f.name.clone() };
    let when = |m: &Value| m["timestamp"].as_f64().map(crate::shell::dm::day_label).unwrap_or_default();
    let shared = |m: &Value| esc(&tv("dmh.sharedBy", &[("name", &who(m)), ("when", &when(m))]));
    let tab = DM_TAB.with(|d| d.borrow().clone());
    let empty = |k: &str| format!(r#"<div class="dm-media-empty">{}<p>{}</p></div>"#, svg(icon::FILE, 40, 1.5), esc(&t(k)));
    // Karşı taraftan gelen içerik: yalnızca data:/blob: adresleri gösterilir.
    let safe = |m: &Value| crate::util::safe_media_url(m["content"].as_str().unwrap_or(""), m["type"].as_str().unwrap_or(""));
    if tab == "photos" {
        let media: Vec<&Value> = msgs.iter().filter(|m| (m["type"] == "image" || m["type"] == "video") && !safe(m).is_empty()).rev().collect();
        host.set_inner_html(&if media.is_empty() {
            empty("dmh.noPhotos")
        } else {
            format!(
                r#"<div class="dm-photos">{}</div>"#,
                media
                    .iter()
                    .map(|m| {
                        let src = esc(&safe(m));
                        let name = esc(m["fileName"].as_str().unwrap_or(""));
                        if m["type"] == "image" {
                            format!(r#"<figure class="dm-photo"><img src="{src}" class="chat-img" alt="{name}" data-media-name="{name}" loading="lazy" /><figcaption>{}</figcaption></figure>"#, shared(m))
                        } else {
                            format!(r#"<figure class="dm-photo is-video"><video src="{src}" controls preload="metadata" playsinline></video><figcaption>{}</figcaption></figure>"#, shared(m))
                        }
                    })
                    .collect::<String>()
            )
        });
        return;
    }
    let files: Vec<&Value> = msgs.iter().filter(|m| m["type"] == "file" && !safe(m).is_empty()).rev().collect();
    host.set_inner_html(&if files.is_empty() {
        empty("dmh.noFiles")
    } else {
        format!(
            r#"<ul class="dm-files">{}</ul>"#,
            files
                .iter()
                .map(|m| {
                    let name = m["fileName"].as_str().filter(|n| !n.is_empty()).unwrap_or("dosya");
                    let ext: String = name.rsplit('.').next().unwrap_or("").chars().take(4).collect::<String>().to_uppercase();
                    format!(
                        r#"
        <li class="dm-file-row">
          <span class="dm-file-ico" data-ext="{e}">{}<b>{e}</b></span>
          <span class="dm-file-copy"><strong>{}</strong><small>{}</small></span>
          <a class="ts-icon-btn" href="{}" download="{n}" title="{}">{}</a>
        </li>"#,
                        svg(icon::FILE, 22, 2.0),
                        esc(name),
                        shared(m),
                        esc(&safe(m)),
                        esc(&t("dmh.download")),
                        svg(icon::DOWNLOAD, 18, 2.0),
                        e = esc(&ext),
                        n = esc(name)
                    )
                })
                .collect::<String>()
        )
    });
}

fn find_input() -> Option<HtmlInputElement> {
    dom::qs("#dm-find input").map(|i| i.unchecked_into())
}

pub fn open_find() {
    let Some(bar) = dom::by_id("dm-find") else { return };
    if DM_TAB.with(|d| d.borrow().as_str() != "chat") {
        set_dm_tab("chat");
    }
    if dom::data(&bar, "ready").is_none() {
        dom::set_attr(&bar, "data-ready", "1");
        bar.set_inner_html(&format!(
            r#"{}<input type="text" class="dm-find-input" autocomplete="off" placeholder="{}" /><span class="dm-find-count"></span><button type="button" class="ts-icon-btn" data-find="prev" title="↑">{}</button><button type="button" class="ts-icon-btn" data-find="next" title="↓">{}</button><button type="button" class="ts-icon-btn" data-find="close" title="{}">{}</button>"#,
            svg(icon::SEARCH, 16, 2.0),
            esc(&t("dmh.findPlaceholder")),
            svg(icon::UP, 16, 2.0),
            svg(icon::DOWN, 16, 2.0),
            esc(&t("common.close")),
            svg(icon::X, 16, 2.0)
        ));
        if let Some(input) = find_input() {
            let i2 = input.clone();
            dom::on_el(&input, "input", move |_| run_find(&i2.value()));
            dom::on_el(&input, "keydown", |e| match dom::key_of(&e).as_str() {
                "Enter" => {
                    e.prevent_default();
                    step_find(if dom::as_kb(&e).is_some_and(|k| k.shift_key()) { -1 } else { 1 });
                }
                "Escape" => {
                    e.prevent_default();
                    e.stop_propagation();
                    close_find();
                }
                _ => {}
            });
        }
        dom::on_el(&bar, "click", |e| {
            let Some(b) = dom::closest(&e, "[data-find]") else { return };
            match dom::data(&b, "find").as_deref() {
                Some("close") => close_find(),
                Some("prev") => step_find(-1),
                _ => step_find(1),
            }
        });
    }
    dom::remove_class(&bar, "hidden");
    dom::class_id("dmh-search", "active", true);
    if let Some(input) = find_input() {
        let _ = input.focus();
        input.select();
        if !input.value().is_empty() {
            run_find(&input.value());
        }
    }
}

pub fn close_find() {
    let Some(bar) = dom::by_id("dm-find") else { return };
    dom::add_class(&bar, "hidden");
    dom::class_id("dmh-search", "active", false);
    clear_find();
}

fn clear_find() {
    FIND.with(|f| *f.borrow_mut() = (Vec::new(), -1));
    if let Some(b) = dom::by_id("dm-messages") {
        dom::remove_class(&b, "is-finding");
        for el in dom::qsa_in(&b, ".find-hit, .find-current") {
            dom::remove_class(&el, "find-hit");
            dom::remove_class(&el, "find-current");
        }
    }
}

fn run_find(q: &str) {
    clear_find();
    let count = dom::qs("#dm-find .dm-find-count");
    let q = q.trim().to_lowercase();
    let Some(bx) = dom::by_id("dm-messages").filter(|_| !q.is_empty()) else {
        if let Some(c) = count {
            dom::set_text(&c, "");
        }
        return;
    };
    dom::add_class(&bx, "is-finding");
    let hits: Vec<HtmlElement> = dom::qsa_in(&bx, ".dmx-msg").into_iter().filter(|el| dom::qs_in(el, ".dmx-content").map(|c| dom::text_of(&c).to_lowercase()).is_some_and(|tx| tx.contains(&q))).collect();
    for h in &hits {
        dom::add_class(h, "find-hit");
    }
    if let Some(c) = count {
        dom::set_text(&c, &if hits.is_empty() { t("dmh.findNone") } else { tv("dmh.findCount", &[("n", &hits.len())]) });
    }
    let n = hits.len() as i32;
    FIND.with(|f| *f.borrow_mut() = (hits, n));
    step_find(-1);
}

fn step_find(dir: i32) {
    FIND.with(|f| {
        let mut f = f.borrow_mut();
        let n = f.0.len() as i32;
        if n == 0 {
            return;
        }
        if let Some(cur) = f.0.get(f.1 as usize) {
            dom::remove_class(cur, "find-current");
        }
        f.1 = (f.1 + dir + n).rem_euclid(n);
        let el = &f.0[f.1 as usize];
        dom::add_class(el, "find-current");
        let o = web_sys::ScrollIntoViewOptions::new();
        o.set_block(web_sys::ScrollLogicalPosition::Center);
        el.scroll_into_view_with_scroll_into_view_options(&o);
    });
}

fn open_dm_more(anchor: Element) {
    let Some(fid) = active_fid() else { return };
    let f = super::friend(&fid).unwrap_or_default();
    let pinned = crate::shell::dm::is_pinned(&format!("f:{fid}"));
    let row = |ic: &str, k: &str, label: String, cls: &str| format!(r#"<button type="button" class="ts-menu-row {cls}" data-dm-more="{k}">{}<span class="ts-menu-text"><span>{}</span></span></button>"#, if ic.starts_with("<svg") { ic.to_string() } else { svg(ic, 18, 2.0) }, esc(&label));
    let is_friend = !f.name.is_empty() && !f.temporary;
    let html = format!(
        r#"<div class="ts-menu ts-row-menu" data-i18n-ignore>{}{}{}{}<div class="ts-menu-sep"></div>{}{}{}</div>"#,
        row(icon::USER, "profile", t("dm.toggleProfile"), ""),
        row(icon::PIN, "pin", t(if pinned { "chat.unpin" } else { "chat.pin" }), ""),
        row(if f.is_muted { icon::BELL } else { icon::BELL_OFF }, "mute", t(if f.is_muted { "dmh.unmute" } else { "dmh.mute" }), ""),
        row(icon::COPY, "copy", t("dmh.copyId"), ""),
        row(icon::X, "close", t("dmh.closeChat"), ""),
        if is_friend { row(&ui::icon("userMinus", 18), "remove", t("friends.removeTitle"), "is-danger") } else { String::new() },
        row(&ui::icon("ban", 18), "block", t("friends.block"), "is-danger")
    );
    let name = if f.name.is_empty() { fid.clone() } else { f.name.clone() };
    let pop = ui::popover(&html, Anchor::El(anchor), "", "bottom", None);
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-dm-more]") else { return };
        ui::close_popover();
        match dom::data(&b, "dmMore").as_deref() {
            Some("profile") => dom::click_id("dmh-profile-toggle"),
            Some("pin") => crate::shell::dm::toggle_pin(&format!("f:{fid}")),
            Some("mute") => crate::friends::toggle_mute_friend(&fid),
            Some("copy") => ui::copy_text(&fid),
            Some("close") => crate::shell::dm::hide_chat(&fid),
            Some(k @ ("remove" | "block")) => {
                let (fid, name, block) = (fid.clone(), name.clone(), k == "block");
                dom::spawn(async move {
                    if block {
                        crate::shell::friends::confirm_block(&fid, &name).await;
                    } else {
                        crate::friends::remove_friend(&fid).await;
                    }
                });
            }
            _ => {}
        }
    });
}

// ---------- call screen ----------

const TOOL_LABELS: [(&str, &str); 14] = [
    ("btn-call-chat", "call.toolChat"),
    ("btn-call-people", "call.toolPeople"),
    ("btn-show-server-invites", "call.toolInvite"),
    ("mic", "call.toolMic"),
    ("deaf", "call.toolDeafen"),
    ("ptt", "call.toolPtt"),
    ("share", "call.toolShare"),
    ("wb-btn", "call.toolBoard"),
    ("act-btn", "call.toolActivity"),
    ("rec", "call.toolRecord"),
    ("vol", "call.toolVolume"),
    ("founder-settings", "call.toolFounder"),
    ("settings", "call.toolSettings"),
    ("leave", "call.toolLeave"),
];

fn set_label(btn: &Element, key: &str) {
    let lbl = match dom::qs_in(btn, ":scope > .lbl") {
        Some(l) => l,
        None => {
            let l = dom::create_with("span", "lbl", "");
            let _ = btn.append_child(&l);
            l
        }
    };
    dom::set_attr(&lbl, "data-i18n", key);
    dom::set_text(&lbl, &t(key));
}

fn group(cls: &str) -> HtmlElement {
    dom::create_with("div", &format!("bar-group {cls}"), "")
}

fn set_more(panel: &HtmlElement, more: &HtmlElement, main: &Element, open: bool) {
    dom::toggle_class(panel, "hidden", !open);
    dom::toggle_class(more, "active", open);
    dom::set_attr(more, "aria-expanded", if open { "true" } else { "false" });
    if open {
        let (m, r) = (dom::rect(main), dom::rect(more));
        let w = if panel.offset_width() > 0 { panel.offset_width() as f64 } else { 240.0 };
        dom::set_style(panel, "top", &format!("{}px", r.bottom() - m.top() + 6.0));
        dom::set_style(panel, "left", &format!("{}px", (r.left() - m.left()).min(m.width() - w - 8.0).max(8.0)));
    } else {
        dom::class_id("volpop", "hidden", true);
    }
}

fn observe(target: &Element, attrs: &[&str], f: impl FnMut() + 'static) {
    let mut f = f;
    let cb = Closure::<dyn FnMut()>::new(move || f());
    if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
        let init = web_sys::MutationObserverInit::new();
        if attrs.is_empty() {
            init.set_child_list(true);
        } else {
            init.set_attributes(true);
            init.set_attribute_filter(&attrs.iter().map(|a| JsValue::from_str(a)).collect::<js_sys::Array>());
        }
        let _ = mo.observe_with_options(target, &init);
    }
    cb.forget();
}

/// Moves the call controls into the top bar as labelled groups; rarely used
/// tools go into a "More" panel (W/E/R shortcuts still `.click()` them).
fn build_call_toolbar() {
    let (Some(top), Some(bar)) = (dom::qs("#app .top-bar"), dom::qs("#app .bar")) else { return };
    if dom::data(&top, "teams").is_some() {
        return;
    }
    dom::set_attr(&top, "data-teams", "1");
    dom::add_class(&top, "call-topbar");
    if let Some(lead) = dom::qs_in(&top, ".call-topbar-lead") {
        let timer = dom::create_with("span", "call-timer", "--:--");
        timer.set_id("call-timer");
        dom::set_attr(&timer, "data-i18n-ignore", "");
        let _ = lead.prepend_with_node_1(&timer);
        // `dom::qs_in` yalnızca HTML öğesi döndürür; SVG doğrudan aranır.
        if let Ok(Some(s)) = lead.query_selector("svg") {
            s.remove();
        }
        let chip = dom::create_with("span", "call-id-chip", "");
        if let Some(l) = dom::qs_in(&top, ":scope > span:not(#display-server-id)") {
            l.remove();
        }
        if let Some(id_el) = dom::by_id("display-server-id") {
            let _ = id_el.remove_attribute("style");
            let _ = chip.append_child(&id_el);
        }
        if let Some(copy) = dom::by_id("btn-copy-id") {
            let _ = copy.remove_attribute("style");
            copy.set_class_name("call-id-copy");
            dom::set_attr(&copy, "data-i18n-title", "call.copyRoomId");
            copy.set_title(&t("call.copyRoomId"));
            let _ = chip.append_child(&copy);
            let phone = dom::create_with("button", "call-id-copy", &svg(icon::PHONE, 14, 2.0));
            phone.set_id("btn-room-qr");
            dom::set_attr(&phone, "type", "button");
            dom::set_attr(&phone, "data-i18n-title", "call.openOnPhone");
            phone.set_title(&t("call.openOnPhone"));
            dom::on_el(&phone, "click", |_| crate::room_qr::open(""));
            let _ = chip.append_child(&phone);
        }
        let _ = lead.append_child(&chip);
    }
    for d in dom::qsa_in(&top, r#":scope > div[style*="width: 1px"]"#) {
        d.remove();
    }
    let (g_view, g_tools, g_media) = (group("bar-view"), group("bar-tools"), group("bar-media"));
    let more = dom::create_with("button", "btn call-more-btn", &svg(icon::MORE, 20, 2.0));
    more.set_id("btn-call-more");
    dom::set_attr(&more, "type", "button");
    dom::set_attr(&more, "aria-haspopup", "true");
    dom::set_attr(&more, "aria-expanded", "false");
    dom::set_attr(&more, "data-i18n-title", "call.toolMore");
    more.set_title(&t("call.toolMore"));
    let _ = g_tools.append_child(&more);
    let panel = dom::create_with("div", "call-more-panel hidden", "");
    panel.set_id("call-more-panel");
    dom::set_attr(&panel, "role", "menu");
    let g_leave = dom::qs_in(&bar, ".call-leave-group").unwrap_or_else(|| group("call-leave-group"));
    let chat_btn = dom::by_id("btn-call-chat");
    if let Some(c) = &chat_btn {
        dom::add_class(c, "btn");
        let _ = g_view.append_child(c);
    }
    let people = dom::create_with("button", "btn call-chat-btn", &svg(icon::PEOPLE, 20, 2.0));
    people.set_id("btn-call-people");
    dom::set_attr(&people, "type", "button");
    dom::set_attr(&people, "data-i18n-title", "call.people");
    people.set_title(&t("call.people"));
    let _ = g_view.append_child(&people);
    if let Some(inv) = dom::by_id("btn-show-server-invites") {
        let _ = inv.remove_attribute("style");
        inv.set_class_name("btn call-invite-btn");
        inv.set_inner_html(&svg(icon::ADD_USER, 20, 2.0));
        dom::set_attr(&inv, "data-i18n-title", "call.inviteSomeone");
        inv.set_title(&t("call.inviteSomeone"));
        let _ = g_view.append_child(&inv);
    }
    let vol_wrap = dom::qs_in(&bar, ".vol-wrap");
    // Etkinlikler görüşmenin ana parçası: "Diğer" menüsüne gömülmez.
    if let Some(act) = dom::by_id("act-btn") {
        let _ = g_tools.insert_before(&act, Some(&more));
    }
    for id in ["wb-btn", "rec"] {
        if let Some(b) = dom::by_id(id) {
            let _ = panel.append_child(&b);
        }
    }
    if let Some(v) = &vol_wrap {
        let _ = panel.append_child(v);
    }
    for id in ["founder-settings", "settings"] {
        if let Some(b) = dom::by_id(id) {
            let _ = panel.append_child(&b);
        }
    }
    for id in ["mic", "deaf", "ptt", "share"] {
        if let Some(b) = dom::by_id(id) {
            let _ = g_media.append_child(&b);
        }
    }
    for g in dom::qsa_in(&bar, ":scope > .bar-group") {
        if !g.is_same_node(Some(&g_leave)) {
            g.remove();
        }
    }
    let _ = bar.prepend_with_node_3(&g_view, &g_tools, &g_media);
    let _ = bar.append_child(&g_leave);
    for (id, key) in TOOL_LABELS {
        if let Some(b) = dom::by_id(id).or_else(|| dom::qs_in(&panel, &format!("#{id}"))) {
            set_label(&b, key);
        }
    }
    set_label(&more, "call.toolMore");
    let _ = top.append_child(&bar);
    // The panel lives in .main: .bar scrolls horizontally and would clip it.
    let Some(main) = top.parent_element() else { return };
    let _ = main.append_child(&panel);
    {
        let (p, m, mn) = (panel.clone(), more.clone(), main.clone());
        dom::on_el(&more, "click", move |e| {
            e.stop_propagation();
            set_more(&p, &m, &mn, dom::has_class(&p, "hidden"));
        });
    }
    {
        let (p, m, mn) = (panel.clone(), more.clone(), main.clone());
        dom::on_el(&panel, "click", move |e| {
            // The volume button opens its own slider; everything else closes the menu.
            if let Some(b) = dom::closest(&e, "button") {
                if b.id() != "vol" && dom::closest(&e, "#volpop").is_none() {
                    set_more(&p, &m, &mn, false);
                }
            }
        });
    }
    {
        let (p, m, mn) = (panel.clone(), more.clone(), main.clone());
        dom::on_el(dom::document().as_ref(), "mousedown", move |e| {
            if dom::has_class(&p, "hidden") || dom::closest(&e, "#call-more-panel, #btn-call-more").is_some() {
                return;
            }
            set_more(&p, &m, &mn, false);
        });
    }
    {
        let (p, m, mn) = (panel.clone(), more.clone(), main.clone());
        dom::on_el(dom::document().as_ref(), "keydown", move |e| {
            if dom::key_of(&e) == "Escape" && !dom::has_class(&p, "hidden") {
                set_more(&p, &m, &mn, false);
            }
        });
    }
    {
        let (p, m, mn) = (panel.clone(), more.clone(), main.clone());
        dom::on_el(dom::window().as_ref(), "resize", move |_| {
            if !dom::has_class(&p, "hidden") {
                set_more(&p, &m, &mn, true);
            }
        });
    }
    let p2 = people.clone();
    dom::on_el(&people, "click", move |_| {
        let open = dom::by_id("app").is_some_and(|a| dom::has_class(&a, "side-open")) && dom::qs("#app > aside.sidebar").and_then(|s| dom::data(&s, "tab")).as_deref() == Some("people");
        crate::shell::core::set_call_side(!open, Some("people"));
        dom::toggle_class(&p2, "active", !open);
    });
    // Keep the button highlights in step with the side panel.
    let sync_side = move || {
        let open = dom::by_id("app").is_some_and(|a| dom::has_class(&a, "side-open"));
        let tab = dom::qs("#app > aside.sidebar").and_then(|s| dom::data(&s, "tab")).unwrap_or_default();
        if let Some(c) = dom::by_id("btn-call-chat") {
            dom::toggle_class(&c, "active", open && tab == "chat");
        }
        dom::toggle_class(&people, "active", open && tab == "people");
    };
    let s2 = sync_side.clone();
    if let Some(app) = dom::by_id("app") {
        observe(&app, &["class"], sync_side);
    }
    if let Some(side) = dom::qs("#app > aside.sidebar") {
        observe(&side, &["data-tab"], s2);
    }
    // Centre stage: big avatar + "Calling…" / "Waiting" while alone.
    let stage = dom::create_with("div", "call-stage", "");
    stage.set_id("call-stage");
    dom::set_attr(&stage, "data-i18n-ignore", "");
    if let Some(grid) = dom::by_id("grid") {
        let _ = grid.before_with_node_1(&stage);
    }
    dom::on_el(&stage, "click", |e| {
        let Some(b) = dom::closest(&e, "[data-stage]") else { return };
        match dom::data(&b, "stage").as_deref() {
            Some("invite") => dom::click_id("btn-show-server-invites"),
            Some("copy") => dom::click_id("btn-copy-id"),
            Some("phone") => crate::room_qr::open(""),
            _ => {}
        }
    });
}

/// Bu ODADA geçen süre: odaya girince başlar (yalnızken de), çıkınca sıfırlanır.
/// Arama geçmişindeki "bağlı kalınan süre" ayrıdır (call_log.rs).
fn tick_timer() {
    let Some(el) = dom::by_id("call-timer") else { return };
    let set = |text: &str| {
        if dom::text_of(&el) != text {
            dom::set_text(&el, text);
        }
    };
    let (room, joined) = state::with(|s| (s.room.clone(), s.joined_at));
    if room.is_empty() {
        CONNECTED_AT.with(|c| c.set(0.0));
        TIMER_ROOM.with(|r| r.borrow_mut().clear());
        set("0:00");
        return;
    }
    let now = dom::now();
    if TIMER_ROOM.with(|r| *r.borrow() != room) || CONNECTED_AT.with(|c| c.get()) == 0.0 {
        TIMER_ROOM.with(|r| *r.borrow_mut() = room);
        CONNECTED_AT.with(|c| c.set(if joined > 0.0 && joined <= now { joined } else { now }));
    }
    let s = ((now - CONNECTED_AT.with(|c| c.get())) / 1000.0).max(0.0) as u64;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    set(&if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") });
    let title = t("call.timerTitle");
    if el.title() != title {
        el.set_title(&title);
    }
}

pub fn sync_stage() {
    let (Some(main), Some(grid), Some(stage)) = (dom::qs("#view-call .main"), dom::by_id("grid"), dom::by_id("call-stage")) else { return };
    // toggle(false) does not rewrite the attribute (no observer feedback loop).
    if !in_call() {
        dom::toggle_class(&main, "stage-solo", false);
        dom::toggle_class(&main, "stage-duo", false);
        STAGE_KEY.with(|k| k.borrow_mut().clear());
        return;
    }
    let tiles = dom::qsa_in(&grid, ".ptile[data-tile-uid]");
    let remote = tiles.iter().filter(|t| dom::data(t, "tileUid").as_deref() != Some("self")).count();
    let card_open = dom::qsa_in(&grid, ".vcard").iter().any(|c| !dom::has_class(c, "hidden") && !dom::has_class(c, "ptile"));
    let focus = dom::has_class(&main, "focus-mode");
    let solo = !focus && !card_open && remote == 0 && !tiles.is_empty();
    let duo = !focus && !card_open && remote == 1;
    dom::toggle_class(&main, "stage-solo", solo);
    dom::toggle_class(&main, "stage-duo", duo);
    if !solo {
        STAGE_KEY.with(|k| k.borrow_mut().clear());
        return;
    }
    let out = super::direct_call::outgoing();
    let ringing = out.as_ref().is_some_and(|o| !o.answered);
    let target = out.as_ref().filter(|_| ringing).and_then(|o| o.fids.first().cloned());
    let f = target.as_deref().and_then(super::friend);
    let (my_av, my_name, my_fid, room) = state::with(|s| (s.my_avatar.clone(), s.my_name.clone(), s.friend_id.clone(), s.room.clone()));
    // Katılan taraf ilk eşe bağlanana kadar "Bağlanıyor…" görür.
    let connecting = !ringing && state::with(|s| s.is_joining);
    let key = format!("{}|{}|{}|{}|{}", if ringing { "r" } else if connecting { "c" } else { "w" }, target.clone().unwrap_or_default(), f.as_ref().and_then(|f| f.avatar.clone()).unwrap_or_default(), my_av.clone().unwrap_or_default(), room);
    if STAGE_KEY.with(|k| *k.borrow() == key) {
        return;
    }
    STAGE_KEY.with(|k| *k.borrow_mut() = key);
    let prof = crate::shell::profile::mine();
    let av = match (&f, &target) {
        (Some(f), Some(tg)) => ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(tg), size: 132, ..Default::default() }),
        _ => ui::avatar_html(&Avatar { src: my_av.as_deref(), name: &my_name, seed: Some(&my_fid), size: 132, frame: &prof.frame, color: Some(&prof.avatar_color), ..Default::default() }),
    };
    let extra = out.as_ref().map(|o| o.fids.len()).unwrap_or(0);
    stage.set_inner_html(&format!(
        r#"<div class="call-stage-av {}">{av}</div><strong class="call-stage-title">{}</strong>{}{}"#,
        if ringing { "is-ringing" } else { "" },
        esc(&t(if ringing { "call.calling" } else if connecting { "call.connecting" } else { "call.waiting" })),
        match (&f, ringing) {
            (Some(f), true) => format!(r#"<span class="call-stage-sub">{}{}</span>"#, esc(&f.name), if extra > 1 { format!(" +{}", extra - 1) } else { String::new() }),
            _ => String::new(),
        },
        if ringing {
            String::new()
        } else {
            format!(
                r#"<div class="call-stage-actions"><button type="button" class="ts-pill-btn is-primary" data-stage="invite">{}<span>{}</span></button><button type="button" class="ts-pill-btn" data-stage="copy">{}<span>{}</span></button><button type="button" class="ts-pill-btn" data-stage="phone">{}<span>{}</span></button></div>"#,
                svg(icon::ADD_USER, 16, 2.0),
                esc(&t("call.inviteSomeone")),
                svg(icon::COPY, 16, 2.0),
                esc(&t("call.copyRoomId")),
                svg(icon::PHONE, 16, 2.0),
                esc(&t("call.openOnPhone"))
            )
        }
    ));
}

// ---------- wiring ----------

pub fn init() {
    build_call_toolbar();
    dom::on_click("rail-brand", |_| crate::shell::core::set_view("friends", None));

    dom::on_click("rail-calls", |_| crate::shell::core::set_view("calls", None));
    dom::on_click("rail-meet", |e| {
        if let Some(a) = el_of(&e) {
            open_meet_menu(a);
        }
    });
    dom::on_click("rail-settings", |_| crate::settings::open_user_settings("general"));
    dom::on_click("rail-account", |e| {
        if let Some(a) = el_of(&e) {
            open_account_menu(a);
        }
    });
    dom::on_click("side-meet-now", |_| meet_now(""));
    dom::on_click("dmh-voice-call", |_| {
        if let Some(fid) = active_fid() {
            super::direct_call::call(&fid);
        }
    });
    dom::on_click("dmh-add-people", |e| {
        if let Some(a) = el_of(&e) {
            crate::space::group_view::open_create_with(a, active_fid().into_iter().collect());
        }
    });
    dom::on_click("dmh-search", |_| {
        if dom::by_id("dm-find").is_some_and(|b| dom::has_class(&b, "hidden")) {
            open_find();
        } else {
            close_find();
        }
    });
    dom::on_click("dmh-more", |e| {
        if let Some(a) = el_of(&e) {
            open_dm_more(a);
        }
    });
    if let Some(tabs) = dom::by_id("dmh-tabs") {
        dom::on_el(&tabs, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-dmtab]") {
                set_dm_tab(&dom::data(&b, "dmtab").unwrap_or_else(|| "chat".into()));
            }
        });
    }
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:dm-header", |e| {
        let fid = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "fid"));
        if DM_TAB_FID.with(|d| *d.borrow() != fid) {
            DM_TAB_FID.with(|d| *d.borrow_mut() = fid);
            close_find();
            set_dm_tab("chat");
        } else if DM_TAB.with(|d| d.borrow().as_str() != "chat") {
            render_media_pane();
        }
    });
    dom::on_el(doc.as_ref(), "keydown", |e| {
        let Some(k) = dom::as_kb(&e) else { return };
        if (k.ctrl_key() || k.meta_key()) && k.code() == "KeyF" && crate::shell::core::current_view() == "dm" {
            e.prevent_default();
            open_find();
        }
    });
    // New messages refresh open find results and the media tabs.
    if let Some(bx) = dom::by_id("dm-messages") {
        observe(&bx, &[], || {
            if let Some(q) = dom::by_id("dm-find").filter(|b| !dom::has_class(b, "hidden")).and_then(|_| find_input()).map(|i| i.value()).filter(|q| !q.is_empty()) {
                run_find(&q);
            }
            if DM_TAB.with(|d| d.borrow().as_str() != "chat") {
                render_media_pane();
            }
        });
    }
    dom::on_el(doc.as_ref(), "ts:call", |_| {
        CONNECTED_AT.with(|c| c.set(0.0));
        tick_timer();
        sync_stage();
    });
    dom::on_el(doc.as_ref(), "ts:direct-call", |_| {
        STAGE_KEY.with(|k| k.borrow_mut().clear());
        sync_stage();
    });
    if let Some(grid) = dom::by_id("grid") {
        // childList + class attribute on the grid itself.
        let cb = Closure::<dyn FnMut()>::new(sync_stage);
        if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
            let init = web_sys::MutationObserverInit::new();
            init.set_child_list(true);
            init.set_attributes(true);
            init.set_attribute_filter(&js_sys::Array::of1(&"class".into()));
            let _ = mo.observe_with_options(&grid, &init);
        }
        cb.forget();
    }
    if let Some(main) = dom::qs("#view-call .main") {
        observe(&main, &["class"], sync_stage);
    }
    dom::set_interval(1000, || {
        tick_timer();
        sync_stage();
    });
}
