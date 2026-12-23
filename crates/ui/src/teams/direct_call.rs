//! One-to-one and meeting calls.
//!
//! Caller: starts a fresh room (`dc-…`, random password) and sends the
//! existing `server_invite_received` event. The extra fields (`call`, `cid`,
//! `title`) are ignored by old clients, which just show the usual invite, so
//! calls still work with older versions. Callee (new client): a ringing card
//! (accept / decline). Nobody joining within 35 s ends the call.
//!
//! Events on the personal topic, all carrying `fromId` and `cid`:
//! - `call_decline`, `call_accept` (callee → caller; joining takes a few seconds),
//! - `call_cancel` (caller → callee; `reason: "answered"` = answered on another device),
//! - `call_end` (either side hung up; `roomId`, `pid`),
//! - `call_taken` (to my OWN topic: my other devices stop ringing; `pid`, `how`).
//!
//! Clients that do not know a type ignore it.

use super::call_log::{self, Entry, Expect, PeerSeen};
use super::{friend, me};
use crate::i18n::{t, tv};
use crate::shell::friends::is_blocked;
use crate::shell::ui::{self, esc, Avatar};
use crate::{dom, sounds, state, storage, toast};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, RtcIceConnectionState as Ice};

const RING_MS: i32 = 35_000;
/// Davetinden önce ulaşan iptal bu süre hatırlanır (iletiler farklı broker'lardan gelir).
const EARLY_END_MS: f64 = 15_000.0;

#[derive(Clone)]
pub struct Outgoing {
    pub cid: String,
    pub fids: Vec<String>,
    pub room_id: String,
    pub kind: String,
    pub title: String,
    pub answered: bool,
    /// Oda açıldı, davetler gitti.
    joined: bool,
    /// Karşının öteki cihazlarına "cevaplandı" denildi.
    hushed: bool,
    started_at: f64,
    ring: Option<u32>,
    timer: i32,
}

/// Süren görüşmeye çağrılan, henüz gelmemiş kişi.
struct Invited {
    cid: String,
    fid: String,
    room_id: String,
    at: f64,
}

#[derive(Clone)]
struct CallInfo {
    cid: String,
    from_id: String,
    name: String,
    room_id: String,
    password: String,
    kind: String,
    title: String,
}

struct Incoming {
    call: CallInfo,
    el: HtmlElement,
    timer: i32,
    /// Rahatsız Etmeyin'de kart sessizdir.
    rings: bool,
}

thread_local! {
    static OUT: RefCell<Option<Outgoing>> = const { RefCell::new(None) };
    static INVITED: RefCell<Vec<Invited>> = const { RefCell::new(Vec::new()) };
    static INC: RefCell<Vec<Incoming>> = const { RefCell::new(Vec::new()) };
    static IN_RING: Cell<Option<u32>> = const { Cell::new(None) };
    static EARLY: RefCell<Vec<(String, f64)>> = const { RefCell::new(Vec::new()) };
    static SEEN_PEER: Cell<bool> = const { Cell::new(false) };
    static EMPTY_SINCE: Cell<f64> = const { Cell::new(0.0) };
    static DIRECT_ROOM: RefCell<String> = const { RefCell::new(String::new()) };
}

fn mqtt_ok() -> bool {
    state::global_mqtt().is_some_and(|c| c.connected())
}

fn publish_to(fid: &str, payload: &Value) {
    state::publish_user_event(fid, payload, true);
}

fn changed() {
    dom::dispatch(dom::document().as_ref(), "ts:direct-call");
}

fn current_room() -> String {
    state::with(|s| s.room.clone())
}

/// Hesabı bilinen, şu an odada olan kişiler.
fn fids_here() -> HashSet<String> {
    state::peers().iter().filter_map(|(_, p)| p.borrow().friend_id.clone()).collect()
}

/// Her zil kendi jetonuyla durdurulur: jetonsuz arama başka bir zile dokunmaz.
fn stop_ring(token: Option<u32>) {
    if token.is_some() {
        sounds::stop_ring_loop(token);
    }
}

/// Giden arama hâlâ `cid` ise üzerinde çalışır; bu arada başlamış başka bir
/// aramanın kaydına dokunulmaz.
fn with_out<R>(cid: &str, f: impl FnOnce(&mut Outgoing) -> R) -> Option<R> {
    OUT.with(|o| o.borrow_mut().as_mut().filter(|x| x.cid == cid).map(f))
}

