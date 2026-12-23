//! Call history, per account in localStorage on this device; nothing goes to
//! the server. Sessions are tracked from `ts:call`; missed/declined incoming
//! calls are added explicitly by direct_call; `expect` pre-announces the
//! direction and target of the next session.

use super::me;
use crate::{dom, state, storage};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use teamsync_core::callpeers::SeenPeople;
use wasm_bindgen::JsCast;

const MAX: usize = 200;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeerSeen {
    pub fid: Option<String>,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub room_id: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: f64,
    #[serde(default)]
    pub connected_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<bool>,
    #[serde(default)]
    pub peers: Vec<PeerSeen>,
}

#[derive(Clone, Default)]
pub struct Expect {
    pub room_id: String,
    pub kind: String,
    pub dir: String,
    pub title: String,
    pub target: Option<PeerSeen>,
}

struct Session {
    id: String,
    room_id: String,
    kind: String,
    dir: String,
    title: String,
    start: f64,
    connected_at: f64,
    seen: SeenPeople,
}

#[derive(Default)]
struct Log {
    owner: String,
    list: Vec<Entry>,
    session: Option<Session>,
    pending: Option<(Expect, f64)>,
    sampler: i32,
}

thread_local! {
    static L: RefCell<Log> = RefCell::new(Log::default());
}

fn key(fid: &str) -> String {
    format!("teamsync_call_log_{fid}")
}
fn seen_key(fid: &str) -> String {
    format!("teamsync_call_log_seen_{fid}")
}

fn load() {
    let me = me();
    L.with(|l| {
        let mut l = l.borrow_mut();
        if me.is_empty() || l.owner == me {
            return;
        }
        l.owner = me.clone();
        let raw: Vec<serde_json::Value> = storage::get(&key(&me)).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        l.list = raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    });
}

fn save() {
    let me = me();
    if me.is_empty() {
        return;
    }
    L.with(|l| {
        let mut l = l.borrow_mut();
        l.list.sort_by(|a, b| b.start.total_cmp(&a.start));
        l.list.truncate(MAX);
        if let Ok(s) = serde_json::to_string(&l.list) {
            storage::try_set(&key(&me), &s);
        }
    });
    dom::dispatch(dom::document().as_ref(), "ts:calllog");
}

pub fn list() -> Vec<Entry> {
    load();
    L.with(|l| l.borrow().list.clone())
}

pub fn kind_of(room_id: &str) -> &'static str {
    if room_id.starts_with("dc-") {
        "direct"
    } else if room_id.starts_with("gc-") {
        "group"
    } else if room_id.starts_with("sv-") {
        "server"
    } else {
        "room"
    }
}

pub fn add(e: Entry) {
    load();
    L.with(|l| l.borrow_mut().list.insert(0, e));
    save();
}

pub fn clear() {
    load();
    L.with(|l| l.borrow_mut().list.clear());
    save();
}

/// Metadata for the next call session (direction, who a direct call was to).
pub fn expect(meta: Expect) {
    L.with(|l| l.borrow_mut().pending = Some((meta, dom::now())));
}

fn sample() {
    let now: Vec<(String, Option<String>, String)> = state::peers()
        .into_iter()
        .map(|(id, p)| {
            let p = p.borrow();
            (id, p.friend_id.clone(), p.name.clone())
        })
        .collect();
    L.with(|l| {
        let mut l = l.borrow_mut();
        let Some(s) = l.session.as_mut() else { return };
        for (id, fid, name) in &now {
            s.seen.see(id, fid.as_deref(), name);
        }
        if !now.is_empty() && s.connected_at == 0.0 {
            s.connected_at = dom::now();
        }
    });
}

