//! Shell DM side: chat list (pins, filters, sections, unread, hidden chats),
//! DM header/profile panel, Discord-style grouped message rendering
//! (port of js/shell-dm.js).

use crate::i18n::{format_time, t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::{dom, state, storage};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;

const PANEL_KEY: &str = "teamsync_dm_profile_panel";
const FILTER_KEY: &str = "teamsync_chat_filter";
const COLLAPSE_KEY: &str = "teamsync_chat_collapsed";
const GROUP_GAP: f64 = 7.0 * 60.0 * 1000.0;
const REACT_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" y1="9" x2="9.01" y2="9"/><line x1="15" y1="9" x2="15.01" y2="9"/></svg>"#;
const MORE_SVG: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="19" cy="12" r="1.7"/></svg>"#;
const CHEVRON_SVG: &str = r#"<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"/></svg>"#;
const PIN_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="12" y1="17" x2="12" y2="22"/><path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z"/></svg>"#;
const USER_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M4 21v-1a6 6 0 0 1 6-6h4a6 6 0 0 1 6 6v1"/></svg>"#;
const X_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#;

#[derive(Default)]
struct S {
    loaded_for: Option<String>,
    unread: Map<String, Value>,
    hidden_at: Map<String, Value>,
    pins: Vec<String>,
    filter: Option<String>,
    collapsed: Map<String, Value>,
}

thread_local! {
    static ST: RefCell<S> = RefCell::new(S {
        filter: storage::get(FILTER_KEY),
        collapsed: match storage::get_value(COLLAPSE_KEY) { Value::Object(m) => m, _ => Map::new() },
        ..Default::default()
    });
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn ensure_loaded() {
    let fid = state::friend_id();
    if fid.is_empty() || ST.with(|s| s.borrow().loaded_for.as_deref() == Some(fid.as_str())) {
        return;
    }
    let unread = obj(storage::get_value(&format!("teamsync_dm_unread_{fid}")));
    let hidden = obj(storage::get_value(&format!("teamsync_dm_hidden_{fid}")));
    let pins: Vec<String> = storage::get_value(&format!("teamsync_chat_pins_{fid}"))
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.loaded_for = Some(fid);
        s.unread = unread;
        s.hidden_at = hidden;
        s.pins = pins;
    });
}

fn persist() {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    ST.with(|s| {
        let s = s.borrow();
        storage::set_json(&format!("teamsync_dm_unread_{fid}"), &s.unread);
        storage::set_json(&format!("teamsync_dm_hidden_{fid}"), &s.hidden_at);
        storage::set_json(&format!("teamsync_chat_pins_{fid}"), &s.pins);
    });
}

pub fn total_unread() -> usize {
    ensure_loaded();
    let own: f64 = ST.with(|s| s.borrow().unread.values().map(|v| v.as_f64().unwrap_or(0.0)).sum());
    own as usize + crate::space::groups::total_unread()
}

fn last_timestamp(fid: &str) -> f64 {
    state::with(|s| s.dms.get(fid).and_then(|l| l.as_array()).and_then(|l| l.last()).and_then(|m| m["timestamp"].as_f64())).unwrap_or(0.0)
}

pub fn is_viewing(fid: &str) -> bool {
    crate::shell::core::is_active()
        && crate::shell::core::current_view() == "dm"
        && state::with(|s| s.active_dm.as_deref() == Some(fid))
        && dom::document().has_focus().unwrap_or(false)
}

pub fn on_received(fid: &str) {
    ensure_loaded();
    let viewing = is_viewing(fid);
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.hidden_at.remove(fid);
        if !viewing {
            let n = s.unread.get(fid).and_then(|v| v.as_u64()).unwrap_or(0);
            s.unread.insert(fid.to_string(), json!(n + 1));
        }
    });
    persist();
    render_list();
    crate::shell::friends::render_badges();
}

pub fn clear_unread(fid: &str) {
    ensure_loaded();
    if ST.with(|s| s.borrow_mut().unread.remove(fid)).is_none() {
        return;
    }
    persist();
    render_list();
    crate::shell::friends::render_badges();
}

pub fn unhide(fid: &str) {
    ensure_loaded();
    if ST.with(|s| s.borrow_mut().hidden_at.remove(fid)).is_some() {
        persist();
    }
}

fn current_dm_view() -> Option<String> {
    (crate::shell::core::current_view() == "dm").then(crate::shell::core::view_param).flatten()
}