fn take_out(cid: &str) -> Option<Outgoing> {
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        if o.as_ref().is_some_and(|x| x.cid == cid) {
            o.take()
        } else {
            None
        }
    })
}

fn hush(o: &Outgoing) {
    dom::clear_timeout(o.timer);
    stop_ring(o.ring);
}

fn send_cancel(fid: &str, cid: &str) {
    publish_to(fid, &json!({ "type": "call_cancel", "fromId": me(), "cid": cid }));
}

/// Aynı hesabın öteki cihazlarında çalan kart kapansın.
fn tell_own_devices(cid: &str, how: &str) {
    publish_to(&me(), &json!({ "type": "call_taken", "fromId": me(), "cid": cid, "pid": state::my_id(), "how": how }));
}

fn send_invites(fids: &[String], kind: &str, cid: &str, title: &str) {
    let (name, room, pw) = state::with(|s| (s.my_name.clone(), s.room.clone(), s.password.clone()));
    for fid in fids {
        publish_to(fid, &json!({ "type": "server_invite_received", "id": me(), "name": name, "roomId": room, "password": pw, "call": kind, "cid": cid, "title": title }));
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

// ------------------------------------------------------------ giden arama

/// Calls friends: `kind` is "direct" (1:1) or "meeting" (from the calendar).
pub async fn call_with(fids: Vec<String>, kind: &str, title: Option<String>) -> bool {
    // Engelleme arkadaşlığı da kaldırır: arkadaş süzgecinden önce bakılır.
    let (blocked, mut fids): (Vec<String>, Vec<String>) = fids.into_iter().partition(|f| is_blocked(f));
    if !blocked.is_empty() {
        toast::warn(&t("friends.blockedNoCall"));
    }
    fids.retain(|f| friend(f).is_some());
    if fids.is_empty() {
        return false;
    }
    if !current_room().is_empty() {
        // Already in a call: invite them to it instead of opening a new room.
        invite_to_current(&fids, kind, title.as_deref());
        crate::shell::core::set_view("call", None);
        return true;
    }
    if kind == "direct" && fids.len() == 1 {
        // Bizi şu an çaldıran kişiyi aramak, onun aramasını açmaktır.
        let ringing = INC.with(|i| i.borrow().iter().find(|c| c.call.from_id == fids[0] && c.call.kind != "meeting").map(|c| c.call.cid.clone()));
        if let Some(cid) = ringing {
            accept(&cid);
            return true;
        }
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
    OUT.with(|o| {
        *o.borrow_mut() = Some(Outgoing {
            cid: cid.clone(),
            fids: fids.clone(),
            room_id: room_id.clone(),
            kind: kind.into(),
            title: title.clone(),
            answered: false,
            joined: false,
            hushed: false,
            started_at: dom::now(),
            ring: None,
            timer: 0,
        })
    });
    changed();
    let ok = start_room(&room_id, &pw, &title).await;
    if !ok || current_room() != room_id {
        if take_out(&cid).is_some() {
            changed();
        }
        return false;
    }
    // Oda açılırken arama geri alındıysa davet gitmez.
    if with_out(&cid, |o| o.joined = true).is_none() {
        end_if_alone(&room_id);
        return false;
    }
    send_invites(&fids, kind, &cid, &title);
    let ring = sounds::start_ring_loop("ringback", RING_MS as f64);
    let c2 = cid.clone();
    let timer = dom::set_timeout(RING_MS, move || no_answer(&c2));
    with_out(&cid, |o| {
        o.ring = Some(ring);
        o.timer = timer;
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
    let invitees: Vec<String> = fids.into_iter().filter(|f| friend(f).is_some() && !is_blocked(f)).collect();
    if !invitees.is_empty() {
        let cid = crate::util::uuid();
        send_invites(&invitees, "meeting", &cid, &name);
        let c2 = cid.clone();
        // Nobody coming does not close a meeting; only the "Calling…" stage ends.
        let timer = dom::set_timeout(RING_MS, move || {
            if with_out(&c2, |x| !std::mem::replace(&mut x.answered, true)) == Some(true) {
                changed();
            }
        });
        OUT.with(|o| {
            *o.borrow_mut() = Some(Outgoing {
                cid,
                fids: invitees,
                room_id,
                kind: "meeting".into(),
                title: name,
                answered: false,
                joined: true,
                hushed: false,
                started_at: dom::now(),
                ring: None,
                timer,
            })
        });
        changed();
    }
    true
}

pub fn invite_to_current(fids: &[String], kind: &str, title: Option<&str>) {
    let room = current_room();
    if room.is_empty() {
        return;
    }
    let fids: Vec<&String> = fids.iter().filter(|f| !is_blocked(f)).collect();
    if fids.is_empty() {
        toast::warn(&t("friends.blockedNoCall"));
        return;
    }
    let title = title.map(str::to_string).unwrap_or_else(|| state::with(|s| s.room_name.clone().unwrap_or_default()));
    let out = outgoing().filter(|o| !o.answered);
    for fid in fids {
        // Zaten çaldırdığımız kişiye aynı arama yeniden gider; başkasının daveti
        // kendi kimliğini taşır ki ayrılırken iptal edilebilsin.
        let same = out.as_ref().filter(|o| o.fids.contains(fid)).map(|o| o.cid.clone());
        let cid = same.clone().unwrap_or_else(crate::util::uuid);
        send_invites(std::slice::from_ref(fid), kind, &cid, &title);
        if same.is_none() {
            INVITED.with(|v| {
                let mut v = v.borrow_mut();
                v.retain(|i| i.fid != *fid);
                v.push(Invited { cid, fid: fid.clone(), room_id: room.clone(), at: dom::now() });
            });
        }
    }
    toast::ok(&t("toast.inviteSent"));
}

fn friend_name(fid: &str) -> String {
    friend(fid).map(|f| f.name).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.to_string())
}

fn end_if_alone(room_id: &str) {
    if current_room() == room_id && state::with(|s| s.peers.is_empty()) {
        crate::room::disconnect_app();
    }
}

fn no_answer(cid: &str) {
    if with_out(cid, |o| o.answered) != Some(false) {
        return;
    }
    let Some(out) = take_out(cid) else { return };
    hush(&out);
    for fid in &out.fids {
        send_cancel(fid, &out.cid);
    }
    let names = out.fids.iter().map(|f| friend_name(f)).collect::<Vec<_>>().join(", ");
    toast::warn(&tv("call.noAnswer", &[("name", &names)]));
    end_if_alone(&out.room_id);
    changed();
}

/// Ayrıldığımız odanın araması ve davetleri: yanıt gelmediyse karşı tarafın
/// zili susar. Odası daha açılmamış aramaya dokunulmaz (ona `call_with` bakar).
fn drop_left_calls(room: &str) {
    let out = OUT.with(|o| {
        let mut o = o.borrow_mut();
        if o.as_ref().is_some_and(|x| x.joined && x.room_id != room) {
            o.take()
        } else {
            None
        }
    });
    let now = dom::now();
    let left: Vec<Invited> = INVITED.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|i| now - i.at < RING_MS as f64);
        let (stay, left) = std::mem::take(&mut *v).into_iter().partition(|i| i.room_id == room);
        *v = stay;
        left
    });
    for i in &left {
        send_cancel(&i.fid, &i.cid);
    }
    if let Some(out) = out {
        hush(&out);
        if !out.answered {
            for fid in &out.fids {
                send_cancel(fid, &out.cid);
            }
        }
        changed();
    }
}

fn on_call_ended() {
    // Grup aramasının çalma sesi de biter; yeni başlamışsa eski aramadan
    // çıkılıyordur, o kalır.
    sounds::stop_ringback(1000.0);
    drop_left_calls(&current_room());
}

/// The outgoing call while we are in its room.
pub fn outgoing() -> Option<Outgoing> {
    let room = current_room();
    OUT.with(|o| o.borrow().as_ref().filter(|x| x.room_id == room).cloned())
}

// ------------------------------------------------------------ gelen arama

const DECLINE_SVG: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67m-2.67-3.34a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91"/><line x1="23" y1="1" x2="1" y2="23"/></svg>"#;

/// Pencere öndeyken kart zaten görünür; değilse masaüstü bildirimi çıkar.
fn notify_if_away(title: &str, body: &str) {
    if !dom::document().has_focus().unwrap_or(false) {
        toast::notify(title, body);
    }
}

fn remember_early_end(cid: &str) {
    let now = dom::now();
    EARLY.with(|e| {
        let mut e = e.borrow_mut();
        e.retain(|(_, at)| now - at < EARLY_END_MS);
        if !cid.is_empty() && e.len() < 32 {
            e.push((cid.to_string(), now));
        }
    });
}

fn ended_early(cid: &str) -> bool {
    let now = dom::now();
    EARLY.with(|e| e.borrow().iter().any(|(c, at)| c == cid && now - at < EARLY_END_MS))
}

/// `server_invite_received` carrying `call`: show the ringing card.
pub fn on_incoming(data: &Value) -> bool {
    let s = |k: &str| data[k].as_str().unwrap_or("").to_string();
    let from = s("id");
    let Some(f) = (!from.is_empty()).then(|| friend(&from)).flatten() else { return false };
    let room_id = s("roomId").trim().to_string();
    if room_id.is_empty() || room_id.chars().count() > 128 {
        return false;
    }
    let here = current_room();
    if !here.is_empty() && here == room_id.to_lowercase() {
        return true;
    }
    let name = crate::volume::nickname(&from).or_else(|| (!f.name.is_empty()).then(|| f.name.clone())).or_else(|| (!s("name").is_empty()).then(|| s("name"))).unwrap_or_else(|| from.clone());
    let cid = Some(s("cid")).filter(|c| !c.is_empty()).unwrap_or_else(crate::util::uuid);
    let call = CallInfo { cid, from_id: from, name, room_id, password: s("password"), kind: s("call"), title: s("title") };
    if ended_early(&call.cid) {
        return true;
    }
    if call.kind == "direct" && crossed(&call) {
        return true;
    }
    // Aynı davet yeniden geldi: kart durur, süresi baştan başlar.
    let c2 = call.cid.clone();
    let again = INC.with(|i| {
        let mut i = i.borrow_mut();
        let c = i.iter_mut().find(|c| c.call.cid == call.cid)?;
        let old = std::mem::replace(&mut c.timer, 0);
        Some((old, c.rings))
    });
    if let Some((old, rings)) = again {
        dom::clear_timeout(old);
        let timer = dom::set_timeout(RING_MS, move || missed(&c2));
        INC.with(|i| {
            if let Some(c) = i.borrow_mut().iter_mut().find(|c| c.call.cid == call.cid) {
                c.timer = timer;
            }
        });
        if rings {
            ring_on();
        }
        return true;
    }
    // Aynı kişi yeniden aradı: yeni kart eskisinin yerini alır. Oda da
    // değiştiyse ilk arama yanıtsız kalmıştır.
    let prev = INC.with(|i| i.borrow().iter().find(|c| c.call.from_id == call.from_id).map(|c| c.call.cid.clone()));
    if let Some(old) = prev.and_then(|cid| remove_card(&cid)) {
        if old.room_id != call.room_id {
            log_incoming(&old, "missed");
        }
    }
    show_card(call, f.avatar.as_deref());
    true
}

/// İkimiz aynı anda birbirimizi aradık. İkisi de kendi odasında çalarken
/// öbürünün kartını açarsa herkes yalnız kalırdı: kimliği küçük olan karşının
/// aramasına kendiliğinden katılır, büyük olan gelen aramayı yok sayar.
fn crossed(call: &CallInfo) -> bool {
    let mine = OUT.with(|o| o.borrow().as_ref().filter(|x| !x.answered && x.kind != "meeting" && x.fids.len() == 1 && x.fids[0] == call.from_id).map(|x| x.cid.clone()));
    let Some(mine) = mine else { return false };
    if me() < call.from_id {
        if let Some(out) = take_out(&mine) {
            hush(&out);
            call_log::discard(&out.room_id);
            if out.joined {
                send_cancel(&call.from_id, &out.cid);
            }
        }
        changed();
        tell_own_devices(&call.cid, "accept");
        enter(call);
    }
    true
}

fn ring_on() {
    let token = sounds::start_ring_loop("ring", RING_MS as f64);
    IN_RING.with(|r| r.set(Some(token)));
}

fn show_card(call: CallInfo, avatar: Option<&str>) {
    let sub = if call.kind == "meeting" && !call.title.is_empty() { call.title.clone() } else { t("call.incoming") };
    let heading = tv("call.incomingFrom", &[("name", &call.name)]);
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
        ui::avatar_html(&Avatar { src: avatar, name: &call.name, seed: Some(&call.from_id), size: 56, ..Default::default() }),
        esc(&heading),
        esc(&sub),
        super::PHONE.replace("width=\"18\" height=\"18\"", "width=\"20\" height=\"20\""),
        d = esc(&t("call.decline")),
        a = esc(&t("call.accept"))
    ));
    let _ = dom::body().append_child(&el);
    let c2 = call.cid.clone();
    let timer = dom::set_timeout(RING_MS, move || missed(&c2));
    let c3 = call.cid.clone();
    dom::on_el(&el, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-dc]") else { return };
        if dom::data(&b, "dc").as_deref() == Some("accept") {
            accept(&c3);
        } else {
            decline(&c3);
        }
    });
    let rings = !crate::shell::status::is_dnd();
    INC.with(|i| i.borrow_mut().push(Incoming { call, el: el.clone(), timer, rings }));
    layout();
    if rings {
        ring_on();
    }
    notify_if_away(&heading, &sub);
    dom::raf(move || dom::add_class(&el, "show"));
}

