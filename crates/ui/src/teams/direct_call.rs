//! One-to-one and meeting calls.
//!
//! Caller: starts a fresh room (`dc-…`, random password) and sends the
//! existing `server_invite_received` event. The extra fields (`call`, `cid`,
//! `title`) are ignored by old clients, which just show the usual invite, so
//! calls still work with older versions. Callee (new client): a ringing card
//! (accept / decline). Declining sends `call_decline`; the caller giving up
//! sends `call_cancel`. Nobody joining within 35 s ends the call.

use super::call_log::{self, Entry, Expect, PeerSeen};
use super::{friend, me};
use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Avatar};
use crate::{dom, sounds, state, storage, toast};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

const RING_MS: i32 = 35_000;

#[derive(Clone)]
pub struct Outgoing {
    pub cid: String,
    pub fids: Vec<String>,
    pub room_id: String,
    pub kind: String,
    pub title: String,
    pub answered: bool,
    timer: i32,
}

struct Incoming {
    cid: String,
    from_id: String,
    name: String,
    room_id: String,
    password: String,
    kind: String,
    title: String,
    el: HtmlElement,
    timer: i32,
}

thread_local! {
    static OUT: RefCell<Option<Outgoing>> = const { RefCell::new(None) };
    static INC: RefCell<Option<Incoming>> = const { RefCell::new(None) };
    static SEEN_PEER: Cell<bool> = const { Cell::new(false) };
    static EMPTY_SINCE: Cell<f64> = const { Cell::new(0.0) };
}

fn mqtt_ok() -> bool {
    state::global_mqtt().is_some_and(|c| c.connected())
}

fn publish_to(fid: &str, payload: Value) -> bool {
    let Some(c) = state::global_mqtt().filter(|c| c.connected()) else { return false };
    c.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), crate::mqtt::PubOpts::QOS1);
    true
}

fn changed() {
    dom::dispatch(dom::document().as_ref(), "ts:direct-call");
}

fn invite_fids(fids: &[String], kind: &str, cid: &str, title: &str) {
    let (name, room, pw) = state::with(|s| (s.my_name.clone(), s.room.clone(), s.password.clone()));
    for fid in fids {
        publish_to(fid, json!({ "type": "server_invite_received", "id": me(), "name": name, "roomId": room, "password": pw, "call": kind, "cid": cid, "title": title }));
    }
}

async fn start_room(room_id: &str, pw: &str, title: &str) -> bool {
    let ptt = storage::get("teamsync_ptt_enabled").as_deref() == Some("1");
    state::with_mut(|s| s.is_joining = false);
    crate::room::start_app(
        crate::room::StartOptions { room_id: room_id.into(), password: pw.into(), ptt, server_name: title.into(), joining: false, sfw: false, game_mode: false, relay: false },
        None,
    )
    .await
}

fn current_room() -> String {
    state::with(|s| s.room.clone())
}

/// Calls friends: `kind` is "direct" (1:1) or "meeting" (from the calendar).
pub async fn call_with(fids: Vec<String>, kind: &str, title: Option<String>) -> bool {
    let fids: Vec<String> = fids.into_iter().filter(|f| friend(f).is_some()).collect();
    if fids.is_empty() {
        return false;
    }
    if !current_room().is_empty() {
        // Already in a call: invite them to it instead of opening a new room.
        invite_to_current(&fids, kind, title.as_deref());
        crate::shell::core::set_view("call", None);
        return true;
    }
    if !mqtt_ok() {
        toast::warn(&t("call.connectionIssue"));
        return false;
    }
    let f0 = friend(&fids[0]).unwrap_or_default();
    if kind == "direct" && fids.len() == 1 && !f0.online {
        toast::warn(&tv("call.friendOffline", &[("name", &if f0.name.is_empty() { fids[0].clone() } else { f0.name.clone() })]));
    }
    let my = state::my_name();
    let title = title.filter(|t| !t.is_empty()).unwrap_or_else(|| if fids.len() == 1 { tv("call.withName", &[("a", &my), ("b", &f0.name)]) } else { format!("{my} · {}", fids.len() + 1) });
    let room_id = format!("dc-{}", crate::util::rand_hex(16));
    let pw = crate::util::rand_hex(24);
    let cid = crate::util::uuid();
    call_log::expect(Expect {
        room_id: room_id.clone(),
        kind: if kind == "meeting" { "room".into() } else { "direct".into() },
        dir: "out".into(),
        title: title.clone(),
        target: (fids.len() == 1).then(|| PeerSeen { fid: Some(fids[0].clone()), name: f0.name.clone() }),
    });
    OUT.with(|o| *o.borrow_mut() = Some(Outgoing { cid: cid.clone(), fids: fids.clone(), room_id: room_id.clone(), kind: kind.into(), title: title.clone(), answered: false, timer: 0 }));
    changed();
    let ok = start_room(&room_id, &pw, &title).await;
    if !ok || current_room() != room_id {
        OUT.with(|o| *o.borrow_mut() = None);
        changed();
        return false;
    }
    invite_fids(&fids, kind, &cid, &title);
    sounds::start_ring_loop("ringback", RING_MS as f64);
    let c2 = cid.clone();
    let timer = dom::set_timeout(RING_MS, move || no_answer(&c2));
    OUT.with(|o| {
        if let Some(o) = o.borrow_mut().as_mut() {
            o.timer = timer;
        }
    });
    true
}

