//! Group chat view: header with call area, grouped messages with reactions,
//! member panel, create/add-members picker, incoming call ring
//! (port of js/ui/group-view.js).

use crate::i18n::{format_time, t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::space::groups as G;
use crate::{dom, state, storage, toast};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

const PANEL_KEY: &str = "teamsync_group_members_panel";
const GROUP_GAP: f64 = 7.0 * 60.0 * 1000.0;
const REACT_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" y1="9" x2="9.01" y2="9"/><line x1="15" y1="9" x2="15.01" y2="9"/></svg>"#;
const TRASH_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6M14 11v6"/><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/></svg>"#;
const CROWN_SVG: &str = r##"<svg viewBox="0 0 24 24" width="14" height="14" fill="#f0b232" stroke="none"><path d="M2 7l5 5 5-8 5 8 5-5-2 12H4z"/></svg>"##;

thread_local! {
    static CURRENT: RefCell<Option<String>> = const { RefCell::new(None) };
    static RENDER_TOKEN: Cell<u32> = const { Cell::new(0) };
    static RING: RefCell<Option<Ring>> = const { RefCell::new(None) };
    static PROFILE_ASKED: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
}

struct Ring {
    el: HtmlElement,
    gid: String,
    timer: i32,
    /// Kartın KENDİ zili (başka bir zile dokunulmaz).
    token: u32,
}

type Submit = Rc<dyn Fn(Vec<String>, String) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool>>>>;

fn me() -> String {
    state::friend_id()
}

pub fn current() -> Option<String> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Arkadaş olmayan üyenin çevrimiçi durumu grubun kalp atışlarından gelir.
fn group_online(gid: &str, fid: &str) -> bool {
    fid == me()
        || G::online_of(gid).get(fid).is_some_and(|at| dom::now() - at < 45_000.0)
        || state::with(|s| s.friends.get(fid).is_some_and(|f| f.online))
}

/// Üye profil kartı: arkadaş olmayan üye için ad grup kaydından gelir.
fn show_member_card(gid: &str, fid: &str, anchor: Element) {
    if fid == me() {
        crate::shell::profile::show_self_card(Anchor::El(anchor));
    } else if !fid.is_empty() {
        let status = if group_online(gid, fid) { "online" } else { "" };
        crate::shell::profile::show_member(fid, &G::display_name(gid, fid), status, Anchor::El(anchor));
    }
}

/// Arkadaş olmayan üyelerin profili P2P istenir; en çok 5 dk'da bir.
fn ask_profile(fid: &str) {
    let now = dom::now();
    let recent = PROFILE_ASKED.with(|p| {
        let mut p = p.borrow_mut();
        if now - p.get(fid).copied().unwrap_or(0.0) < 5.0 * 60_000.0 {
            return true;
        }
        p.insert(fid.to_string(), now);
        false
    });
    if !recent {
        let fid = fid.to_string();
        dom::set_timeout(200 + (js_sys::Math::random() * 800.0) as i32, move || crate::shell::profile::request(&fid, 0, false));
    }
}

fn avatar_for(gid: &str, fid: &str, size: u32, with_status: bool) -> String {
    let is_me = fid == me();
    let prof = if is_me { Some(crate::shell::profile::mine()) } else { crate::shell::profile::profile_of(fid) }.unwrap_or_default();
    // Arkadaş olmayan üye: avatar profil yanıtından gelir.
    let src = if is_me {
        state::with(|s| s.my_avatar.clone())
    } else {
        state::with(|s| s.friends.get(fid).and_then(|f| f.avatar.clone())).filter(|a| !a.is_empty()).or_else(|| Some(prof.avatar_url.clone()).filter(|a| !a.is_empty()))
    };
    let name = G::display_name(gid, fid);
    let status = if !with_status {
        None
    } else if is_me {
        Some(crate::shell::status::effective())
    } else {
        let known = Some(fid).filter(|f| state::is_friend(f)).map(crate::shell::status::status_of).filter(|s| s != "offline");
        Some(known.unwrap_or_else(|| if group_online(gid, fid) { "online" } else { "offline" }.to_string()))
    };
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
    let mine = if in_this { G::my_call(&gid) } else { None };
    let live = G::active_call(&gid).filter(|c| !c.participants.is_empty());
    // Odadayım ama henüz kimseye bağlanmadıysam işaret göndermiyorum.
    let has_mine = mine.is_some();
    let Some(call) = live.or_else(|| mine.map(|m| G::Call { participants: Default::default(), ..m })) else {
        host.set_inner_html(&format!(
            r#"
        <div class="grp-call-start">
          <button type="button" class="grp-call-btn grp-start-call" data-grp-call="meet" title="{}">{}<span>{}</span></button>
          <button type="button" class="grp-call-btn is-ghost grp-ring-all" data-grp-call="ringall" title="{}">{}<span>{}</span></button>
        </div>"#,
            esc(&t("groups.meetNowTitle")),
            ui::icon("video", 16),
            esc(&t("groups.meetNow")),
            esc(&t("groups.ringAllTitle")),
            ui::icon("phone", 16),
            esc(&t("groups.ringAll"))
        ));
        return;
    };
    let mut people: Vec<(&String, &f64)> = call.participants.iter().collect();
    people.sort_by(|a, b| a.1.total_cmp(b.1));
    let connecting = has_mine && !call.participants.contains_key(&me());
    let members = G::get_entry(&gid).map_or(0, |g| g.members.len());
    let shown: String = people.iter().take(3).map(|(fid, _)| avatar_for(&gid, fid, 20, false)).collect();
    let more = if people.len() > 3 { format!(r#"<span class="grp-more">+{}</span>"#, people.len() - 3) } else { String::new() };
    let actions = if in_this {
        let note = if connecting { format!(r#"<span class="grp-call-note">{}</span>"#, esc(&t("call.connecting"))) } else { String::new() };
        let again = if !connecting && people.len() < members {
            format!(
                r#"<button type="button" class="grp-call-btn is-ghost" data-grp-call="callring" title="{}">{}<span>{}</span></button>"#,
                esc(&t("groups.ringMissingTitle")),
                ui::icon("bell", 14),
                esc(&t("groups.ringMissing"))
            )
        } else {
            String::new()
        };
        format!(r#"{note}{again}<button type="button" class="grp-call-btn is-leave" data-grp-call="leave">{}</button>"#, esc(&t("groups.leaveCall")))
    } else {
        format!(r#"<button type="button" class="grp-call-btn" data-grp-call="join">{}</button>"#, esc(&t("groups.join")))
    };
    host.set_inner_html(&format!(
        r#"
        <div class="grp-call-live" title="{}">
          <span class="grp-call-caller">{}</span>
          {}
          <span class="grp-call-people">{shown}{more}</span>
          {actions}
        </div>"#,
        esc(&tv("groups.callBy", &[("name", &G::display_name(&gid, &call.started_by))])),
        avatar_for(&gid, &call.started_by, 24, false),
        ui::since_html(call.started_at, "grp-call-timer"),
    ));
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
    let requested = crate::shell::friends::outgoing_ids();
    let mut members = g.members.clone();
    members.sort_by_key(|m| if m["fid"] == owner.as_str() { 0 } else { 1 });
    let act = |attr: &str, fid: &str, icon: &str, label: &str, cls: &str| {
        let l = esc(&t(label));
        format!(r#"<button type="button" class="grp-m-act {cls}" {attr}="{}" title="{l}" aria-label="{l}">{}</button>"#, esc(fid), ui::icon(icon, 16))
    };
    let rows: String = members
        .iter()
        .map(|m| {
            let fid = m["fid"].as_str().unwrap_or("");
            let is_me = fid == me;
            let friend = state::is_friend(fid);
            let blocked = !is_me && crate::friends::is_blocked(fid);
            if !is_me && !friend {
                ask_profile(fid);
            }
            let hint = if g.unconfirmed.iter().any(|u| u == fid) {
                t("groups.inviteUnconfirmed")
            } else if blocked {
                t("friends.blockedTag")
            } else if !is_me && !friend {
                t("friends.notFriend")
            } else {
                String::new()
            };
            let mut acts = String::new();
            if !is_me && !friend && !blocked {
                if requested.iter().any(|r| r == fid) {
                    acts += &format!(r#"<span class="grp-m-state" title="{}">{}</span>"#, esc(&t("friends.requestPending")), ui::icon("clock", 14));
                } else {
                    acts += &act("data-grp-addfriend", fid, "userPlus", "profile.addFriend", "");
                }
                acts += &act("data-grp-block", fid, "ban", "friends.block", "is-danger");
            }
            if owner == me && !is_me {
                acts += &act("data-kick", fid, "userMinus", "groups.kick", "is-danger");
            }
            let crown = if fid == owner { format!(r#"<span class="grp-owner" title="{}">{CROWN_SVG}</span>"#, esc(&t("groups.owner"))) } else { String::new() };
            format!(
                r#"
        <li class="grp-member {} {}" data-fid="{}">
          <button type="button" class="grp-member-main" data-grp-profile="{}">
            {}
            <span class="grp-member-name"><span class="grp-member-line"><span class="grp-member-text">{}</span>{crown}</span>{}</span>
          </button>
          {}
        </li>"#,
                if group_online(&gid, fid) { "" } else { "is-offline" },
                if !is_me && !friend { "is-nonfriend" } else { "" },
                esc(fid),
                esc(fid),
                avatar_for(&gid, fid, 32, true),
                esc(&G::display_name(&gid, fid)),
                if hint.is_empty() { String::new() } else { format!("<small>{}</small>", esc(&hint)) },
                if acts.is_empty() { String::new() } else { format!(r#"<span class="grp-m-acts">{acts}</span>"#) }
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
    let full = G::seats_used(&gid) >= G::MAX_MEMBERS;
    let cap = esc(&tv("groups.capReached", &[("max", &G::MAX_MEMBERS)]));
    panel.set_inner_html(&format!(
        r#"
      <div class="grp-panel">
        <div class="grp-panel-head">{}</div>
        <ul class="grp-member-list">{rows}{pending}</ul>
        <div class="grp-panel-actions">
          <button type="button" class="grp-panel-btn is-pri" data-grp-add {}>{}<span>{}</span></button>
          {}
        </div>
        <div class="grp-panel-danger">
          <button type="button" class="grp-panel-btn is-danger" data-grp-leave>{}<span>{}</span></button>
        </div>
      </div>"#,
        esc(&tv("groups.membersCount", &[("n", &g.members.len())])),
        if full { format!(r#"disabled title="{cap}""#) } else { String::new() },
        ui::icon("userPlus", 16),
        esc(&t("groups.addMembers")),
        if full { format!(r#"<p class="grp-panel-note">{cap}</p>"#) } else { String::new() },
        ui::icon("logOut", 16),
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

// ---------- kişi seçici (grup oluştur + gruba ekle) ----------

struct Candidate {
    fid: String,
    name: String,
    avatar: Option<String>,
    status: String,
}

/// Engellenenler aday değildir; sessize alınmış arkadaşlar eklenebilir.
fn friend_candidates(exclude: &HashSet<String>) -> Vec<Candidate> {
    let friends: Vec<(String, crate::state::Friend)> =
        state::with(|s| s.friends.iter().filter(|(k, f)| !f.name.is_empty() && !f.temporary && !exclude.contains(*k)).map(|(k, f)| (k.clone(), f.clone())).collect());
    let mut v: Vec<Candidate> = friends
        .into_iter()
        .filter(|(fid, _)| !crate::friends::is_blocked(fid))
        .map(|(fid, f)| Candidate { status: crate::shell::status::status_of(&fid), fid, name: f.name, avatar: f.avatar })
        .collect();
    v.sort_by_cached_key(|c| (c.status == "offline", c.name.to_lowercase()));
    v
}

fn has_real_friend(allow_blocked: bool) -> bool {
    let ids: Vec<String> = state::with(|s| s.friends.iter().filter(|(_, f)| !f.name.is_empty() && !f.temporary).map(|(k, _)| k.clone()).collect());
    ids.iter().any(|fid| allow_blocked || !crate::friends::is_blocked(fid))
}

struct Picker {
    create: bool,
    placement: &'static str,
    candidates: Vec<Candidate>,
    preselect: Vec<String>,
    max: usize,
    empty_key: &'static str,
    /// `false`: işlem olmadı, pencere açık kalır.
    submit: Submit,
}

fn focus_in(root: &HtmlElement, sels: &'static [&'static str]) {
    let root = root.clone();
    dom::set_timeout(30, move || {
        if let Some(el) = sels.iter().find_map(|s| dom::qs_in(&root, s)) {
            let _ = el.focus();
        }
    });
}

fn open_picker(anchor: Element, p: Picker) {
    let title = esc(&t(if p.create { "groups.createTitle" } else { "groups.addTitle" }));
    let head = format!(
        r#"<div class="grp-pick-head"><div class="grp-pick-title">{title}</div><p class="grp-pick-help">{}</p></div>"#,
        esc(&t(if p.create { "groups.createHelp" } else { "groups.addHelp" }))
    );
    let mode = if p.create { "create" } else { "add" };
    let cap_reached = tv("groups.capReached", &[("max", &G::MAX_MEMBERS)]);
    if p.candidates.is_empty() || p.max == 0 {
        let full = p.max == 0 && !p.candidates.is_empty();
        let go = if full {
            String::new()
        } else {
            format!(r#"<button type="button" class="btn-sec grp-pick-goadd" data-pick="goadd">{}<span>{}</span></button>"#, ui::icon("userPlus", 16), esc(&t("groups.goAddFriend")))
        };
        let html = format!(
            r#"<div class="grp-pick" data-mode="{mode}">{head}
        <div class="grp-pick-empty">
          <span class="grp-pick-empty-ico">{}</span>
          <p>{}</p>
          {go}
        </div></div>"#,
            ui::icon(if full { "users" } else { "userPlus" }, 28),
            esc(&if full { cap_reached } else { t(p.empty_key) })
        );
        let pop = ui::popover(&html, Anchor::El(anchor), "grp-pick-pop", p.placement, None);
        if let Some(b) = dom::qs_in(&pop, "[data-pick=\"goadd\"]") {
            dom::on_el(&b, "click", |_| {
                ui::close_popover();
                crate::shell::core::set_view("friends", None);
                crate::shell::friends::set_tab("add");
            });
        }
        focus_in(&pop, &["[data-pick=\"goadd\"]"]);
        return;
    }
    let rows: String = p
        .candidates
        .iter()
        .map(|c| {
            format!(
                r#"
          <label class="grp-pick-row" data-fid="{}" data-q="{}">
            <input type="checkbox" class="grp-pick-cb" data-fid="{}" />
            {}
            <span class="grp-pick-copy"><span class="grp-pick-name">{}</span><small class="grp-pick-st s-{}">{}</small></span>
            <span class="grp-pick-box" aria-hidden="true">{}</span>
          </label>"#,
                esc(&c.fid),
                esc(&format!("{} {}", c.name, c.fid).to_lowercase()),
                esc(&c.fid),
                ui::avatar_html(&Avatar { src: c.avatar.as_deref(), name: &c.name, seed: Some(&c.fid), size: 32, status: Some(&c.status), ..Default::default() }),
                esc(&c.name),
                esc(&c.status),
                esc(&ui::status_label(&c.status)),
                ui::icon("check", 14)
            )
        })
        .collect();
    let find = esc(&t("groups.searchFriends"));
    let search = if p.candidates.len() > 6 {
        format!(r#"<label class="grp-pick-search">{}<input type="text" class="grp-pick-q" autocomplete="off" placeholder="{find}" aria-label="{find}" /></label>"#, ui::icon("search", 16))
    } else {
        String::new()
    };
    let name_label = esc(&t("groups.nameOptional"));
    let name_input = if p.create { format!(r#"<input type="text" class="grp-pick-name-input" maxlength="60" placeholder="{name_label}" aria-label="{name_label}" />"#) } else { String::new() };
    let html = format!(
        r#"<div class="grp-pick" data-mode="{mode}">{head}
      {search}
      <div class="grp-pick-list" role="group" aria-label="{title}">
        {rows}
        <div class="grp-pick-nomatch hidden">{}</div>
      </div>
      {name_input}
      <div class="grp-pick-cap" aria-live="polite"></div>
      <div class="grp-pick-foot">
        <span class="grp-pick-count" aria-live="polite"></span>
        <button type="button" class="btn-pri grp-pick-go" disabled></button>
      </div></div>"#,
        esc(&t("groups.noMatch"))
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "grp-pick-pop", p.placement, None);
    let (max, create, total) = (p.max, p.create, p.candidates.len());
    let chosen: Vec<String> = p.preselect.into_iter().filter(|fid| p.candidates.iter().any(|c| c.fid == *fid)).take(max).collect();
    let selected = Rc::new(RefCell::new(chosen));
    let busy = Rc::new(Cell::new(false));
    let name_of = {
        let pop = pop.clone();
        move || dom::qs_in(&pop, ".grp-pick-name-input").map(|e| dom::el_value(&e).trim().to_string()).unwrap_or_default()
    };
    let sync = {
        let (pop, selected, busy, name_of) = (pop.clone(), selected.clone(), busy.clone(), name_of.clone());
        Rc::new(move || {
            let sel = selected.borrow().clone();
            let n = sel.len();
            for cb in dom::qsa_in(&pop, ".grp-pick-cb") {
                let cb: HtmlInputElement = cb.unchecked_into();
                let on = dom::data(&cb, "fid").is_some_and(|f| sel.contains(&f));
                cb.set_checked(on);
                cb.set_disabled(!on && n >= max);
                if let Some(row) = dom::closest_el(&cb, ".grp-pick-row") {
                    dom::toggle_class(&row, "is-on", on);
                    dom::toggle_class(&row, "is-locked", !on && n >= max);
                }
            }
            if let Some(c) = dom::qs_in(&pop, ".grp-pick-count") {
                dom::set_text(&c, &if n > 0 { tv("groups.pickedCount", &[("n", &n)]) } else { t("groups.pickedNone") });
            }
            if let Some(c) = dom::qs_in(&pop, ".grp-pick-cap") {
                let left = max.saturating_sub(n);
                let text = if left == 0 {
                    tv("groups.capReached", &[("max", &G::MAX_MEMBERS)])
                } else if max < total {
                    tv("groups.capLeft", &[("n", &left), ("max", &G::MAX_MEMBERS)])
                } else {
                    String::new()
                };
                dom::set_text(&c, &text);
                dom::toggle_class(&c, "is-full", left == 0);
            }
            if let Some(b) = dom::qs_in(&pop, ".grp-pick-go") {
                crate::js::set(b.as_ref(), "disabled", busy.get() || n == 0);
                let label = if busy.get() {
                    t(if create { "groups.creating" } else { "groups.adding" })
                } else if create {
                    t(if n == 1 && name_of().is_empty() { "groups.createDm" } else { "groups.create" })
                } else if n > 1 {
                    tv("groups.addN", &[("n", &n)])
                } else {
                    t("groups.add")
                };
                dom::set_text(&b, &label);
            }
        })
    };
    let submit = {
        let (selected, busy, sync, run) = (selected.clone(), busy.clone(), sync.clone(), p.submit);
        Rc::new(move || {
            let ids = selected.borrow().clone();
            if ids.is_empty() || busy.replace(true) {
                return;
            }
            sync();
            let (busy, sync, job) = (busy.clone(), sync.clone(), run(ids, name_of()));
            dom::spawn(async move {
                if !job.await {
                    busy.set(false);
                    sync();
                }
            });
        })
    };
    {
        let (sel, sync) = (selected, sync.clone());
        dom::on_el(&pop, "change", move |e| {
            let Some(cb) = dom::closest(&e, ".grp-pick-cb").map(|c| c.unchecked_into::<HtmlInputElement>()) else { return };
            let fid = dom::data(&cb, "fid").unwrap_or_default();
            {
                let mut s = sel.borrow_mut();
                s.retain(|f| *f != fid);
                if cb.checked() && s.len() < max {
                    s.push(fid);
                }
            }
            sync();
        });
    }
    if let Some(q) = dom::qs_in(&pop, ".grp-pick-q") {
        let pop = pop.clone();
        dom::on_el(&q.clone(), "input", move |_| {
            let v = dom::el_value(&q).trim().to_lowercase();
            let mut shown = 0;
            for row in dom::qsa_in(&pop, ".grp-pick-row") {
                let hit = v.is_empty() || dom::data(&row, "q").is_some_and(|q| q.contains(&v));
                dom::toggle_class(&row, "hidden", !hit);
                shown += usize::from(hit);
            }
            if let Some(m) = dom::qs_in(&pop, ".grp-pick-nomatch") {
                dom::toggle_class(&m, "hidden", shown > 0);
            }
        });
    }
    if let Some(i) = dom::qs_in(&pop, ".grp-pick-name-input") {
        let sync = sync.clone();
        dom::on_el(&i, "input", move |_| sync());
    }
    if let Some(go) = dom::qs_in(&pop, ".grp-pick-go") {
        let submit = submit.clone();
        dom::on_el(&go, "click", move |_| submit());
    }
    {
        let p2 = pop.clone();
        dom::on_el(&pop, "keydown", move |e| {
            let key = dom::key_of(&e);
            if key == "Enter" {
                dom::prevent(&e);
                submit();
                return;
            }
            if key != "ArrowDown" && key != "ArrowUp" {
                return;
            }
            let boxes = dom::qsa_in(&p2, ".grp-pick-row:not(.hidden) .grp-pick-cb");
            if boxes.is_empty() {
                return;
            }
            dom::prevent(&e);
            let active = dom::active_element();
            let at = boxes.iter().position(|b| active.as_ref().is_some_and(|a| a.is_same_node(Some(b))));
            let next = match (key.as_str(), at) {
                ("ArrowDown", None) => Some(0),
                ("ArrowDown", Some(i)) => Some((i + 1).min(boxes.len() - 1)),
                (_, None | Some(0)) => None,
                (_, Some(i)) => Some(i - 1),
            };
            let target = match next {
                Some(i) => boxes.get(i).cloned(),
                None => dom::qs_in(&p2, ".grp-pick-q").or_else(|| boxes.first().cloned()),
            };
            if let Some(el) = target {
                let _ = el.focus();
            }
        });
    }
    sync();
    focus_in(&pop, &[".grp-pick-q", ".grp-pick-cb"]);
}

/// "New group" popover (one friend + no name = plain DM).
pub fn open_create(anchor: Element) {
    open_create_with(anchor, Vec::new());
}

pub fn open_create_with(anchor: Element, preselect: Vec<String>) {
    let submit: Submit = Rc::new(|ids, name| {
        Box::pin(async move {
            if ids.len() == 1 && name.is_empty() {
                ui::close_popover();
                crate::dm::open_dm(&ids[0]);
                return true;
            }
            let Some((gid, pending)) = G::create_group(ids, &name).await else {
                toast::danger(&t("groups.createFailed"));
                return false;
            };
            ui::close_popover();
            if !pending.is_empty() {
                toast::info(&tv("groups.pendingInvites", &[("n", &pending.len())]));
            }
            crate::shell::core::set_view("group", Some(&gid));
            true
        })
    });
    open_picker(
        anchor,
        Picker {
            create: true,
            placement: "bottom",
            candidates: friend_candidates(&HashSet::new()),
            preselect,
            max: G::MAX_MEMBERS - 1,
            empty_key: if has_real_friend(true) { "groups.emptyNoFriends" } else { "groups.noFriends" },
            submit,
        },
    );
}

pub fn open_add_members(anchor: Element) {
    let Some(gid) = current() else { return };
    let Some(g) = G::get_entry(&gid) else { return };
    let mut in_group: HashSet<String> = g.members.iter().filter_map(|m| m["fid"].as_str().map(str::to_string)).collect();
    in_group.extend(G::pending_invites(&gid));
    let max = G::MAX_MEMBERS.saturating_sub(G::seats_used(&gid));
    let submit: Submit = Rc::new(move |ids, _| {
        let gid = gid.clone();
        Box::pin(async move {
            let (mut added, mut later) = (Vec::new(), Vec::new());
            for fid in ids {
                let res = G::invite(&gid, &fid).await;
                let name = G::display_name(&gid, &fid);
                let online = state::with(|s| s.friends.get(&fid).is_some_and(|f| f.online));
                if res == "pending" || (res == "sent" && !online) {
                    later.push(name);
                } else if res == "sent" {
                    added.push(name);
                }
            }
            ui::close_popover();
            if !added.is_empty() {
                toast::ok(&tv("groups.addedToast", &[("names", &added.join(", "))]));
            }
            if !later.is_empty() {
                toast::info(&tv("groups.addedPendingToast", &[("names", &later.join(", "))]));
            }
            if current().as_deref() == Some(gid.as_str()) {
                render_members();
            }
            true
        })
    });
    open_picker(
        anchor,
        Picker {
            create: false,
            placement: "left",
            candidates: friend_candidates(&in_group),
            preselect: Vec::new(),
            max,
            empty_key: if has_real_friend(false) { "groups.emptyAllIn" } else { "groups.emptyNoFriends" },
            submit,
        },
    );
}

fn close_ring() {
    if let Some(r) = RING.with(|r| r.borrow_mut().take()) {
        dom::clear_timeout(r.timer);
        r.el.remove();
        crate::sounds::stop_ring_loop(Some(r.token));
    }
}

/// Bu grubun zil kartını kapatır (ör. hesabım öbür cihazda aramaya katıldı).
pub fn dismiss_ring(gid: &str) {
    if RING.with(|r| r.borrow().as_ref().is_some_and(|r| r.gid == gid)) {
        close_ring();
    }
}

/// Incoming group call card (30 s, with its own ring tone). `by`: "Herkesi
/// çağır" diyen kişi (yoksa aramayı başlatan gösterilir).
pub fn ring(gid: &str, by: Option<&str>) {
    let Some(call) = G::active_call(gid) else { return };
    if crate::shell::status::is_dnd() || G::my_call(gid).is_some() {
        return;
    }
    // Engellenen kişinin araması çalmaz (başlıkta "Katıl" yine görünür).
    if crate::friends::is_blocked(&call.started_by) || by.is_some_and(crate::friends::is_blocked) {
        return;
    }
    // Aynı grubun kartı zaten çalıyorsa yeniden başlatma.
    if by.is_none() && RING.with(|r| r.borrow().as_ref().is_some_and(|r| r.gid == gid && r.el.is_connected())) {
        return;
    }
    close_ring();
    let who = by.unwrap_or(&call.started_by);
    let el = dom::create_with("div", "grp-ring", "");
    dom::set_attr(&el, "data-i18n-ignore", "");
    dom::set_attr(&el, "data-gid", gid);
    let (join, decline) = (esc(&t("groups.join")), esc(&t("groups.decline")));
    el.set_inner_html(&format!(
        r#"
      <div class="grp-ring-av">{}</div>
      <div class="grp-ring-copy">
        <strong>{}</strong>
        <span>{}</span>
      </div>
      <button type="button" class="grp-ring-btn is-join" data-ring="join" title="{join}" aria-label="{join}">{}</button>
      <button type="button" class="grp-ring-btn is-decline" data-ring="decline" title="{decline}" aria-label="{decline}">{}</button>"#,
        avatar_for(gid, who, 48, false),
        esc(&G::display_name(gid, who)),
        esc(&tv("groups.ringing", &[("group", &G::group_title(gid))])),
        ui::icon("phone", 20),
        ui::icon("x", 20)
    ));
    let _ = dom::body().append_child(&el);
    let token = crate::sounds::start_ring_loop("ring", 30_000.0);
    if !dom::document().has_focus().unwrap_or(true) {
        crate::toast::notify(&G::display_name(gid, who), &tv("groups.ringing", &[("group", &G::group_title(gid))]));
    }
    let is_mine = move || RING.with(|r| r.borrow().as_ref().is_some_and(|r| r.token == token));
    let timer = dom::set_timeout(30_000, move || {
        if is_mine() {
            close_ring();
        }
    });
    let g = gid.to_string();
    dom::on_el(&el, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-ring]") else { return };
        if is_mine() {
            close_ring();
        }
        if dom::data(&b, "ring").as_deref() == Some("join") {
            crate::shell::core::set_view("group", Some(&g));
            let g = g.clone();
            // Arama bu arada bittiyse sessiz başlar: kimse yeniden çaldırılmaz.
            dom::spawn(async move {
                G::start_or_join_call(&g, false).await;
            });
        }
    });
    RING.with(|r| *r.borrow_mut() = Some(Ring { el, gid: gid.to_string(), timer, token }));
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
            match dom::data(&b, "grpCall").unwrap_or_default().as_str() {
                "leave" => {
                    crate::sounds::stop_ring_loop(None);
                    G::leave_call(&gid);
                }
                "callring" => match G::ring_missing(&gid) {
                    "sent" => toast::ok(&t("groups.ringSent")),
                    "wait" => toast::info(&t("groups.ringWait")),
                    _ => {}
                },
                act => {
                    // "Herkesi ara": kısa süre çalma sesi; "Toplantı başlat" sessiz.
                    let all = act == "ringall";
                    if all {
                        crate::sounds::start_ring_loop("ringback", 9000.0);
                    }
                    dom::spawn(async move {
                        G::start_or_join_call(&gid, all).await;
                    });
                }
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
                show_member_card(&gid, &fid, w.into());
            }
        });
    }
    if let Some(p) = dom::by_id("grp-members-panel") {
        dom::on_el(&p, "click", |e| {
            let Some(gid) = current() else { return };
            if let Some(b) = dom::closest(&e, "[data-grp-addfriend]") {
                let fid = dom::data(&b, "grpAddfriend").unwrap_or_default();
                crate::js::set(b.as_ref(), "disabled", true);
                dom::spawn(async move {
                    crate::presence::send_friend_request_to(&fid, false).await;
                    render_members();
                });
                return;
            }
            if let Some(b) = dom::closest(&e, "[data-grp-block]") {
                let fid = dom::data(&b, "grpBlock").unwrap_or_default();
                dom::spawn(async move {
                    crate::shell::friends::confirm_block(&fid, &G::display_name(&gid, &fid)).await;
                    render_members();
                });
                return;
            }
            if let Some(w) = dom::closest(&e, "[data-grp-profile]") {
                show_member_card(&gid, &dom::data(&w, "grpProfile").unwrap_or_default(), w.into());
                return;
            }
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
    // Arkadaş olmayan üyenin profili geldi / engel listesi değişti.
    dom::on_el(dom::document().as_ref(), "ts:profile", move |e| {
        let (Some(fid), Some(g)) = (crate::js::get_str(&detail(&e), "fid"), current().and_then(|c| G::get_entry(&c))) else { return };
        if g.members.iter().any(|m| m["fid"] == fid.as_str()) {
            render_members();
        }
    });
    dom::on_el(dom::document().as_ref(), "ts:blocklist", |_| render_members());
    // Aramaya başka yoldan katılındıysa zil kartı çalmaya devam etmesin.
    dom::on_el(dom::document().as_ref(), "ts:call", move |e| {
        if crate::js::get_bool(&detail(&e), "active").unwrap_or(false) {
            close_ring();
        }
    });
    dom::on_el(dom::window().as_ref(), "focus", |_| {
        if let Some(c) = current().filter(|c| is_viewing(c)) {
            G::mark_read(&c);
        }
    });
    crate::shell::typing::on_render("grp:", render_typing);
}