fn list_ids() -> Vec<String> {
    ensure_loaded();
    let (mut ids, active): (Vec<String>, Option<String>) = state::with(|s| {
        let ids = s.dms.iter().filter(|(k, v)| v.as_array().is_some_and(|a| !a.is_empty()) && s.friends.contains_key(*k)).map(|(k, _)| k.clone()).collect();
        (ids, s.active_dm.clone().filter(|a| s.friends.contains_key(a)))
    });
    if let Some(a) = active {
        if !ids.contains(&a) {
            ids.push(a);
        }
    }
    let cur = current_dm_view();
    ids.retain(|fid| {
        let hidden = ST.with(|s| s.borrow().hidden_at.get(fid).and_then(|v| v.as_f64()));
        hidden.is_none_or(|h| last_timestamp(fid) > h) || cur.as_deref() == Some(fid.as_str())
    });
    ids.sort_by(|a, b| last_timestamp(b).total_cmp(&last_timestamp(a)));
    ids
}

fn sub_line(fid: &str) -> Option<(&'static str, String)> {
    let p = crate::shell::status::presence_of(fid)?;
    if p["act"].is_object() {
        return Some(("is-activity", esc(&tv("activity.playingLine", &[("name", &p["act"]["n"].as_str().unwrap_or(""))]))));
    }
    if p["cs"].is_object() {
        let e = p["cs"]["e"].as_str().unwrap_or("");
        return Some(("", format!("{}{}", if e.is_empty() { String::new() } else { format!("{} ", esc(e)) }, esc(p["cs"]["t"].as_str().unwrap_or("")))));
    }
    None
}

pub fn preview_of(m: &Value) -> String {
    let text = match m["type"].as_str() {
        Some("image") => t("chat.sentPhoto"),
        Some("video") => t("chat.sentVideo"),
        Some("file") => t("chat.sentFile"),
        _ if m["isCensored"].as_bool().unwrap_or(false) => "•••".into(),
        _ => m["content"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "),
    };
    if m["sender"] == "me" {
        tv("chat.you", &[("text", &text)])
    } else {
        text
    }
}

fn locale() -> String {
    dom::html().get_attribute("lang").unwrap_or_default()
}

fn date_fmt(ts: f64, opts: &[(&str, &str)]) -> String {
    let d = js_sys::Date::new(&ts.into());
    let o = js_sys::Object::new();
    for (k, v) in opts {
        crate::js::set(&o, k, *v);
    }
    let loc = locale();
    let locs = if loc.is_empty() { js_sys::Array::new() } else { js_sys::Array::of1(&loc.into()) };
    crate::js::call(d.as_ref(), "toLocaleDateString", &[locs.into(), o.into()]).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

fn day_start(ts: f64) -> f64 {
    let d = js_sys::Date::new(&ts.into());
    js_sys::Date::new_with_year_month_day(d.get_full_year(), d.get_month() as i32, d.get_date() as i32).get_time()
}

pub fn short_time(ts: f64) -> String {
    if ts <= 0.0 {
        return String::new();
    }
    let days = ((day_start(dom::now()) - day_start(ts)) / 86_400_000.0).round() as i64;
    if days <= 0 {
        return format_time(ts, None);
    }
    if days == 1 {
        return t("dm.yesterday");
    }
    if days < 7 {
        return date_fmt(ts, &[("weekday", "short")]);
    }
    let same_year = js_sys::Date::new(&ts.into()).get_full_year() == js_sys::Date::new_0().get_full_year();
    if same_year {
        date_fmt(ts, &[("day", "numeric"), ("month", "numeric")])
    } else {
        date_fmt(ts, &[("day", "numeric"), ("month", "numeric"), ("year", "2-digit")])
    }
}

pub fn day_label(ts: f64) -> String {
    let today = day_start(dom::now());
    let d = day_start(ts);
    if d == today {
        return t("dm.today");
    }
    if (today - d - 86_400_000.0).abs() < 4_000_000.0 {
        return t("dm.yesterday");
    }
    let same_year = js_sys::Date::new(&ts.into()).get_full_year() == js_sys::Date::new_0().get_full_year();
    if same_year {
        date_fmt(ts, &[("weekday", "long"), ("day", "numeric"), ("month", "long")])
    } else {
        date_fmt(ts, &[("weekday", "long"), ("day", "numeric"), ("month", "long"), ("year", "numeric")])
    }
}

fn pin_key(fid: Option<&str>, gid: Option<&str>) -> String {
    match gid {
        Some(g) => format!("g:{g}"),
        None => format!("f:{}", fid.unwrap_or("")),
    }
}

pub fn is_pinned(key: &str) -> bool {
    ensure_loaded();
    ST.with(|s| s.borrow().pins.iter().any(|p| p == key))
}

pub fn toggle_pin(key: &str) {
    ensure_loaded();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if s.pins.iter().any(|p| p == key) {
            s.pins.retain(|p| p != key);
        } else {
            s.pins.insert(0, key.to_string());
        }
    });
    persist();
    render_list();
}