pub fn call(fid: &str) {
    let fid = fid.to_string();
    dom::spawn(async move {
        call_with(vec![fid], "direct", None).await;
    });
}

/// "Meeting": opens a password-less room whose ID can be shared without
/// calling anyone (from the calendar it rings the invitees).
pub async fn meet(title: &str, fids: Vec<String>) -> bool {
    if !current_room().is_empty() {
        if !fids.is_empty() {
            invite_to_current(&fids, "meeting", Some(title));
        }
        crate::shell::core::set_view("call", None);
        return true;
    }
    if !mqtt_ok() {
        toast::warn(&t("call.connectionIssue"));
        return false;
    }
    let room_id = format!("ts-{}-{}-{}", crate::util::rand_hex(8), crate::util::rand_hex(4), crate::util::rand_hex(4));
    let name = if title.is_empty() { tv("meet.defaultTitle", &[("name", &state::my_name())]) } else { title.to_string() };
    call_log::expect(Expect { room_id: room_id.clone(), kind: "room".into(), dir: "out".into(), title: name.clone(), target: None });
    if !start_room(&room_id, "", &name).await || current_room() != room_id {
        return false;
    }
    let invitees: Vec<String> = fids.into_iter().filter(|f| friend(f).is_some()).collect();
    if !invitees.is_empty() {
        let cid = crate::util::uuid();
        invite_fids(&invitees, "meeting", &cid, &name);
        let c2 = cid.clone();
        // Nobody coming does not close a meeting; only the "Calling…" stage ends.
        let timer = dom::set_timeout(RING_MS, move || {
            let hit = OUT.with(|o| {
                let mut o = o.borrow_mut();
                match o.as_mut() {
                    Some(x) if x.cid == c2 && !x.answered => {
                        x.answered = true;
                        true
                    }
                    _ => false,
                }
            });
            if hit {
                sounds::stop_ring_loop();
                changed();
            }
        });
        OUT.with(|o| *o.borrow_mut() = Some(Outgoing { cid, fids: invitees, room_id, kind: "meeting".into(), title: name, answered: false, timer }));
        changed();
    }
    true
}

pub fn invite_to_current(fids: &[String], kind: &str, title: Option<&str>) {
    let room = current_room();
    if room.is_empty() {
        return;
    }
    let cid = OUT.with(|o| o.borrow().as_ref().filter(|x| x.room_id == room).map(|x| x.cid.clone())).unwrap_or_else(crate::util::uuid);
    let title = title.map(str::to_string).unwrap_or_else(|| state::with(|s| s.room_name.clone().unwrap_or_default()));
    invite_fids(fids, kind, &cid, &title);
    toast::ok(&t("toast.inviteSent"));
}

fn answered() {
    let timer = OUT.with(|o| {
        let mut o = o.borrow_mut();
        match o.as_mut() {
            Some(x) if !x.answered => {
                x.answered = true;
                Some(x.timer)
            }
            _ => None,
        }
    });
    if let Some(tm) = timer {
        dom::clear_timeout(tm);
        sounds::stop_ring_loop();
        changed();
    }
}

fn friend_name(fid: &str) -> String {
    friend(fid).map(|f| f.name).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.to_string())
}

fn end_if_alone() {
    if !current_room().is_empty() && state::with(|s| s.peers.is_empty()) {
        crate::room::disconnect_app();
    }
}

fn no_answer(cid: &str) {
    let Some(out) = OUT.with(|o| {
        let mut o = o.borrow_mut();
        if o.as_ref().is_some_and(|x| x.cid == cid && !x.answered) {
            o.take()
        } else {
            None
        }
    }) else {
        return;
    };
    sounds::stop_ring_loop();
    let names = out.fids.iter().map(|f| friend_name(f)).collect::<Vec<_>>().join(", ");
    for fid in &out.fids {
        publish_to(fid, json!({ "type": "call_cancel", "fromId": me(), "cid": out.cid }));
    }
    toast::warn(&tv("call.noAnswer", &[("name", &names)]));
    end_if_alone();
    changed();
}