/// Kartlar alt alta dizilir: ikinci arama birincinin kartını örtmez.
fn layout() {
    let cards: Vec<HtmlElement> = INC.with(|i| i.borrow().iter().map(|c| c.el.clone()).collect());
    let mut top: Option<i32> = None;
    for el in cards {
        match top {
            Some(y) => dom::set_style(&el, "top", &format!("{y}px")),
            None => {
                let _ = el.style().remove_property("top");
            }
        }
        top = Some(el.offset_top() + el.offset_height() + 10);
    }
}

fn remove_card(cid: &str) -> Option<CallInfo> {
    let inc = INC.with(|i| {
        let mut i = i.borrow_mut();
        let at = i.iter().position(|c| c.call.cid == cid)?;
        Some(i.remove(at))
    })?;
    dom::clear_timeout(inc.timer);
    // Başka bir kart hâlâ çalıyorsa zil sürer.
    if !INC.with(|i| i.borrow().iter().any(|c| c.rings)) {
        stop_ring(IN_RING.with(|r| r.take()));
    }
    dom::remove_class(&inc.el, "show");
    let el = inc.el;
    dom::set_timeout(200, move || el.remove());
    layout();
    Some(inc.call)
}

fn log_kind(call: &CallInfo) -> String {
    if call.kind == "meeting" { "room".into() } else { "direct".into() }
}

