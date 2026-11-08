//! Group chat view: header with call area, grouped messages with reactions,
//! member panel, create/add-members popovers, incoming call ring
//! (port of js/ui/group-view.js).

use crate::i18n::{format_time, t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::space::groups as G;
use crate::{dom, state, storage, toast};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

const PANEL_KEY: &str = "teamsync_group_members_panel";
const GROUP_GAP: f64 = 7.0 * 60.0 * 1000.0;
const PHONE_SVG: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7A2 2 0 0 1 22 16.92z"/></svg>"#;
const REACT_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" y1="9" x2="9.01" y2="9"/><line x1="15" y1="9" x2="15.01" y2="9"/></svg>"#;
const TRASH_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6M14 11v6"/><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/></svg>"#;
const CROWN_SVG: &str = r##"<svg viewBox="0 0 24 24" width="14" height="14" fill="#f0b232" stroke="none"><path d="M2 7l5 5 5-8 5 8 5-5-2 12H4z"/></svg>"##;

thread_local! {
    static CURRENT: RefCell<Option<String>> = const { RefCell::new(None) };
    static RENDER_TOKEN: Cell<u32> = const { Cell::new(0) };
    static RING: RefCell<Option<(HtmlElement, i32)>> = const { RefCell::new(None) };
}

fn me() -> String {
    state::friend_id()
}

pub fn current() -> Option<String> {
    CURRENT.with(|c| c.borrow().clone())
}

fn avatar_for(gid: &str, fid: &str, size: u32, with_status: bool) -> String {
    let is_me = fid == me();
    let friend = state::with(|s| s.friends.get(fid).cloned());
    let src = if is_me { state::with(|s| s.my_avatar.clone()) } else { friend.as_ref().and_then(|f| f.avatar.clone()) };
    let name = G::display_name(gid, fid);
    let status = if !with_status {
        None
    } else if is_me {
        Some(crate::shell::status::effective())
    } else {
        friend.as_ref().map(|_| crate::shell::status::status_of(fid))
    };
    let prof = if is_me { Some(crate::shell::profile::mine()) } else { crate::shell::profile::profile_of(fid) }.unwrap_or_default();
    ui::avatar_html(&Avatar {
        src: src.as_deref(),
        name: &name,
        seed: Some(fid),
        size,
        status: status.as_deref(),
        frame: &prof.frame,
        color: Some(&prof.avatar_color),
        ..Default::default()
    })
}

pub fn stack_html(gid: &str, members: &[Value], size: u32) -> String {
    let me = me();
    let others: Vec<&Value> = members.iter().filter(|m| m["fid"] != me.as_str()).take(2).collect();
    if others.is_empty() {
        return format!(r#"<span class="grp-stack" style="--st:{size}px">{}</span>"#, avatar_for(gid, &me, size, false));
    }
    let duo = others.len() > 1;
    let inner: String = others.iter().map(|m| avatar_for(gid, m["fid"].as_str().unwrap_or(""), if duo { (size as f64 * 0.72).round() as u32 } else { size }, false)).collect();
    format!(r#"<span class="grp-stack {}" style="--st:{size}px">{inner}</span>"#, if duo { "is-duo" } else { "" })
}

pub fn is_viewing(gid: &str) -> bool {
    crate::shell::core::is_active()
        && crate::shell::core::current_view() == "group"
        && current().as_deref() == Some(gid)
        && dom::document().has_focus().unwrap_or(false)
}

fn render_header() {
    let Some(gid) = current() else { return };
    let Some(g) = G::get_entry(&gid) else { return };
    if let Some(who) = dom::by_id("grp-who") {
        who.set_inner_html(&format!(r#"{}<span class="dmh-name">{}</span>"#, stack_html(&gid, &g.members, 26), esc(&g.title)));
    }
    dom::set_text_id("grp-member-count", &g.members.len().to_string());
    if let Some(i) = dom::input("grp-input") {
        i.set_placeholder(&tv("groups.messageTo", &[("name", &g.title)]));
    }
    render_call_area();
}

fn render_call_area() {
    let Some(gid) = current() else { return };
    let Some(host) = dom::by_id("grp-call") else { return };
    let in_this = G::in_my_call(&gid);
    match G::active_call(&gid).filter(|c| !c.participants.is_empty()) {
        Some(call) => {
            let mut people: Vec<(&String, &f64)> = call.participants.iter().collect();
            people.sort_by(|a, b| a.1.total_cmp(b.1));
            let shown: String = people.iter().take(3).map(|(fid, _)| avatar_for(&gid, fid, 20, false)).collect();
            let more = if people.len() > 3 { format!(r#"<span class="grp-more">+{}</span>"#, people.len() - 3) } else { String::new() };
            let btn = if in_this {
                format!(r#"<button type="button" class="grp-call-btn is-leave" data-grp-call="leave">{}</button>"#, esc(&t("groups.leaveCall")))
            } else {
                format!(r#"<button type="button" class="grp-call-btn" data-grp-call="join">{}</button>"#, esc(&t("groups.join")))
            };
            host.set_inner_html(&format!(
                r#"
        <div class="grp-call-live" title="{}">
          <span class="grp-call-caller">{}</span>
          {}
          <span class="grp-call-people">{shown}{more}</span>
          {btn}
        </div>"#,
                esc(&tv("groups.callBy", &[("name", &G::display_name(&gid, &call.started_by))])),
                avatar_for(&gid, &call.started_by, 24, false),
                ui::since_html(call.started_at, "grp-call-timer"),
            ));
        }
        None => host.set_inner_html(&format!(
            r#"<button type="button" class="vh-icon-btn grp-start-call" data-grp-call="start" title="{}">{PHONE_SVG}</button>"#,
            esc(&t("groups.startCall"))
        )),
    }
}

fn system_line(gid: &str, e: &Value) -> String {
    let who = esc(&G::display_name(gid, e["author"].as_str().unwrap_or("")));
    let b = &e["body"];
    match e["type"].as_str().unwrap_or("") {
        "member.add" => tv("groups.sysAdded", &[("who", &who), ("target", &esc(b["name"].as_str().filter(|n| !n.is_empty()).or(b["fid"].as_str()).unwrap_or("")))]),
        "member.remove" => tv("groups.sysRemoved", &[("who", &who), ("target", &esc(&G::display_name(gid, b["fid"].as_str().unwrap_or(""))))]),
        "member.leave" => tv("groups.sysLeft", &[("who", &who)]),
        "rename" => tv("groups.sysRenamed", &[("who", &who), ("name", &esc(b["name"].as_str().unwrap_or("")))]),
        "call.start" => tv("groups.sysCall", &[("who", &who)]),
        _ => String::new(),
    }
}

fn reactions_html(target: &str, by_emoji: Option<&Vec<(String, HashSet<String>)>>) -> String {
    let Some(list) = by_emoji else { return String::new() };
    let me = me();
    let chips: String = list
        .iter()
        .filter(|(_, s)| !s.is_empty())
        .map(|(e, s)| {
            format!(
                r#"<button type="button" class="rx {}" data-grx="{}" data-mid="{}"><span class="rx-e">{}</span><span class="rx-n">{}</span></button>"#,
                if s.contains(&me) { "rx-mine" } else { "" },
                esc(e),
                esc(target),
                esc(e),
                s.len()
            )
        })
        .collect();
    if chips.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="rx-row">{chips}</div>"#)
    }
}

pub fn render_messages(force_bottom: bool) {
    let Some(gid) = current() else { return };
    let token = RENDER_TOKEN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    dom::spawn(async move {
        let events = G::load_events(&gid, 400).await;
        if RENDER_TOKEN.with(|t| t.get()) != token || current().as_deref() != Some(gid.as_str()) {
            return;
        }
        let Some(host) = dom::by_id("grp-messages") else { return };
        let Some(g) = G::get_entry(&gid) else { return };
        let near_bottom = host.scroll_height() - host.client_height() - host.scroll_top() < 80;
        // Deletions (own messages only) and reaction sets.
        let mut deleted = HashSet::new();
        let mut reactions: HashMap<String, Vec<(String, HashSet<String>)>> = HashMap::new();
        for e in &events {
            let b = &e["body"];
            match e["type"].as_str() {
                Some("msg.del") => {
                    let target = b["target"].as_str().unwrap_or("");
                    if events.iter().any(|x| x["id"] == target && x["author"] == e["author"]) {
                        deleted.insert(target.to_string());
                    }
                }
                Some("react") => {
                    let list = reactions.entry(b["target"].as_str().unwrap_or("").to_string()).or_default();
                    let em = b["e"].as_str().unwrap_or("").to_string();
                    let idx = match list.iter().position(|(x, _)| *x == em) {
                        Some(i) => i,
                        None => {
                            list.push((em, HashSet::new()));
                            list.len() - 1
                        }
                    };
                    let author = e["author"].as_str().unwrap_or("").to_string();
                    if b["op"] == "remove" {
                        list[idx].1.remove(&author);
                    } else {
                        list[idx].1.insert(author);
                    }
                }
                _ => {}
            }
        }
        let me = me();
        let mut out = format!(
            r#"
      <div class="dmx-intro">
        {}
        <h2>{}</h2>
        <p>{}</p>
      </div>"#,
            stack_html(&gid, &g.members, 80),
            esc(&g.title),
            esc(&t("groups.startOfHistory"))
        );
        let mut prev: Option<&Value> = None;
        let mut last_day = String::new();
        let mut open = false;
        let close = |out: &mut String, open: &mut bool| {
            if *open {
                out.push_str("</div></div>");
                *open = false;
            }
        };
        for e in &events {
            let ty = e["type"].as_str().unwrap_or("");
            if ty == "react" || ty == "msg.del" {
                continue;
            }
            let ts = e["ts"].as_f64().unwrap_or(0.0);
            let day = crate::shell::dm::day_label(ts);
            if day != last_day {
                close(&mut out, &mut open);
                let d = crate::js::call(js_sys::Date::new(&ts.into()).as_ref(), "toLocaleDateString", &[]).ok().and_then(|v| v.as_string()).unwrap_or_default();
                out.push_str(&format!(r#"<div class="dmx-day"><span>{}</span></div>"#, esc(&d)));
                last_day = day;
                prev = None;
            }
            if ty != "msg" {
                close(&mut out, &mut open);
                let line = system_line(&gid, e);
                if !line.is_empty() {
                    out.push_str(&format!(r#"<div class="grp-sys"><span>{line}</span><time>{}</time></div>"#, esc(&format_time(ts, None))));
                }
                prev = None;
                continue;
            }
            let id = e["id"].as_str().unwrap_or("");
            if deleted.contains(id) {
                continue;
            }
            let author = e["author"].as_str().unwrap_or("");
            let cont = prev.is_some_and(|p| p["author"] == author && ts - p["ts"].as_f64().unwrap_or(0.0) < GROUP_GAP);
            if !cont {
                close(&mut out, &mut open);
                out.push_str(&format!(
                    r#"
          <div class="dmx-group" data-sender="{}">
            <button type="button" class="dmx-av" data-grp-profile="{}">{}</button>
            <div class="dmx-main">
              <div class="dmx-head"><button type="button" class="dmx-name" data-grp-profile="{}">{}</button><time>{}</time></div>"#,
                    if author == me { "me" } else { "them" },
                    esc(author),
                    avatar_for(&gid, author, 40, false),
                    esc(author),
                    esc(&G::display_name(&gid, author)),
                    esc(&format_time(ts, None))
                ));
                open = true;
            }
            let text = e["body"]["text"].as_str().unwrap_or("");
            let body = if crate::shell::emoji::is_jumbo(text) { format!(r#"<span class="emoji-jumbo">{}</span>"#, esc(text)) } else { esc(text) };
            let del = if author == me {
                format!(r#"<button type="button" class="msg-tool" data-gdel="{}" title="{}">{TRASH_SVG}</button>"#, esc(id), esc(&t("groups.deleteMessage")))
            } else {
                String::new()
            };
            out.push_str(&format!(
                r#"<div class="dmx-msg" data-mid="{}">{}<div class="msg-tools"><button type="button" class="msg-tool" data-greact="{}" title="{}">{REACT_SVG}</button>{del}</div><div class="dmx-content">{body}{}{}</div></div>"#,
                esc(id),
                if cont { format!(r#"<time class="dmx-hover-time">{}</time>"#, esc(&format_time(ts, None))) } else { String::new() },
                esc(id),
                esc(&t("emoji.addReaction")),
                crate::space::server_view::invite_card_html(text),
                reactions_html(id, reactions.get(id))
            ));
            prev = Some(e);
        }
        close(&mut out, &mut open);
        host.set_inner_html(&out);
        if force_bottom || near_bottom {
            dom::scroll_to_bottom(&host);
        }
    });
}

fn panel_open() -> bool {
    storage::get(PANEL_KEY).as_deref() != Some("0")
}

fn render_members() {
    let Some(gid) = current() else { return };
    let (Some(panel), Some(g)) = (dom::by_id("grp-members-panel"), G::get_entry(&gid)) else { return };
    dom::class_id("view-group", "panel-open", panel_open());
    dom::class_id("grp-members-toggle", "active", panel_open());
    let me = me();
    let owner = g.owner.clone();
    let online_map = G::online_of(&gid);
    let mut members = g.members.clone();
    members.sort_by_key(|m| if m["fid"] == owner.as_str() { 0 } else { 1 });
    let rows: String = members
        .iter()
        .map(|m| {
            let fid = m["fid"].as_str().unwrap_or("");
            let online = fid == me || online_map.get(fid).is_some_and(|at| dom::now() - at < 45_000.0) || state::with(|s| s.friends.get(fid).is_some_and(|f| f.online));
            let crown = if fid == owner { format!(r#"<span class="grp-owner" title="{}">{CROWN_SVG}</span>"#, esc(&t("groups.owner"))) } else { String::new() };
            let kick = if owner == me && fid != me { format!(r#"<button type="button" class="grp-kick" data-kick="{}" title="{}">×</button>"#, esc(fid), esc(&t("groups.kick"))) } else { String::new() };
            format!(
                r#"
        <li class="grp-member {}" data-fid="{}">
          {}
          <span class="grp-member-name"><span class="grp-member-line">{}{crown}</span></span>
          {kick}
        </li>"#,
                if online { "" } else { "is-offline" },
                esc(fid),
                avatar_for(&gid, fid, 32, true),
                esc(&G::display_name(&gid, fid))
            )
        })
        .collect();
    let pending: String = G::pending_invites(&gid)
        .iter()
        .map(|fid| {
            let name = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.clone());
            format!(
                r#"<li class="grp-member is-pending">{}<span class="grp-member-name">{}<small>{}</small></span></li>"#,
                ui::avatar_html(&Avatar { name: &name, seed: Some(fid), size: 32, ..Default::default() }),
                esc(&name),
                esc(&t("groups.invitePending"))
            )
        })
        .collect();
    let add = if g.members.len() < G::MAX_MEMBERS { format!(r#"<button type="button" class="grp-panel-btn" data-grp-add>{}</button>"#, esc(&t("groups.addMembers"))) } else { String::new() };
    panel.set_inner_html(&format!(
        r#"
      <div class="grp-panel">
        <div class="grp-panel-head">{}</div>
        <ul class="grp-member-list">{rows}{pending}</ul>
        {add}
        <button type="button" class="grp-panel-btn is-danger" data-grp-leave>{}</button>
      </div>"#,
        esc(&tv("groups.membersCount", &[("n", &g.members.len())])),
        esc(&t("groups.leave"))
    ));
}

fn render_typing() {
    let Some(line) = dom::by_id("grp-typing") else { return };
    let txt = current().map(|g| crate::shell::typing::text(&format!("grp:{g}"))).unwrap_or_default();
    line.set_inner_html(&crate::shell::typing::line_html(&txt));
}

pub fn show(gid: &str) {
    if !G::exists(gid) {
        return;
    }
    let changed = current().as_deref() != Some(gid);
    CURRENT.with(|c| *c.borrow_mut() = Some(gid.to_string()));
    G::mark_read(gid);
    render_header();
    render_members();
    render_messages(true);
    render_typing();
    if changed {
        dom::set_timeout(30, || dom::focus_id("grp-input"));
    }
    crate::shell::dm::render_list();
}

fn friend_rows(filter: impl Fn(&str, &crate::state::Friend) -> bool) -> Vec<(String, crate::state::Friend)> {
    let mut v: Vec<(String, crate::state::Friend)> = state::with(|s| s.friends.iter().filter(|(k, f)| !f.name.is_empty() && !f.temporary && filter(k, f)).map(|(k, f)| (k.clone(), f.clone())).collect());
    v.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    v
}

/// "New group" popover (one friend + no name = plain DM).
pub fn open_create(anchor: Element) {
    open_create_with(anchor, Vec::new());
}

pub fn open_create_with(anchor: Element, preselect: Vec<String>) {
    let friends = friend_rows(|_, _| true);
    let max = G::MAX_MEMBERS - 1;
    let selected: std::rc::Rc<RefCell<HashSet<String>>> = std::rc::Rc::new(RefCell::new(preselect.into_iter().collect()));
    let html = format!(
        r#"<div class="grp-create">
      <div class="grp-create-title">{}</div>
      <div class="grp-create-count"></div>
      <input type="text" class="grp-create-search" placeholder="{}" />
      <div class="grp-create-list"></div>
      <input type="text" class="grp-create-name-input" maxlength="60" placeholder="{}" />
      <button type="button" class="btn-pri grp-create-go"></button></div>"#,
        esc(&t("groups.selectFriends")),
        esc(&t("groups.searchFriends")),
        esc(&t("groups.nameOptional"))
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "grp-create-pop", "bottom", None);
    let render = {
        let (pop, selected, friends) = (pop.clone(), selected.clone(), friends.clone());
        std::rc::Rc::new(move || {
            let q = dom::qs_in(&pop, ".grp-create-search").map(|e| dom::el_value(&e).to_lowercase()).unwrap_or_default();
            let sel = selected.borrow();
            let rows: String = friends
                .iter()
                .filter(|(fid, f)| q.is_empty() || f.name.to_lowercase().contains(&q) || fid.to_lowercase().contains(&q))
                .map(|(fid, f)| {
                    format!(
                        r#"
        <label class="grp-create-row">
          {}
          <span class="grp-create-name">{}</span>
          <input type="checkbox" data-fid="{}" {} />
        </label>"#,
                        ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&crate::shell::status::status_of(fid)), ..Default::default() }),
                        esc(&f.name),
                        esc(fid),
                        if sel.contains(fid) { "checked" } else { "" }
                    )
                })
                .collect();
            if let Some(list) = dom::qs_in(&pop, ".grp-create-list") {
                list.set_inner_html(if rows.is_empty() { "" } else { &rows });
                if rows.is_empty() {
                    list.set_inner_html(&format!(r#"<div class="grp-create-empty">{}</div>"#, esc(&t("groups.noFriends"))));
                }
            }
            if let Some(c) = dom::qs_in(&pop, ".grp-create-count") {
                dom::set_text(&c, &tv("groups.selectedCount", &[("n", &sel.len()), ("max", &max)]));
            }
            if let Some(b) = dom::qs_in(&pop, ".grp-create-go") {
                crate::js::set(b.as_ref(), "disabled", sel.is_empty());
                dom::set_text(&b, &t(if sel.len() == 1 { "groups.createDm" } else { "groups.create" }));
            }
        })
    };
    if let Some(s) = dom::qs_in(&pop, ".grp-create-search") {
        let r = render.clone();
        dom::on_el(&s, "input", move |_| r());
    }
    {
        let (r, sel) = (render.clone(), selected.clone());
        dom::on_el(&pop, "change", move |e| {
            let Some(cb) = dom::closest(&e, "input[type=checkbox][data-fid]").map(|c| c.unchecked_into::<HtmlInputElement>()) else { return };
            let fid = dom::data(&cb, "fid").unwrap_or_default();
            if cb.checked() && sel.borrow().len() >= max {
                cb.set_checked(false);
                return;
            }
            if cb.checked() {
                sel.borrow_mut().insert(fid);
            } else {
                sel.borrow_mut().remove(&fid);
            }
            r();
        });
    }
    if let Some(go) = dom::qs_in(&pop, ".grp-create-go") {
        let (pop2, sel, r) = (pop.clone(), selected.clone(), render.clone());
        dom::on_el(&go, "click", move |_| {
            let ids: Vec<String> = sel.borrow().iter().cloned().collect();
            if ids.is_empty() {
                return;
            }
            let name = dom::qs_in(&pop2, ".grp-create-name-input").map(|e| dom::el_value(&e)).unwrap_or_default();
            if ids.len() == 1 && name.trim().is_empty() {
                ui::close_popover();
                crate::dm::open_dm(&ids[0]);
                return;
            }
            if let Some(b) = dom::qs_in(&pop2, ".grp-create-go") {
                crate::js::set(b.as_ref(), "disabled", true);
                dom::set_text(&b, &t("groups.creating"));
            }
            let r = r.clone();
            dom::spawn(async move {
                match G::create_group(ids, &name).await {
                    Some((gid, pending)) => {
                        ui::close_popover();
                        if !pending.is_empty() {
                            toast::info(&tv("groups.pendingInvites", &[("n", &pending.len())]));
                        }
                        crate::shell::core::set_view("group", Some(&gid));
                    }
                    None => {
                        r();
                        toast::danger(&t("groups.createFailed"));
                    }
                }
            });
        });
    }
    render();
    let p3 = pop.clone();
    dom::set_timeout(30, move || {
        if let Some(s) = dom::qs_in(&p3, ".grp-create-search") {
            let _ = s.focus();
        }
    });
}

fn open_add_members(anchor: Element) {
    let Some(gid) = current() else { return };
    let Some(g) = G::get_entry(&gid) else { return };
    let mut in_group: HashSet<String> = g.members.iter().filter_map(|m| m["fid"].as_str().map(str::to_string)).collect();
    in_group.extend(G::pending_invites(&gid));
    let friends = friend_rows(|fid, _| !in_group.contains(fid));
    let rows: String = if friends.is_empty() {
        format!(r#"<div class="grp-create-empty">{}</div>"#, esc(&t("groups.noMoreFriends")))
    } else {
        friends
            .iter()
            .map(|(fid, f)| {
                format!(
                    r#"<label class="grp-create-row">{}<span class="grp-create-name">{}</span><input type="checkbox" data-fid="{}" /></label>"#,
                    ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, ..Default::default() }),
                    esc(&f.name),
                    esc(fid)
                )
            })
            .collect()
    };
    let html = format!(
        r#"<div class="grp-create"><div class="grp-create-title">{}</div><div class="grp-create-list">{rows}</div><button type="button" class="btn-pri grp-create-go">{}</button></div>"#,
        esc(&t("groups.addMembers")),
        esc(&t("groups.add"))
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "grp-create-pop", "left", None);
    if let Some(go) = dom::qs_in(&pop, ".grp-create-go") {
        let p2 = pop.clone();
        dom::on_el(&go, "click", move |_| {
            let ids: Vec<String> = dom::qsa_in(&p2, "input[type=checkbox]:checked").iter().filter_map(|c| dom::data(c, "fid")).collect();
            ui::close_popover();
            let gid = gid.clone();
            dom::spawn(async move {
                let mut pending = 0;
                for fid in ids {
                    if G::invite(&gid, &fid).await == "pending" {
                        pending += 1;
                    }
                }
                if pending > 0 {
                    toast::info(&tv("groups.pendingInvites", &[("n", &pending)]));
                }
                render_members();
            });
        });
    }
}

/// Incoming group call card (30 s, with ring tone).
pub fn ring(gid: &str) {
    let Some(call) = G::active_call(gid) else { return };
    if crate::shell::status::is_dnd() {
        return;
    }
    if let Some((el, t)) = RING.with(|r| r.borrow_mut().take()) {
        dom::clear_timeout(t);
        el.remove();
    }
    let el = dom::create_with("div", "grp-ring", "");
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_inner_html(&format!(
        r#"
      <div class="grp-ring-av">{}</div>
      <div class="grp-ring-copy">
        <strong>{}</strong>
        <span>{}</span>
      </div>
      <button type="button" class="grp-ring-btn is-join" data-ring="join" title="{}">{PHONE_SVG}</button>
      <button type="button" class="grp-ring-btn is-decline" data-ring="decline" title="{}">×</button>"#,
        avatar_for(gid, &call.started_by, 48, false),
        esc(&G::display_name(gid, &call.started_by)),
        esc(&tv("groups.ringing", &[("group", &G::group_title(gid))])),
        esc(&t("groups.join")),
        esc(&t("groups.decline"))
    ));
    let _ = dom::body().append_child(&el);
    crate::sounds::start_ring_loop("ring", 30_000.0);
    let e2 = el.clone();
    let timer = dom::set_timeout(30_000, move || {
        if RING.with(|r| r.borrow().as_ref().is_some_and(|(x, _)| *x == e2)) {
            RING.with(|r| r.borrow_mut().take());
            e2.remove();
            crate::sounds::stop_ring_loop();
        }
    });
    let (e3, gid) = (el.clone(), gid.to_string());
    dom::on_el(&el, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-ring]") else { return };
        dom::clear_timeout(timer);
        e3.remove();
        RING.with(|r| r.borrow_mut().take());
        crate::sounds::stop_ring_loop();
        if dom::data(&b, "ring").as_deref() == Some("join") {
            crate::shell::core::set_view("group", Some(&gid));
            let g = gid.clone();
            dom::spawn(async move { G::start_or_join_call(&g).await });
        }
    });
    RING.with(|r| *r.borrow_mut() = Some((el, timer)));
}

fn send() {
    let (Some(input), Some(gid)) = (dom::input("grp-input"), current()) else { return };
    let text = input.value();
    if text.trim().is_empty() {
        return;
    }
    input.set_value("");
    crate::shell::typing::local_sent(&format!("grp:{gid}"));
    dom::spawn(async move {
        if G::send_message(&gid, &text).await.is_some() {
            render_messages(true);
        } else {
            toast::danger(&t("groups.sendFailed"));
        }
    });
}

pub fn bind() {
    crate::shell::emoji::attach(dom::input("grp-input"));
    if let Some(i) = dom::input("grp-input") {
        dom::on_el(&i, "keypress", |e| {
            if dom::key_of(&e) == "Enter" {
                send();
            }
        });
        let i2 = i.clone();
        dom::on_el(&i, "input", move |_| {
            if let Some(g) = current().filter(|_| !i2.value().trim().is_empty()) {
                G::send_typing(&g);
            }
        });
    }
    dom::on_click("grp-send", |_| send());
    dom::on_click("grp-emoji-btn", |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) {
            crate::shell::emoji::open_picker(Anchor::El(a), "top", |emoji| {
                if let Some(i) = dom::input("grp-input") {
                    i.set_value(&format!("{}{emoji}", i.value()));
                    let _ = i.focus();
                }
            });
        }
    });
    dom::on_click("grp-members-toggle", |_| {
        storage::set(PANEL_KEY, if panel_open() { "0" } else { "1" });
        render_members();
    });
    dom::on_click("grp-who", |_| {
        let Some(gid) = current() else { return };
        dom::spawn(async move {
            if let Some(name) = crate::modals::prompt(&t("groups.rename"), &t("groups.renameDesc"), &G::group_title(&gid), &t("groups.untitled"), 60).await {
                if !name.trim().is_empty() {
                    G::rename(&gid, name.trim()).await;
                }
            }
        });
    });
    if let Some(c) = dom::by_id("grp-call") {
        dom::on_el(&c, "click", |e| {
            let (Some(b), Some(gid)) = (dom::closest(&e, "[data-grp-call]"), current()) else { return };
            if dom::data(&b, "grpCall").as_deref() == Some("leave") {
                crate::sounds::stop_ring_loop();
                G::leave_call(&gid);
            } else {
                if dom::data(&b, "grpCall").as_deref() == Some("start") {
                    crate::sounds::start_ring_loop("ringback", 9000.0);
                }
                dom::spawn(async move { G::start_or_join_call(&gid).await });
            }
        });
    }
    if let Some(m) = dom::by_id("grp-messages") {
        dom::on_el(&m, "click", |e| {
            let Some(gid) = current() else { return };
            if let Some(chip) = dom::closest(&e, "[data-grx]") {
                let mine = dom::has_class(&chip, "rx-mine");
                let (mid, em) = (dom::data(&chip, "mid").unwrap_or_default(), dom::data(&chip, "grx").unwrap_or_default());
                dom::spawn(async move { G::react(&gid, &mid, &em, mine).await });
                return;
            }
            if let Some(b) = dom::closest(&e, "[data-greact]") {
                let mid = dom::data(&b, "greact").unwrap_or_default();
                crate::shell::emoji::open_picker(Anchor::El(b.into()), "left", move |emoji| {
                    let (g, m) = (gid.clone(), mid.clone());
                    dom::spawn(async move { G::react(&g, &m, &emoji, false).await });
                });
                return;
            }
            if let Some(d) = dom::closest(&e, "[data-gdel]") {
                let target = dom::data(&d, "gdel").unwrap_or_default();
                dom::spawn(async move { G::delete_message(&gid, &target).await });
                return;
            }
            if let Some(w) = dom::closest(&e, "[data-grp-profile]") {
                let fid = dom::data(&w, "grpProfile").unwrap_or_default();
                if fid == me() {
                    crate::shell::profile::show_self_card(Anchor::El(w.into()));
                } else if state::is_friend(&fid) {
                    crate::shell::profile::show_friend(&fid, Anchor::El(w.into()));
                }
            }
        });
    }
    if let Some(p) = dom::by_id("grp-members-panel") {
        dom::on_el(&p, "click", |e| {
            let Some(gid) = current() else { return };
            if let Some(k) = dom::closest(&e, "[data-kick]") {
                let fid = dom::data(&k, "kick").unwrap_or_default();
                dom::spawn(async move {
                    let name = G::display_name(&gid, &fid);
                    if crate::modals::confirm(&t("groups.kick"), &tv("groups.kickConfirm", &[("name", &name)])).await {
                        G::kick(&gid, &fid).await;
                    }
                });
                return;
            }
            if let Some(a) = dom::closest(&e, "[data-grp-add]") {
                open_add_members(a.into());
                return;
            }
            if dom::closest(&e, "[data-grp-leave]").is_some() {
                dom::spawn(async move {
                    if crate::modals::confirm(&t("groups.leave"), &tv("groups.leaveConfirm", &[("group", &G::group_title(&gid))])).await {
                        CURRENT.with(|c| *c.borrow_mut() = None);
                        crate::shell::core::set_view("friends", None);
                        G::leave(&gid).await;
                    }
                });
            }
        });
    }
    let detail = |e: &web_sys::Event| e.dyn_ref::<web_sys::CustomEvent>().map(|c| c.detail()).unwrap_or(wasm_bindgen::JsValue::NULL);
    dom::on_el(dom::document().as_ref(), "ts:group", move |e| {
        let d = detail(&e);
        crate::shell::dm::render_list();
        crate::shell::friends::render_badges();
        let Some(cur) = current() else { return };
        let gid = crate::js::get_str(&d, "gid");
        if crate::js::get_bool(&d, "removed").unwrap_or(false) && gid.as_deref() == Some(cur.as_str()) {
            CURRENT.with(|c| *c.borrow_mut() = None);
            if crate::shell::core::current_view() == "group" {
                crate::shell::core::set_view("friends", None);
            }
            return;
        }
        if gid.as_ref().is_none_or(|g| *g == cur) && crate::shell::core::current_view() == "group" {
            if is_viewing(&cur) {
                G::mark_read(&cur);
            }
            render_header();
            render_members();
            let me = me();
            let by_me = crate::js::get_arr(&d, "added").iter().any(|r| crate::js::get_str(&r, "author").as_deref() == Some(me.as_str()));
            render_messages(by_me);
        }
    });
    dom::on_el(dom::document().as_ref(), "ts:group-call", move |e| {
        if crate::js::get_str(&detail(&e), "gid") == current() {
            render_call_area();
        }
        crate::shell::dm::render_list();
    });
    dom::on_el(dom::document().as_ref(), "ts:group-presence", move |e| {
        if crate::js::get_str(&detail(&e), "gid") == current() {
            render_members();
        }
    });
    dom::on_el(dom::window().as_ref(), "focus", |_| {
        if let Some(c) = current().filter(|c| is_viewing(c)) {
            G::mark_read(&c);
        }
    });
    crate::shell::typing::on_render("grp:", render_typing);
}