/// We left: if nobody answered yet, silence the other side's ringer.
fn on_call_ended() {
    sounds::stop_ring_loop();
    let Some(out) = OUT.with(|o| o.borrow_mut().take()) else { return };
    dom::clear_timeout(out.timer);
    if !out.answered {
        for fid in &out.fids {
            publish_to(fid, json!({ "type": "call_cancel", "fromId": me(), "cid": out.cid }));
        }
    }
    changed();
}

const DECLINE_SVG: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67m-2.67-3.34a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91"/><line x1="23" y1="1" x2="1" y2="23"/></svg>"#;

/// `server_invite_received` carrying `call`: show the ringing card.
pub fn on_incoming(data: &Value) -> bool {
    let s = |k: &str| data[k].as_str().unwrap_or("").to_string();
    let from = s("id");
    let Some(f) = (!from.is_empty()).then(|| friend(&from)).flatten() else { return false };
    if !current_room().is_empty() && current_room() == s("roomId") {
        return true;
    }
    dismiss_incoming();
    let name = crate::volume::nickname(&from).or_else(|| (!f.name.is_empty()).then(|| f.name.clone())).or_else(|| (!s("name").is_empty()).then(|| s("name"))).unwrap_or_else(|| from.clone());
    let kind = s("call");
    let title = s("title");
    let sub = if kind == "meeting" && !title.is_empty() { title.clone() } else { t("call.incoming") };
    let el = dom::create_with("div", "dc-ring", "");
    dom::set_attr(&el, "role", "alertdialog");
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_inner_html(&format!(
        r#"
      <div class="dc-ring-av">{}</div>
      <div class="dc-ring-copy">
        <strong>{}</strong>
        <small>{}</small>
      </div>
      <div class="dc-ring-actions">
        <button type="button" class="dc-ring-btn is-decline" data-dc="decline" title="{d}" aria-label="{d}">{DECLINE_SVG}</button>
        <button type="button" class="dc-ring-btn is-accept" data-dc="accept" title="{a}" aria-label="{a}">{}</button>
      </div>"#,
        ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &name, seed: Some(&from), size: 56, ..Default::default() }),
        esc(&tv("call.incomingFrom", &[("name", &name)])),
        esc(&sub),
        super::PHONE.replace("width=\"18\" height=\"18\"", "width=\"20\" height=\"20\""),
        d = esc(&t("call.decline")),
        a = esc(&t("call.accept"))
    ));
    let _ = dom::body().append_child(&el);
    let cid = s("cid");
    let c2 = cid.clone();
    let timer = dom::set_timeout(RING_MS, move || missed(&c2));
    INC.with(|i| *i.borrow_mut() = Some(Incoming { cid, from_id: from, name: name.clone(), room_id: s("roomId"), password: s("password"), kind, title, el: el.clone(), timer }));
    if !crate::shell::status::is_dnd() {
        sounds::start_ring_loop("ring", RING_MS as f64);
    }
    toast::notify(&tv("call.incomingFrom", &[("name", &name)]), &sub);
    dom::on_el(&el, "click", |e| {
        let Some(b) = dom::closest(&e, "[data-dc]") else { return };
        if dom::data(&b, "dc").as_deref() == Some("accept") {
            accept();
        } else {
            decline();
        }
    });
    let e2 = el.clone();
    dom::raf(move || dom::add_class(&e2, "show"));
    true
}

fn dismiss_incoming() -> Option<Incoming> {
    let inc = INC.with(|i| i.borrow_mut().take())?;
    dom::clear_timeout(inc.timer);
    sounds::stop_ring_loop();
    dom::remove_class(&inc.el, "show");
    let el = inc.el.clone();
    dom::set_timeout(200, move || el.remove());
    Some(inc)
}

fn log_incoming(inc: &Incoming, dir: &str) {
    let now = dom::now();
    call_log::add(Entry {
        id: crate::util::uuid(),
        kind: if inc.kind == "meeting" { "room".into() } else { "direct".into() },
        dir: dir.into(),
        title: inc.title.clone(),
        room_id: inc.room_id.clone(),
        start: now,
        end: now,
        connected_at: 0.0,
        answered: None,
        peers: vec![PeerSeen { fid: Some(inc.from_id.clone()), name: inc.name.clone() }],
    });
}