fn log_incoming(call: &CallInfo, dir: &str) {
    let now = dom::now();
    call_log::add(Entry {
        id: crate::util::uuid(),
        kind: log_kind(call),
        dir: dir.into(),
        title: call.title.clone(),
        room_id: call.room_id.clone(),
        start: now,
        end: now,
        connected_at: 0.0,
        answered: None,
        peers: vec![PeerSeen { fid: Some(call.from_id.clone()), name: call.name.clone() }],
    });
}

/// Aramaya katılır. Katılmak birkaç saniye sürer (mikrofon, MQTT): arayanın
/// 35 sn'lik süresi bu arada dolmasın diye önce "kabul edildi" denir.
fn enter(call: &CallInfo) {
    call_log::expect(Expect {
        room_id: call.room_id.to_lowercase(),
        kind: log_kind(call),
        dir: "in".into(),
        title: call.title.clone(),
        target: Some(PeerSeen { fid: Some(call.from_id.clone()), name: call.name.clone() }),
    });
    if call.kind != "meeting" {
        publish_to(&call.from_id, &json!({ "type": "call_accept", "fromId": me(), "cid": call.cid }));
    }
    crate::invites::accept(&call.room_id, &call.password);
}

fn accept(cid: &str) {
    let Some(call) = remove_card(cid) else { return };
    tell_own_devices(cid, "accept");
    enter(&call);
}