fn set_filter(next: &str) {
    let f = ST.with(|s| {
        let mut s = s.borrow_mut();
        s.filter = if s.filter.as_deref() == Some(next) { None } else { Some(next.to_string()) };
        s.filter.clone()
    });
    match f {
        Some(f) => storage::set(FILTER_KEY, &f),
        None => storage::remove(FILTER_KEY),
    }
    render_list();
}

struct Item {
    fid: Option<String>,
    gid: Option<String>,
    ts: f64,
    unread: u64,
    online: bool,
    st: String,
    last: Option<Value>,
    group: Option<crate::space::groups::ListEntry>,
}

pub fn render_list() {
    let Some(host) = dom::by_id("dm-list") else { return };
    ensure_loaded();
    let filter = ST.with(|s| s.borrow().filter.clone());
    for b in dom::qsa("#chat-filters [data-cf]") {
        let on = dom::data(&b, "cf") == filter;
        dom::toggle_class(&b, "active", on);
        dom::set_attr(&b, "aria-pressed", if on { "true" } else { "false" });
    }
    let active = current_dm_view();
    let active_group = (crate::shell::core::current_view() == "group").then(crate::shell::core::view_param).flatten();
    let mut items: Vec<Item> = list_ids()
        .into_iter()
        .map(|fid| {
            let st = crate::shell::status::status_of(&fid);
            let last = state::with(|s| s.dms.get(&fid).and_then(|l| l.as_array()).and_then(|l| l.last().cloned()));
            Item {
                ts: last_timestamp(&fid),
                unread: ST.with(|s| s.borrow().unread.get(&fid).and_then(|v| v.as_u64()).unwrap_or(0)),
                online: st != "offline" && st != "invisible",
                st,
                last,
                fid: Some(fid),
                gid: None,
                group: None,
            }
        })
        .collect();
    for g in crate::space::groups::list() {
        items.push(Item { fid: None, gid: Some(g.gid.clone()), ts: g.last_ts, unread: g.unread, online: g.call.is_some(), st: String::new(), last: None, group: Some(g) });
    }
    if items.is_empty() {
        host.set_inner_html(&format!(r#"<li class="dm-list-empty">{}</li>"#, esc(&t("chat.startHint"))));
        return;
    }
    let pass = |it: &Item| match filter.as_deref() {
        None => true,
        Some("unread") => it.unread > 0,
        Some("groups") => it.gid.is_some(),
        Some("online") => it.online,
        _ => true,
    };
    let mut shown: Vec<Item> = items.into_iter().filter(|it| pass(it) || (it.fid.is_some() && it.fid == active) || (it.gid.is_some() && it.gid == active_group)).collect();
    shown.sort_by(|a, b| b.ts.total_cmp(&a.ts));
    if shown.is_empty() {
        host.set_inner_html(&format!(r#"<li class="dm-list-empty">{}</li>"#, esc(&t("chat.noFilterMatch"))));
        return;
    }
    let pins = ST.with(|s| s.borrow().pins.clone());
    let key = |it: &Item| pin_key(it.fid.as_deref(), it.gid.as_deref());
    let (mut pinned, rest): (Vec<Item>, Vec<Item>) = shown.into_iter().partition(|it| pins.contains(&key(it)));
    pinned.sort_by_key(|it| pins.iter().position(|p| *p == key(it)).unwrap_or(usize::MAX));
    let collapsed = ST.with(|s| s.borrow().collapsed.clone());
    let more = |it: &Item| format!(r#"<button type="button" class="dm-row-more" data-row-menu="{}" title="{}">{MORE_SVG}</button>"#, esc(&key(it)), esc(&t("dmh.more")));
    let dm_row = |it: &Item| {
        let fid = it.fid.as_deref().unwrap_or("");
        let f = state::with(|s| s.friends.get(fid).cloned()).unwrap_or_default();
        let nick = crate::volume::nickname(fid);
        let sub = match &it.last {
            Some(m) => Some(("", esc(&preview_of(m)))),
            None => sub_line(fid),
        };
        let n = it.unread;
        format!(
            r#"
        <li class="dm-row chat-row {} {} {}" data-fid="{}">
          {}
          <span class="dm-row-copy">
            <span class="dm-row-top"><span class="dm-row-name">{}</span><time class="dm-row-time">{}</time></span>
            <span class="dm-row-sub {}">{}</span>
          </span>
          {}
          {}
        </li>"#,
            if active.as_deref() == Some(fid) { "active" } else { "" },
            if n > 0 { "has-unread" } else { "" },
            if it.st == "offline" { "is-offline" } else { "" },
            esc(fid),
            ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 36, status: Some(&it.st), ..Default::default() }),
            esc(nick.as_deref().filter(|n| !n.is_empty()).unwrap_or(if f.name.is_empty() { fid } else { &f.name })),
            esc(&short_time(it.ts)),
            sub.as_ref().map(|s| s.0).unwrap_or(""),
            sub.map(|s| s.1).unwrap_or_default(),
            if n > 0 { format!(r#"<span class="ts-count-badge">{}</span>"#, if n > 99 { "99+".into() } else { n.to_string() }) } else { String::new() },
            more(it)
        )
    };
    let group_row = |it: &Item| {
        let Some(g) = &it.group else { return String::new() };
        let stack = crate::space::group_view::stack_html(&g.gid, &g.members, 36);
        let sub = match &g.call {
            Some(started) => format!(r#"<span class="dm-row-sub grp-row-call">🔊 {} · {}</span>"#, esc(&t("groups.inCall")), ui::since_html(*started, "")),
            None => format!(r#"<span class="dm-row-sub">{}</span>"#, esc(&tv("groups.memberCount", &[("n", &g.members.len())]))),
        };
        format!(
            r#"
        <li class="dm-row chat-row grp-row {} {}" data-gid="{}">
          {stack}
          <span class="dm-row-copy">
            <span class="dm-row-top"><span class="dm-row-name">{}</span><time class="dm-row-time">{}</time></span>
            {sub}
          </span>
          {}
          {}
        </li>"#,
            if active_group.as_deref() == Some(g.gid.as_str()) { "active" } else { "" },
            if g.unread > 0 { "has-unread" } else { "" },
            esc(&g.gid),
            esc(&g.title),
            esc(&short_time(it.ts)),
            if g.unread > 0 { format!(r#"<span class="ts-count-badge">{}</span>"#, if g.unread > 99 { "99+".into() } else { g.unread.to_string() }) } else { String::new() },
            more(it)
        )
    };
    let section = |k: &str, label: String, list: &[Item]| {
        if list.is_empty() {
            return String::new();
        }
        let closed = collapsed.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        let rows: String = if closed { String::new() } else { list.iter().map(|it| if it.gid.is_some() { group_row(it) } else { dm_row(it) }).collect() };
        format!(
            r#"
        <li class="dm-sec {}" data-sec="{k}">
          <button type="button" class="dm-sec-btn" data-sec-toggle="{k}" aria-expanded="{}">{CHEVRON_SVG}<span>{}</span></button>
        </li>
        {rows}"#,
            if closed { "is-collapsed" } else { "" },
            if closed { "false" } else { "true" },
            esc(&label)
        )
    };
    host.set_inner_html(&format!("{}{}", section("pinned", t("chat.pinned"), &pinned), section("recent", t("chat.recent"), &rest)));
}

pub fn mark_active(fid: Option<&str>, gid: Option<&str>) {
    for li in dom::qsa("#dm-list .dm-row") {
        let on = fid.is_some_and(|f| dom::data(&li, "fid").as_deref() == Some(f)) || gid.is_some_and(|g| dom::data(&li, "gid").as_deref() == Some(g));
        dom::toggle_class(&li, "active", on);
    }
}

fn open_row_menu(key: &str, anchor: web_sys::Element) {
    let is_group = key.starts_with("g:");
    let id = key[2..].to_string();
    let row = |icon: &str, action: &str, label: String, cls: &str| {
        format!(r#"<button type="button" class="ts-menu-row {cls}" data-rm="{action}">{icon}<span class="ts-menu-text"><span>{}</span></span></button>"#, esc(&label))
    };
    let extra = if is_group {
        String::new()
    } else {
        format!(r#"{}<div class="ts-menu-sep"></div>{}"#, row(USER_SVG, "profile", t("dm.toggleProfile"), ""), row(X_SVG, "close", t("dmh.closeChat"), "is-danger"))
    };
    let html = format!(
        r#"<div class="ts-menu ts-row-menu">{}{extra}</div>"#,
        row(PIN_SVG, "pin", t(if is_pinned(key) { "chat.unpin" } else { "chat.pin" }), "")
    );
    let pop = ui::popover(&html, Anchor::El(anchor.clone()), "", "right", None);
    let key = key.to_string();
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-rm]") else { return };
        ui::close_popover();
        match dom::data(&b, "rm").as_deref() {
            Some("pin") => toggle_pin(&key),
            Some("profile") => crate::shell::profile::show_friend(&id, Anchor::El(anchor.clone())),
            Some("close") => hide_chat(&id),
            _ => {}
        }
    });
}

pub fn hide_chat(fid: &str) {
    ensure_loaded();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.hidden_at.insert(fid.to_string(), json!(dom::now()));
        s.unread.remove(fid);
    });
    persist();
    if current_dm_view().as_deref() == Some(fid) {
        crate::shell::core::set_view("friends", None);
    }
    render_list();
    crate::shell::friends::render_badges();
}

fn panel_open() -> bool {
    storage::get(PANEL_KEY).as_deref() == Some("1")
}

pub fn presence_text(fid: &str) -> (String, String) {
    let st = crate::shell::status::status_of(fid);
    let in_room = state::with(|s| s.friends.get(fid).is_some_and(|f| f.room.as_deref().is_some_and(|r| !r.is_empty())));
    if in_room && st != "offline" && st != "invisible" {
        return (st, t("presence.inCall"));
    }
    match st.as_str() {
        "online" => (st, t("presence.online")),
        "idle" => (st, t("presence.away")),
        "dnd" => (st, t("presence.busy")),
        _ => {
            let when = crate::teams::last_seen::label(fid);
            ("offline".into(), if when.is_empty() { t("presence.offline") } else { tv("presence.lastSeen", &[("when", &when)]) })
        }
    }
}

pub fn render_header(fid: &str) {
    let f = state::with(|s| s.friends.get(fid).cloned()).unwrap_or_default();
    let st = crate::shell::status::status_of(fid);
    let p = crate::shell::status::presence_of(fid).unwrap_or(Value::Null);
    if let Some(who) = dom::by_id("dmh-who") {
        let (pst, ptext) = presence_text(fid);
        let extra = if p["cs"].is_object() {
            let e = p["cs"]["e"].as_str().unwrap_or("");
            format!("{}{}", if e.is_empty() { String::new() } else { format!("{e} ") }, p["cs"]["t"].as_str().unwrap_or(""))
        } else if p["act"].is_object() {
            tv("activity.playingLine", &[("name", &p["act"]["n"].as_str().unwrap_or(""))])
        } else {
            String::new()
        };
        let nick = crate::volume::nickname(fid);
        who.set_inner_html(&format!(
            r#"
        {}
        <span class="dmh-copy">
          <span class="dmh-name">{}</span>
          <span class="dmh-sub dmh-presence s-{}">{}{}</span>
        </span>"#,
            ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&st), ..Default::default() }),
            esc(nick.as_deref().filter(|n| !n.is_empty()).unwrap_or(if f.name.is_empty() { fid } else { &f.name })),
            esc(&pst),
            esc(&ptext),
            if extra.is_empty() { String::new() } else { format!(" · {}", esc(&extra)) }
        ));
    }
    if let Some(i) = dom::input("dm-input") {
        i.set_placeholder(&t("composer.placeholder"));
    }
    let open = panel_open();
    dom::class_id("view-dm", "panel-open", open);
    dom::class_id("dmh-profile-toggle", "active", open);
    if let (Some(panel), true) = (dom::by_id("dm-profile-panel"), open) {
        crate::shell::profile::request(fid, 0, false);
        let m = crate::shell::profile::friend_model(fid);
        panel.set_inner_html(&crate::shell::profile::card_html(&m, &crate::shell::profile::CardOpts { cls: "pc-panel", ..Default::default() }));
    }
    dom::dispatch_custom(dom::document().as_ref(), "ts:dm-header", &crate::jsobj! { "fid" => fid });
}

pub fn show(fid: &str) {
    if fid.is_empty() {
        return;
    }
    unhide(fid);
    if state::with(|s| s.active_dm.as_deref() != Some(fid)) {
        state::with_mut(|s| {
            s.active_dm = Some(fid.to_string());
            s.dms.entry(fid.to_string()).or_insert_with(|| json!([]));
        });
        crate::dm::render_dms();
    }
    render_header(fid);
    clear_unread(fid);
    render_list();
    dom::set_timeout(30, || dom::focus_id("dm-input"));
}

/// Discord-style grouping: day separators, consecutive messages within 7
/// minutes merge under one header.
pub fn grouped_html(fid: &str, rendered: &[(Value, String)]) -> String {
    let f = state::with(|s| s.friends.get(fid).cloned()).unwrap_or_default();
    let name = if f.name.is_empty() { fid.to_string() } else { f.name.clone() };
    let intro = format!(
        r#"
      <div class="dmx-intro">
        {}
        <h2>{}</h2>
        <div class="dmx-intro-id">{}</div>
        <p>{}</p>
      </div>"#,
        ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 64, ..Default::default() }),
        esc(&name),
        esc(fid),
        esc(&tv("dm.startOfHistory", &[("name", &name)]))
    );
    if rendered.is_empty() {
        return format!(r#"{intro}<div class="dmx-empty">{}</div>"#, esc(&t("dm.noMessages")));
    }
    let mut out = intro;
    let mut prev: Option<&Value> = None;
    let mut open = false;
    let close = |out: &mut String, open: &mut bool| {
        if *open {
            out.push_str("</div></div>");
            *open = false;
        }
    };
    for (m, html) in rendered {
        let ts = m["timestamp"].as_f64().unwrap_or(0.0);
        let same_day = prev.is_some_and(|p| day_start(p["timestamp"].as_f64().unwrap_or(0.0)) == day_start(ts));
        if prev.is_none() || !same_day {
            close(&mut out, &mut open);
            if ts > 0.0 {
                out.push_str(&format!(r#"<div class="dmx-day"><span>{}</span></div>"#, esc(&day_label(ts))));
            }
        }
        let cont = prev.is_some_and(|p| same_day && p["sender"] == m["sender"] && ts - p["timestamp"].as_f64().unwrap_or(0.0) < GROUP_GAP);
        let me = m["sender"] == "me";
        if !cont {
            close(&mut out, &mut open);
            let when = if ts > 0.0 { format!(r#"<time title="{} {}">{}</time>"#, esc(&day_label(ts)), esc(&format_time(ts, None)), esc(&format_time(ts, None))) } else { String::new() };
            let av = if me {
                String::new()
            } else {
                format!(
                    r#"<button type="button" class="dmx-av" data-dmx-profile="{}">{}</button>"#,
                    esc(fid),
                    ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &name, seed: Some(fid), size: 32, ..Default::default() })
                )
            };
            let nm = if me { String::new() } else { format!(r#"<button type="button" class="dmx-name" data-dmx-profile="{}">{}</button>"#, esc(fid), esc(&name)) };
            out.push_str(&format!(
                r#"
          <div class="dmx-group" data-sender="{}">
            {av}
            <div class="dmx-main">
              <div class="dmx-head">{nm}{when}</div>"#,
                if me { "me" } else { "them" }
            ));
            open = true;
        }
        let id = m["id"].as_str();
        let tools = id.map(|i| format!(r#"<div class="msg-tools"><button type="button" class="msg-tool" data-react-open="{}" title="{}">{REACT_SVG}</button></div>"#, esc(i), esc(&t("emoji.addReaction")))).unwrap_or_default();
        let media = match m["type"].as_str() {
            Some("image" | "video") => "is-media",
            Some("file") => "is-file",
            _ => "",
        };
        out.push_str(&format!(
            r#"<div class="dmx-msg dm-msg {} {media} {}" {}>{}{tools}<div class="dmx-content">{html}</div></div>"#,
            if me { "sent" } else { "recv" },
            if m["pending"].as_bool().unwrap_or(false) { "is-pending" } else { "" },
            id.map(|i| format!(r#"data-mid="{}""#, esc(i))).unwrap_or_default(),
            if cont && ts > 0.0 { format!(r#"<time class="dmx-hover-time">{}</time>"#, esc(&format_time(ts, None))) } else { String::new() }
        ));
        prev = Some(m);
    }
    close(&mut out, &mut open);
    out
}

pub fn bind() {
    if let Some(f) = dom::by_id("chat-filters") {
        dom::on_el(&f, "click", |e| {
            if let Some(c) = dom::closest(&e, "[data-cf]") {
                set_filter(&dom::data(&c, "cf").unwrap_or_default());
            }
        });
    }
    if let Some(list) = dom::by_id("dm-list") {
        dom::on_el(&list, "click", |e| {
            if let Some(sec) = dom::closest(&e, "[data-sec-toggle]") {
                let k = dom::data(&sec, "secToggle").unwrap_or_default();
                let all = ST.with(|s| {
                    let mut s = s.borrow_mut();
                    let cur = s.collapsed.get(&k).and_then(|v| v.as_bool()).unwrap_or(false);
                    s.collapsed.insert(k, json!(!cur));
                    s.collapsed.clone()
                });
                storage::set_json(COLLAPSE_KEY, &all);
                render_list();
                return;
            }
            if let Some(m) = dom::closest(&e, "[data-row-menu]") {
                e.stop_propagation();
                open_row_menu(&dom::data(&m, "rowMenu").unwrap_or_default(), m.into());
                return;
            }
            if let Some(c) = dom::closest(&e, "[data-close]") {
                e.stop_propagation();
                hide_chat(&dom::data(&c, "close").unwrap_or_default());
                return;
            }
            if let Some(g) = dom::closest(&e, "[data-gid]") {
                crate::shell::core::set_view("group", dom::data(&g, "gid").as_deref());
                return;
            }
            if let Some(r) = dom::closest(&e, "[data-fid]") {
                crate::dm::open_dm(&dom::data(&r, "fid").unwrap_or_default());
            }
        });
        dom::on_el(&list, "contextmenu", |e| {
            let Some(row) = dom::closest(&e, "[data-fid], [data-gid]") else { return };
            e.prevent_default();
            let key = match dom::data(&row, "gid") {
                Some(g) => format!("g:{g}"),
                None => format!("f:{}", dom::data(&row, "fid").unwrap_or_default()),
            };
            open_row_menu(&key, row.into());
        });
    }
    dom::on_click("dmh-who", |e| {
        if let (Some(fid), Some(a)) = (state::with(|s| s.active_dm.clone()), e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())) {
            let pop_anchor = Anchor::El(a);
            crate::shell::profile::show_friend(&fid, pop_anchor);
        }
    });
    dom::on_click("dmh-profile-toggle", |_| {
        storage::set(PANEL_KEY, if panel_open() { "0" } else { "1" });
        if let Some(fid) = state::with(|s| s.active_dm.clone()) {
            render_header(&fid);
        }
    });
    if let Some(m) = dom::by_id("dm-messages") {
        dom::on_el(&m, "click", |e| {
            let Some(who) = dom::closest(&e, "[data-dmx-profile]") else { return };
            let id = dom::data(&who, "dmxProfile").unwrap_or_default();
            if id == "self" {
                crate::shell::profile::show_self_panel(who.into());
            } else {
                crate::shell::profile::show_friend(&id, Anchor::El(who.into()));
            }
        });
    }
    if let Some(p) = dom::by_id("dm-profile-panel") {
        dom::on_el(&p, "click", |e| {
            if dom::closest(&e, "[data-pc-action=\"copy-id\"]").is_some() {
                if let Some(fid) = state::with(|s| s.active_dm.clone()) {
                    ui::copy_text(&fid);
                }
            }
        });
    }
    let refresh = |e: web_sys::Event| {
        let fid = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "fid"));
        render_list();
        let active = state::with(|s| s.active_dm.clone());
        if crate::shell::core::current_view() == "dm" {
            if let Some(a) = active.filter(|a| fid.as_ref().is_none_or(|f| f == a)) {
                render_header(&a);
            }
        }
    };
    dom::on_el(dom::document().as_ref(), "ts:presence", refresh);
    dom::on_el(dom::document().as_ref(), "ts:profile", refresh);
    dom::on_el(dom::window().as_ref(), "focus", |_| {
        if let Some(fid) = state::with(|s| s.active_dm.clone()) {
            if is_viewing(&fid) {
                clear_unread(&fid);
            }
        }
    });
}