fn begin() {
    finish();
    let (room_id, joining, room_name) = state::with(|s| (s.room.clone(), s.is_joining, s.room_name.clone().unwrap_or_default()));
    let now = dom::now();
    let meta = L.with(|l| l.borrow_mut().pending.take()).filter(|(m, at)| now - at < 60_000.0 && (m.room_id.is_empty() || m.room_id == room_id)).map(|(m, _)| m);
    let mut seen = SeenPeople::default();
    if let Some(tg) = meta.as_ref().and_then(|m| m.target.as_ref()) {
        seen.set_target(tg.fid.as_deref().unwrap_or(""), &tg.name);
    }
    let s = Session {
        id: crate::util::uuid(),
        kind: meta.as_ref().map(|m| m.kind.clone()).filter(|k| !k.is_empty()).unwrap_or_else(|| kind_of(&room_id).into()),
        dir: meta.as_ref().map(|m| m.dir.clone()).filter(|k| !k.is_empty()).unwrap_or_else(|| if joining { "in".into() } else { "out".into() }),
        title: meta.as_ref().map(|m| m.title.clone()).filter(|k| !k.is_empty()).unwrap_or(room_name),
        room_id,
        start: now,
        connected_at: 0.0,
        seen,
    };
    let old = L.with(|l| {
        let mut l = l.borrow_mut();
        l.session = Some(s);
        std::mem::replace(&mut l.sampler, 0)
    });
    dom::clear_interval(old);
    let id = dom::set_interval(3000, || {
        // Yeni odaya geçiş yarıda kaldıysa bitiş olayı gelmez; görüşme burada kapanır.
        if state::with(|s| s.room.is_empty() && !s.room_hopping) {
            finish();
        } else {
            sample();
        }
    });
    L.with(|l| l.borrow_mut().sampler = id);
    dom::set_timeout(800, sample);
}

fn finish() {
    if L.with(|l| l.borrow().session.is_none()) {
        return;
    }
    sample();
    let (s, sampler) = L.with(|l| {
        let mut l = l.borrow_mut();
        (l.session.take(), std::mem::replace(&mut l.sampler, 0))
    });
    dom::clear_interval(sampler);
    let Some(s) = s else { return };
    let peers: Vec<PeerSeen> = s.seen.finish(&me(), s.kind == "direct").into_iter().map(|p| PeerSeen { fid: p.fid, name: p.name }).collect();
    add(Entry {
        id: s.id,
        kind: s.kind,
        dir: s.dir,
        title: s.title,
        room_id: s.room_id,
        start: s.start,
        end: dom::now(),
        connected_at: s.connected_at,
        answered: Some(s.connected_at > 0.0),
        peers,
    });
}

/// Süren kayıt yazılmadan bırakılır: iki taraf aynı anda arayınca terk edilen kendi
/// odam ayrı bir "cevapsız" arama değildir.
pub fn discard(room_id: &str) {
    let sampler = L.with(|l| {
        let mut l = l.borrow_mut();
        if l.session.as_ref().is_none_or(|s| s.room_id != room_id) {
            return 0;
        }
        l.session = None;
        std::mem::replace(&mut l.sampler, 0)
    });
    dom::clear_interval(sampler);
}

/// Missed incoming calls not yet seen on the Calls page (rail badge).
pub fn unseen_missed() -> usize {
    let me = me();
    if me.is_empty() {
        return 0;
    }
    let seen: f64 = storage::get(&seen_key(&me)).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    list().iter().filter(|e| e.dir == "missed" && e.start > seen).count()
}

pub fn mark_seen() {
    let me = me();
    if me.is_empty() {
        return;
    }
    storage::try_set(&seen_key(&me), &dom::now().to_string());
    dom::dispatch(dom::document().as_ref(), "ts:calllog");
}

pub fn init() {
    dom::on_el(dom::document().as_ref(), "ts:call", |e| {
        let active = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_bool(&c.detail(), "active")).unwrap_or(false);
        // Anahtar yenilenince grup araması / ses kanalı yeni odaya geçer: bu tek
        // bir görüşmedir, iki kayda bölünmesin.
        let (hopping, room) = state::with(|s| (s.room_hopping, s.room.clone()));
        if active {
            let same = hopping && L.with(|l| l.borrow_mut().session.as_mut().map(|s| if !room.is_empty() { s.room_id = room }).is_some());
            if !same {
                begin();
            }
        } else if !hopping {
            finish();
        }
    });
    dom::on_el(dom::window().as_ref(), "beforeunload", |_| finish());
}