fn decline(cid: &str) {
    let Some(call) = remove_card(cid) else { return };
    let msg = json!({ "type": "call_decline", "fromId": me(), "cid": call.cid });
    publish_to(&call.from_id, &msg);
    tell_own_devices(cid, "decline");
    // Tek ileti kaybolursa arayan boşuna çalar: bir kez daha. Arayan ikinciyi yok sayar.
    let to = call.from_id.clone();
    dom::set_timeout(1500, move || publish_to(&to, &msg));
    log_incoming(&call, "declined");
}

fn missed(cid: &str) {
    let Some(call) = remove_card(cid) else { return };
    log_incoming(&call, "missed");
    notify_if_away(&t("call.missedCall"), &call.name);
}

// ------------------------------------------------------------ olaylar

/// Call events from the personal channel (see the module header).
pub fn on_event(data: &Value) {
    let from = data["fromId"].as_str().unwrap_or("").to_string();
    if from.is_empty() {
        return;
    }
    let cid = data["cid"].as_str().unwrap_or("").to_string();
    match data["type"].as_str().unwrap_or("") {
        // pid: kapatan cihazın oda kimliği — aynı hesabın öteki cihazı aramada kalır.
        "call_end" => remote_end(data["roomId"].as_str(), Some(&from), data["pid"].as_str()),
        "call_accept" => on_accepted(&cid, &from),
        "call_decline" => on_declined(&cid, &from),
        "call_cancel" => {
            let card = INC.with(|i| i.borrow().iter().find(|c| c.call.cid == cid).map(|c| c.call.from_id.clone()));
            match card {
                Some(caller) if caller != from => {}
                Some(_) if data["reason"] == "answered" => {
                    remove_card(&cid);
                }
                Some(_) => missed(&cid),
                None => remember_early_end(&cid),
            }
        }
        "call_taken" if from == me() && data["pid"].as_str() != Some(state::my_id().as_str()) => match remove_card(&cid) {
            Some(call) if data["how"] == "decline" => log_incoming(&call, "declined"),
            Some(_) => {}
            None => remember_early_end(&cid),
        },
        _ => {}
    }
}