fn accept() {
    let Some(inc) = dismiss_incoming() else { return };
    call_log::expect(Expect {
        room_id: inc.room_id.to_lowercase(),
        kind: if inc.kind == "meeting" { "room".into() } else { "direct".into() },
        dir: "in".into(),
        title: inc.title.clone(),
        target: Some(PeerSeen { fid: Some(inc.from_id.clone()), name: inc.name.clone() }),
    });
    crate::invites::accept(&inc.room_id, &inc.password);
}

fn decline() {
    let Some(inc) = dismiss_incoming() else { return };
    publish_to(&inc.from_id, json!({ "type": "call_decline", "fromId": me(), "cid": inc.cid }));
    log_incoming(&inc, "declined");
}

fn missed(cid: &str) {
    if !INC.with(|i| i.borrow().as_ref().is_some_and(|x| x.cid == cid)) {
        return;
    }
    if let Some(inc) = dismiss_incoming() {
        log_incoming(&inc, "missed");
    }
}

/// `call_decline` / `call_cancel` from the personal event channel.
pub fn on_event(data: &Value) {
    let from = data["fromId"].as_str().unwrap_or("").to_string();
    if from.is_empty() {
        return;
    }
    let cid = data["cid"].as_str().unwrap_or("").to_string();
    let ty = data["type"].as_str().unwrap_or("");
    if ty == "call_cancel" && INC.with(|i| i.borrow().as_ref().is_some_and(|x| x.cid == cid && x.from_id == from)) {
        missed(&cid);
        return;
    }
    if ty != "call_decline" {
        return;
    }
    let hit = OUT.with(|o| {
        let mut o = o.borrow_mut();
        let x = o.as_mut().filter(|x| x.cid == cid && x.fids.contains(&from))?;
        x.fids.retain(|f| *f != from);
        Some((x.fids.is_empty() && !x.answered, x.timer))
    });
    let Some((ended, timer)) = hit else { return };
    toast::warn(&tv("call.declined", &[("name", &friend_name(&from))]));
    if ended {
        dom::clear_timeout(timer);
        sounds::stop_ring_loop();
        OUT.with(|o| *o.borrow_mut() = None);
        end_if_alone();
    }
    changed();
}

/// The outgoing call while we are in its room.
pub fn outgoing() -> Option<Outgoing> {
    let room = current_room();
    OUT.with(|o| o.borrow().as_ref().filter(|x| x.room_id == room).cloned())
}

fn watch() {
    let room = current_room();
    let peers = state::peers();
    if OUT.with(|o| o.borrow().as_ref().is_some_and(|x| !x.answered && x.room_id == room)) && !peers.is_empty() {
        answered();
    }
    if room.is_empty() || !room.starts_with("dc-") {
        SEEN_PEER.with(|c| c.set(false));
        EMPTY_SINCE.with(|c| c.set(0.0));
        return;
    }
    // The room drops a vanished peer only after ~12 s of silence; in a 1:1
    // call treat failed/closed (or 6 s silent + disconnected) as gone now.
    let now = dom::now();
    let alive = peers
        .iter()
        .filter(|(_, p)| {
            let p = p.borrow();
            let ice = p.pc.as_ref().map(|pc| pc.ice_connection_state());
            use web_sys::RtcIceConnectionState as S;
            !matches!(ice, Some(S::Failed) | Some(S::Closed)) && !(ice == Some(S::Disconnected) && p.last_seen > 0.0 && now - p.last_seen > 6000.0)
        })
        .count();
    if alive > 0 {
        SEEN_PEER.with(|c| c.set(true));
        EMPTY_SINCE.with(|c| c.set(0.0));
        return;
    }
    if !SEEN_PEER.with(|c| c.get()) {
        return;
    }
    let since = EMPTY_SINCE.with(|c| c.get());
    if since == 0.0 {
        EMPTY_SINCE.with(|c| c.set(now));
        return;
    }
    if now - since > 4000.0 {
        SEEN_PEER.with(|c| c.set(false));
        EMPTY_SINCE.with(|c| c.set(0.0));
        crate::room::disconnect_app();
        toast::info(&t("call.ended"));
    }
}

pub fn init() {
    dom::set_interval(700, watch);
    dom::on_el(dom::document().as_ref(), "ts:call", |e| {
        let active = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_bool(&c.detail(), "active")).unwrap_or(false);
        if !active {
            on_call_ended();
        }
    });
    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        if dom::key_of(&e) == "Escape" && INC.with(|i| i.borrow().is_some()) {
            decline();
        }
    });
}