/// Karşı taraf açtı, katılıyor: süre en az 20 sn daha uzar.
fn on_accepted(cid: &str, from: &str) {
    let hit = with_out(cid, |o| (!o.answered && o.fids.iter().any(|f| f == from)).then_some((o.timer, o.started_at))).flatten();
    let Some((old, started)) = hit else { return };
    dom::clear_timeout(old);
    let left = (RING_MS as f64 - (dom::now() - started)).max(20_000.0);
    let c2 = cid.to_string();
    let timer = dom::set_timeout(left as i32, move || no_answer(&c2));
    with_out(cid, |o| o.timer = timer);
}

fn on_declined(cid: &str, from: &str) {
    let here = fids_here();
    // Cevaplanmış aramada aynı hesabın öteki cihazının reddi "reddetti" demez.
    let hit = with_out(cid, |o| {
        if !o.fids.iter().any(|f| f == from) || (o.answered && (o.fids.len() == 1 || here.contains(from))) {
            return None;
        }
        o.fids.retain(|f| f != from);
        Some(o.fids.is_empty() && !o.answered)
    })
    .flatten();
    let invited = INVITED.with(|v| {
        let mut v = v.borrow_mut();
        let n = v.len();
        v.retain(|i| i.cid != cid || i.fid != from);
        v.len() < n
    });
    if hit.is_none() && !invited {
        return;
    }
    toast::warn(&tv("call.declined", &[("name", &friend_name(from))]));
    if hit == Some(true) {
        if let Some(out) = take_out(cid) {
            hush(&out);
            // Toplantı, çağrılan gelmese de açık kalır.
            if out.kind != "meeting" {
                end_if_alone(&out.room_id);
            }
        }
    }
    changed();
}

/// Kapatan taraf: birebir odadan çıkarken karşıya açıkça "arama bitti" der (veri
/// kanalı + kişisel kanal). `disconnect_app` eşleri silmeden önce çağırır.
/// Eski istemciler tanımaz; onlarda `watch` içindeki süre işler.
pub fn announce_end() {
    let room = current_room();
    let peers = state::peers();
    if !room.starts_with("dc-") || peers.is_empty() {
        return;
    }
    crate::rtc::broadcast(json!({ "type": "call_end", "roomId": room }));
    let msg = json!({ "type": "call_end", "fromId": me(), "roomId": room, "pid": state::my_id() });
    for fid in fids_here().iter().filter(|f| **f != me()) {
        publish_to(fid, &msg);
    }
}

/// Room message `call_end` from a peer.
pub fn on_remote_end(room_id: Option<&str>, peer_id: &str, friend_id: Option<&str>) {
    remote_end(room_id, friend_id, Some(peer_id));
}

/// Karşı taraf kapattı: odada ondan başka canlı eş yoksa arama hemen biter.
/// `peer` biliniyorsa yalnız o cihaz düşer, bilinmiyorsa hesabın tüm cihazları.
fn remote_end(room_id: Option<&str>, from: Option<&str>, peer: Option<&str>) {
    let room = current_room();
    if !room.starts_with("dc-") || room_id != Some(room.as_str()) {
        return;
    }
    let others = state::peers()
        .iter()
        .filter(|(id, p)| {
            let p = p.borrow();
            let gone = match peer {
                Some(x) => id == x,
                None => from.is_some() && p.friend_id.as_deref() == from,
            };
            !gone && !matches!(p.pc.as_ref().map(|pc| pc.ice_connection_state()), Some(Ice::Failed | Ice::Closed))
        })
        .count();
    if others > 0 {
        return;
    }
    SEEN_PEER.with(|c| c.set(false));
    EMPTY_SINCE.with(|c| c.set(0.0));
    crate::room::disconnect_app();
    toast::info(&t("call.ended"));
}

fn watch() {
    let room = current_room();
    let peers = state::peers();
    // Oda aynı anda değiştiyse "arama bitti" olayı hiç gelmez.
    drop_left_calls(&room);
    if !peers.is_empty() {
        on_someone_here(&room);
    } else if room.is_empty() {
        sounds::stop_ringback(3000.0);
    }
    // Karttaki odaya başka yoldan girildiyse kart kapanır.
    let entered: Vec<String> = INC.with(|i| i.borrow().iter().filter(|c| c.call.room_id.to_lowercase() == room).map(|c| c.call.cid.clone()).collect());
    for cid in entered {
        remove_card(&cid);
        tell_own_devices(&cid, "accept");
    }

    // Birebir odada karşı taraf ayrılıp 4 sn dönmezse arama kendiliğinden biter.
    let direct = room.starts_with("dc-");
    if !direct || DIRECT_ROOM.with(|d| *d.borrow() != room) {
        // Bir aramadan ötekine geçilince eski odanın "eş görüldü" bilgisi
        // yeni, henüz boş odaya taşınmaz.
        DIRECT_ROOM.with(|d| *d.borrow_mut() = if direct { room } else { String::new() });
        SEEN_PEER.with(|c| c.set(false));
        EMPTY_SINCE.with(|c| c.set(0.0));
    }
    if !direct || state::with(|s| s.is_joining) {
        return;
    }
    // ICE kopması hemen ayrılık sayılmaz: oda kodu yeniden başlatma ve TURN ile
    // 5–40 sn içinde toparlar. Normal kapatma zaten call_end ile anında gelir.
    let now = dom::now();
    let alive = peers.iter().any(|(_, p)| {
        let p = p.borrow();
        match p.pc.as_ref().map(|pc| pc.ice_connection_state()) {
            Some(Ice::Closed) => false,
            Some(Ice::Failed | Ice::Disconnected) => p.last_seen <= 0.0 || now - p.last_seen <= 30_000.0,
            _ => true,
        }
    });
    if alive {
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

/// Odada biri var: giden arama cevaplanmıştır, çalma sesi (grup araması dahil) susar.
fn on_someone_here(room: &str) {
    let here = fids_here();
    INVITED.with(|v| v.borrow_mut().retain(|i| i.room_id != room || !here.contains(&i.fid)));
    let mut answered = None;
    let mut elsewhere = None;
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        let Some(o) = o.as_mut().filter(|o| o.room_id == room) else { return };
        if !o.answered {
            o.answered = true;
            answered = Some((o.timer, o.ring));
        }
        // Birebir aramada karşının öteki cihazları hâlâ çalıyordu.
        if !o.hushed && o.kind != "meeting" && o.fids.len() == 1 && here.contains(&o.fids[0]) {
            o.hushed = true;
            elsewhere = Some((o.fids[0].clone(), o.cid.clone()));
        }
    });
    if let Some((timer, ring)) = answered {
        dom::clear_timeout(timer);
        stop_ring(ring);
        changed();
    }
    sounds::stop_ringback(0.0);
    if let Some((fid, cid)) = elsewhere {
        publish_to(&fid, &json!({ "type": "call_cancel", "fromId": me(), "cid": cid, "reason": "answered" }));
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
        if dom::key_of(&e) != "Escape" || e.default_prevented() {
            return;
        }
        if let Some(cid) = INC.with(|i| i.borrow().last().map(|c| c.call.cid.clone())) {
            decline(&cid);
        }
    });
}
