//! PC-hosted servers: deterministic state derived from the signed control
//! event log (port of js/space/server-state.js). Every peer replays the same
//! events in (ts, id) order and reaches the same state, so permissions are
//! enforced without a central server.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod p {
    pub const VIEW_CHANNEL: u32 = 1 << 0;
    pub const SEND_MESSAGES: u32 = 1 << 1;
    pub const ADD_REACTIONS: u32 = 1 << 2;
    pub const CONNECT: u32 = 1 << 3;
    pub const MANAGE_MESSAGES: u32 = 1 << 4;
    pub const MANAGE_CHANNELS: u32 = 1 << 5;
    pub const MANAGE_ROLES: u32 = 1 << 6;
    pub const CREATE_INVITE: u32 = 1 << 7;
    pub const KICK_MEMBERS: u32 = 1 << 8;
    pub const BAN_MEMBERS: u32 = 1 << 9;
    pub const MANAGE_SERVER: u32 = 1 << 10;
    pub const ADMINISTRATOR: u32 = 1 << 11;
}
use p::*;

pub const ALL: u32 = (1 << 12) - 1;
pub const DEFAULT_EVERYONE: u32 = VIEW_CHANNEL | SEND_MESSAGES | ADD_REACTIONS | CONNECT | CREATE_INVITE;
pub const CHANNEL_MASK: u32 = VIEW_CHANNEL | SEND_MESSAGES | ADD_REACTIONS | CONNECT | MANAGE_MESSAGES;
pub const EVERYONE: &str = "everyone";
pub const SLOW_STEPS: &[u32] = &[0, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 21600];
pub const MAX_CHANNELS: usize = 60;
pub const MAX_ROLES: usize = 40;
pub const MAX_MEMBERS: usize = 500;
pub const MAX_INVITES: usize = 100;
pub const MAX_HOSTS: usize = 5;
pub const MAX_TOPIC: usize = 300;
pub const MAX_DESC: usize = 300;
pub const MAX_ICON: usize = 40_000;
pub const DAY: f64 = 24.0 * 3600.0 * 1000.0;
pub const SKEW: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub color: String,
    pub perms: u32,
    pub pos: i64,
    pub hoist: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Override {
    pub a: u32,
    pub d: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub topic: String,
    pub slow: u32,
    pub overrides: IndexMap<String, Override>,
    pub pos: i64,
    pub created_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub fid: String,
    pub name: String,
    pub ik: String,
    pub ek: String,
    pub roles: Vec<String>,
    pub joined_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Former {
    pub fid: String,
    pub name: String,
    pub ik: String,
    pub ek: String,
    pub left_at: f64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ban {
    pub fid: String,
    pub by: String,
    pub at: f64,
    pub reason: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    pub by: String,
    pub at: f64,
    pub exp: f64,
    pub max: u32,
    pub uses: u32,
    pub revoked: bool,
    #[serde(rename = "pub")]
    pub public: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerState {
    pub sid: String,
    pub owner: String,
    pub name: String,
    pub icon: String,
    pub desc: String,
    pub public: bool,
    pub created_at: f64,
    pub deleted: bool,
    pub hosts: Vec<String>,
    pub ever_hosts: Vec<String>,
    pub host_offers: Vec<String>,
    pub keys: IndexMap<String, Vec<String>>,
    pub roles: IndexMap<String, Role>,
    pub channels: IndexMap<String, Channel>,
    pub members: IndexMap<String, Member>,
    pub former: IndexMap<String, Former>,
    pub bans: IndexMap<String, Ban>,
    pub invites: IndexMap<String, Invite>,
    pub applied: u32,
    pub last: f64,
    #[serde(default)]
    pub rejected: Vec<String>,
}

/// A log event (control or message); `body` stays JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    #[serde(default)]
    pub gid: String,
    pub author: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub body: Value,
    pub ts: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ch: Option<String>,
}

// ------------------------------------------------------------ validators

pub fn valid_fid(f: &str) -> bool {
    (3..=128).contains(&f.len()) && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
pub fn valid_id(id: &str) -> bool {
    (4..=40).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
pub fn valid_key(k: &str) -> bool {
    (80..=200).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}
/// Invite codes: 10 chars of A-H J-N P-Z 2-9 (no I, O, 0, 1).
pub fn valid_code(c: &str) -> bool {
    c.len() == 10 && c.chars().all(|ch| matches!(ch, 'A'..='H' | 'J'..='N' | 'P'..='Z' | '2'..='9'))
}

/// JS `.slice(0, n)` counts UTF-16 units.
fn slice_utf16(s: &str, n: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.len_utf16();
        if used + w > n {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

fn js_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// `/[\r\n\t<>]+/ → ' '`, `/\s+/ → ' '`, trim, slice.
pub fn clean_name(v: &Value, max: usize) -> String {
    let s = js_str(v);
    let replaced: String = s.chars().map(|c| if matches!(c, '\r' | '\n' | '\t' | '<' | '>') { ' ' } else { c }).collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    slice_utf16(&collapsed, max)
}

fn tr_lower(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'I' => vec!['ı'],
            'İ' => vec!['i'],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

pub fn channel_name(v: &Value, kind: &str) -> String {
    if kind == "voice" {
        return clean_name(v, 40);
    }
    let lower = tr_lower(&js_str(v));
    let dashed = lower.trim().split_whitespace().collect::<Vec<_>>().join("-");
    let kept: String = dashed.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
    let mut out = String::new();
    for c in kept.chars() {
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    slice_utf16(&out, 40)
}

pub fn valid_color(c: &str) -> bool {
    c.is_empty() || (c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()))
}

pub fn valid_icon(i: &str) -> bool {
    if i.is_empty() {
        return true;
    }
    if i.len() > MAX_ICON {
        return false;
    }
    let Some(rest) = ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/webp;base64,"].iter().find_map(|p| i.strip_prefix(p)) else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}

fn as_int(v: &Value) -> Option<u64> {
    if let Some(u) = v.as_u64() {
        return Some(u);
    }
    v.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0 && *f <= u32::MAX as f64).map(|f| f as u64)
}

fn str_of<'a>(b: &'a Value, k: &str) -> &'a str {
    b[k].as_str().unwrap_or("")
}

// ---------------------------------------------------------------- state

fn create_state(ev: &Event) -> Option<ServerState> {
    let b = &ev.body;
    let m = &b["member"];
    let (ik, ek) = (str_of(m, "ik"), str_of(m, "ek"));
    if !valid_fid(&ev.author) || !valid_key(ik) || !valid_key(ek) {
        return None;
    }
    let name = clean_name(&b["name"], 60);
    if name.is_empty() {
        return None;
    }
    let icon = str_of(b, "icon");
    let mname = clean_name(&m["name"], 40);
    let a = ev.author.clone();
    let mut roles = IndexMap::new();
    roles.insert(EVERYONE.into(), Role { id: EVERYONE.into(), name: "@everyone".into(), color: String::new(), perms: DEFAULT_EVERYONE, pos: 0, hoist: false });
    let mut members = IndexMap::new();
    members.insert(a.clone(), Member { fid: a.clone(), name: if mname.is_empty() { a.clone() } else { mname }, ik: ik.into(), ek: ek.into(), roles: vec![], joined_at: ev.ts });
    let mut keys = IndexMap::new();
    keys.insert(a.clone(), vec![ik.to_string()]);
    Some(ServerState {
        sid: ev.gid.clone(),
        owner: a.clone(),
        name,
        icon: if valid_icon(icon) && b["icon"].is_string() { icon.into() } else { String::new() },
        desc: String::new(),
        public: false,
        created_at: ev.ts,
        deleted: false,
        hosts: vec![a.clone()],
        ever_hosts: vec![a],
        host_offers: vec![],
        keys,
        roles,
        channels: IndexMap::new(),
        members,
        former: IndexMap::new(),
        bans: IndexMap::new(),
        invites: IndexMap::new(),
        applied: 1,
        last: ev.ts,
        rejected: vec![],
    })
}

pub fn is_member(st: &ServerState, fid: &str) -> bool {
    st.members.contains_key(fid)
}

pub fn base_perms(st: &ServerState, fid: &str) -> u32 {
    let Some(m) = st.members.get(fid) else { return 0 };
    if fid == st.owner {
        return ALL;
    }
    let mut perms = st.roles.get(EVERYONE).map(|r| r.perms).unwrap_or(0);
    for rid in &m.roles {
        if let Some(r) = st.roles.get(rid) {
            perms |= r.perms;
        }
    }
    if perms & ADMINISTRATOR != 0 {
        ALL
    } else {
        perms
    }
}

pub fn channel_perms(st: &ServerState, fid: &str, ch_id: &str) -> u32 {
    let mut perms = base_perms(st, fid);
    if perms == ALL {
        return ALL;
    }
    let Some(ch) = st.channels.get(ch_id) else { return 0 };
    let ov = &ch.overrides;
    if let Some(o) = ov.get(EVERYONE) {
        perms &= !o.d;
        perms |= o.a;
    }
    let (mut allow, mut deny) = (0, 0);
    if let Some(m) = st.members.get(fid) {
        for rid in &m.roles {
            if let Some(o) = ov.get(rid) {
                allow |= o.a;
                deny |= o.d;
            }
        }
    }
    perms &= !deny;
    perms |= allow;
    if let Some(o) = ov.get(&format!("u:{fid}")) {
        perms &= !o.d;
        perms |= o.a;
    }
    if perms & VIEW_CHANNEL == 0 {
        return 0;
    }
    perms
}

pub fn has(perms: u32, bit: u32) -> bool {
    perms & bit == bit
}

/// Owner = +∞ (i64::MAX), non-member = -1.
pub fn highest_pos(st: &ServerState, fid: &str) -> i64 {
    if fid == st.owner {
        return i64::MAX;
    }
    let Some(m) = st.members.get(fid) else { return -1 };
    m.roles.iter().map(|r| st.roles.get(r).map(|x| x.pos).unwrap_or(0)).fold(0, i64::max)
}

pub fn outranks(st: &ServerState, actor: &str, target: &str) -> bool {
    if target == st.owner {
        return false;
    }
    if actor == st.owner {
        return true;
    }
    highest_pos(st, actor) > highest_pos(st, target)
}

pub fn can_manage_role(st: &ServerState, actor: &str, rid: &str) -> bool {
    let Some(role) = st.roles.get(rid) else { return false };
    if actor == st.owner {
        return true;
    }
    if !has(base_perms(st, actor), MANAGE_ROLES) {
        return false;
    }
    role.pos < highest_pos(st, actor)
}

pub fn perms_grantable(st: &ServerState, actor: &str, perms: u32) -> bool {
    let mine = base_perms(st, actor);
    mine == ALL || (perms & !mine) == 0
}

fn remove_member(st: &mut ServerState, fid: &str, ts: f64, reason: &str) {
    let Some(m) = st.members.shift_remove(fid) else { return };
    st.former.insert(fid.into(), Former { fid: fid.into(), name: m.name, ik: m.ik, ek: m.ek, left_at: ts, reason: reason.into() });
    st.hosts.retain(|h| h != fid);
    st.host_offers.retain(|h| h != fid);
}

pub fn invite_usable(st: &ServerState, code: &str, ts: f64) -> bool {
    let Some(inv) = st.invites.get(code) else { return false };
    !(inv.revoked || (inv.exp != 0.0 && ts > inv.exp) || (inv.max != 0 && inv.uses >= inv.max))
}

fn clean_overrides(st: &ServerState, raw: &Value) -> Option<IndexMap<String, Override>> {
    let obj = raw.as_object()?;
    if obj.len() > 60 {
        return None;
    }
    let mut out = IndexMap::new();
    for (k, o) in obj {
        let ok_key = k == EVERYONE || st.roles.contains_key(k) || k.strip_prefix("u:").is_some_and(valid_fid);
        let (a, d) = (as_int(&o["a"])?, as_int(&o["d"])?);
        if !ok_key || !o.is_object() {
            return None;
        }
        let a = (a as u32) & CHANNEL_MASK;
        let d = (d as u32) & CHANNEL_MASK & !a;
        if a != 0 || d != 0 {
            out.insert(k.clone(), Override { a, d });
        }
    }
    Some(out)
}

fn override_bits_changed(old: Option<&IndexMap<String, Override>>, new: &IndexMap<String, Override>) -> u32 {
    let empty = IndexMap::new();
    let o = old.unwrap_or(&empty);
    let mut bits = 0;
    for k in o.keys().chain(new.keys()) {
        let x = o.get(k).copied().unwrap_or_default();
        let y = new.get(k).copied().unwrap_or_default();
        bits |= (x.a ^ y.a) | (x.d ^ y.d);
    }
    bits
}

pub fn sorted_channels<'a>(st: &'a ServerState, kind: Option<&str>) -> Vec<&'a Channel> {
    let mut v: Vec<&Channel> = st.channels.values().filter(|c| kind.is_none_or(|k| c.kind == k)).collect();
    v.sort_by(|x, y| x.pos.cmp(&y.pos).then(x.created_at.total_cmp(&y.created_at)).then_with(|| if x.id < y.id { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater }));
    v
}

/// Applies one control event; false = rejected (state unchanged).
pub fn apply(st: &mut ServerState, ev: &Event) -> bool {
    if st.deleted {
        return false;
    }
    let a = ev.author.as_str();
    let b = &ev.body;
    let perms = base_perms(st, a);
    let member = is_member(st, a);
    let bid = str_of(b, "id").to_string();
    let bfid = str_of(b, "fid").to_string();
    match ev.ty.as_str() {
        "srv.update" => {
            if !has(perms, MANAGE_SERVER) {
                return false;
            }
            // Same mutation order as the JS: a later failure leaves earlier
            // fields changed (all peers must derive identical state).
            if let Some(n) = b.get("name") {
                let n = clean_name(n, 60);
                if n.is_empty() {
                    return false;
                }
                st.name = n;
            }
            if let Some(icon) = b.get("icon") {
                let i = icon.as_str().unwrap_or("\u{0}");
                if !valid_icon(i) {
                    return false;
                }
                st.icon = i.into();
            }
            if let Some(d) = b.get("desc") {
                st.desc = clean_name(d, MAX_DESC);
            }
            if let Some(p) = b.get("public") {
                st.public = truthy(p);
            }
            true
        }
        "srv.delete" => {
            if a != st.owner {
                return false;
            }
            st.deleted = true;
            true
        }
        "ch.create" => {
            if !has(perms, MANAGE_CHANNELS) || !valid_id(&bid) || st.channels.contains_key(&bid) || st.channels.len() >= MAX_CHANNELS {
                return false;
            }
            let kind = if str_of(b, "kind") == "voice" { "voice" } else { "text" };
            let name = channel_name(&b["name"], kind);
            if name.is_empty() {
                return false;
            }
            let pos = st.channels.values().filter(|c| c.kind == kind).map(|c| c.pos).max().unwrap_or(-1) + 1;
            let mut ch = Channel { id: bid.clone(), name, kind: kind.into(), topic: clean_name(&b["topic"], MAX_TOPIC), slow: 0, overrides: IndexMap::new(), pos, created_at: ev.ts };
            if b.get("overrides").is_some_and(|o| !o.is_null()) {
                if let Some(ov) = clean_overrides(st, &b["overrides"]) {
                    if has(perms, MANAGE_ROLES) && perms_grantable(st, a, override_bits_changed(None, &ov)) {
                        ch.overrides = ov;
                    }
                }
            }
            st.channels.insert(bid, ch);
            true
        }
        "ch.update" => {
            let Some(ch) = st.channels.get(&bid) else { return false };
            if !has(perms, MANAGE_CHANNELS) {
                return false;
            }
            let mut ov = None;
            if b.get("overrides").is_some() {
                if !has(perms, MANAGE_ROLES) {
                    return false;
                }
                let Some(o) = clean_overrides(st, &b["overrides"]) else { return false };
                if !perms_grantable(st, a, override_bits_changed(Some(&ch.overrides), &o)) {
                    return false;
                }
                ov = Some(o);
            }
            let slow = match b.get("slow") {
                Some(s) => match as_int(s).filter(|v| SLOW_STEPS.contains(&(*v as u32))) {
                    Some(v) => Some(v as u32),
                    None => return false,
                },
                None => None,
            };
            let mut next = ch.clone();
            if let Some(n) = b.get("name") {
                let n = channel_name(n, &next.kind);
                if n.is_empty() {
                    return false;
                }
                next.name = n;
            }
            if let Some(tp) = b.get("topic") {
                next.topic = clean_name(tp, MAX_TOPIC);
            }
            if let Some(s) = slow {
                next.slow = s;
            }
            if let Some(o) = ov {
                next.overrides = o;
            }
            st.channels.insert(bid, next);
            true
        }
        "ch.move" => {
            let dir = str_of(b, "dir");
            let Some(ch) = st.channels.get(&bid) else { return false };
            if !has(perms, MANAGE_CHANNELS) || (dir != "up" && dir != "down") {
                return false;
            }
            let ids: Vec<String> = sorted_channels(st, Some(&ch.kind.clone())).iter().map(|c| c.id.clone()).collect();
            let i = ids.iter().position(|x| *x == bid).unwrap_or(0) as i64;
            let j = if dir == "up" { i - 1 } else { i + 1 };
            if j < 0 || j >= ids.len() as i64 {
                return false;
            }
            for (k, id) in ids.iter().enumerate() {
                st.channels[id].pos = k as i64;
            }
            st.channels[&ids[j as usize]].pos = i;
            st.channels[&bid].pos = j;
            true
        }
        "ch.delete" => {
            if !st.channels.contains_key(&bid) || !has(perms, MANAGE_CHANNELS) {
                return false;
            }
            st.channels.shift_remove(&bid);
            true
        }
        "role.create" => {
            if !has(perms, MANAGE_ROLES) || !valid_id(&bid) || st.roles.contains_key(&bid) || bid == EVERYONE || st.roles.len() >= MAX_ROLES {
                return false;
            }
            let rp = as_int(&b["perms"]).map(|v| (v as u32) & ALL).unwrap_or(0);
            let color = str_of(b, "color");
            if !perms_grantable(st, a, rp) || !valid_color(color) {
                return false;
            }
            let name = clean_name(&b["name"], 32);
            if name.is_empty() {
                return false;
            }
            for r in st.roles.values_mut() {
                if r.id != EVERYONE {
                    r.pos += 1;
                }
            }
            st.roles.insert(bid.clone(), Role { id: bid, name, color: color.into(), perms: rp, pos: 1, hoist: truthy(&b["hoist"]) });
            true
        }
        "role.update" => {
            if !st.roles.contains_key(&bid) || !can_manage_role(st, a, &bid) {
                return false;
            }
            // In-place like the JS (partial updates survive a later rejection).
            if let Some(p) = b.get("perms") {
                let Some(v) = as_int(p) else { return false };
                let rp = (v as u32) & ALL;
                if !perms_grantable(st, a, rp ^ st.roles[&bid].perms) {
                    return false;
                }
                st.roles[&bid].perms = rp;
            }
            if bid != EVERYONE {
                if let Some(n) = b.get("name") {
                    let n = clean_name(n, 32);
                    if n.is_empty() {
                        return false;
                    }
                    st.roles[&bid].name = n;
                }
                if let Some(c) = b.get("color") {
                    let c = c.as_str().unwrap_or("x");
                    if !valid_color(c) {
                        return false;
                    }
                    st.roles[&bid].color = c.into();
                }
                if let Some(h) = b.get("hoist") {
                    st.roles[&bid].hoist = truthy(h);
                }
            }
            true
        }
        "role.move" => {
            let dir = str_of(b, "dir");
            let Some(role) = st.roles.get(&bid).cloned() else { return false };
            if bid == EVERYONE || (dir != "up" && dir != "down") {
                return false;
            }
            let target = role.pos + if dir == "up" { 1 } else { -1 };
            let Some(other) = st.roles.values().find(|r| r.pos == target && r.id != EVERYONE).map(|r| r.id.clone()) else { return false };
            if !can_manage_role(st, a, &role.id) || !can_manage_role(st, a, &other) {
                return false;
            }
            st.roles[&other].pos = role.pos;
            st.roles[&bid].pos = target;
            true
        }
        "role.delete" => {
            let Some(role) = st.roles.get(&bid).cloned() else { return false };
            if bid == EVERYONE || !can_manage_role(st, a, &bid) {
                return false;
            }
            st.roles.shift_remove(&bid);
            for r in st.roles.values_mut() {
                if r.pos > role.pos {
                    r.pos -= 1;
                }
            }
            for m in st.members.values_mut() {
                m.roles.retain(|r| *r != bid);
            }
            for c in st.channels.values_mut() {
                c.overrides.shift_remove(&bid);
            }
            true
        }
        "member.join" => {
            let (ik, ek, inv) = (str_of(b, "ik"), str_of(b, "ek"), str_of(b, "inv"));
            if member || st.bans.contains_key(a) || !valid_key(ik) || !valid_key(ek) || !valid_code(inv) || st.members.len() >= MAX_MEMBERS || !invite_usable(st, inv, ev.ts) {
                return false;
            }
            st.invites[inv].uses += 1;
            st.former.shift_remove(a);
            let keys = st.keys.entry(a.into()).or_default();
            if !keys.iter().any(|k| k == ik) {
                keys.push(ik.into());
            }
            let n = clean_name(&b["name"], 40);
            st.members.insert(a.into(), Member { fid: a.into(), name: if n.is_empty() { a.into() } else { n }, ik: ik.into(), ek: ek.into(), roles: vec![], joined_at: ev.ts });
            true
        }
        "member.leave" => {
            if !member || a == st.owner {
                return false;
            }
            remove_member(st, a, ev.ts, "leave");
            true
        }
        "member.kick" => {
            if !is_member(st, &bfid) || !has(perms, KICK_MEMBERS) || !outranks(st, a, &bfid) {
                return false;
            }
            remove_member(st, &bfid, ev.ts, "kick");
            true
        }
        "member.roles" => {
            if !st.members.contains_key(&bfid) || !has(perms, MANAGE_ROLES) {
                return false;
            }
            let list = |k: &str| -> Vec<String> { b[k].as_array().map(|l| l.iter().map(js_str).collect()).unwrap_or_default() };
            let (add, rem) = (list("add"), list("remove"));
            let n = add.len() + rem.len();
            if n == 0 || n > 20 {
                return false;
            }
            if bfid != a && !outranks(st, a, &bfid) {
                return false;
            }
            if !add.iter().chain(rem.iter()).all(|rid| rid != EVERYONE && can_manage_role(st, a, rid)) {
                return false;
            }
            let t = st.members.get_mut(&bfid).unwrap();
            t.roles.retain(|r| !rem.contains(r));
            for r in add {
                if !t.roles.contains(&r) {
                    t.roles.push(r);
                }
            }
            true
        }
        "member.rename" => {
            if !member {
                return false;
            }
            let n = clean_name(&b["name"], 40);
            if n.is_empty() {
                return false;
            }
            st.members[a].name = n;
            true
        }
        "ban.add" => {
            if !valid_fid(&bfid) || bfid == st.owner || bfid == a || !has(perms, BAN_MEMBERS) {
                return false;
            }
            if is_member(st, &bfid) && !outranks(st, a, &bfid) {
                return false;
            }
            let name = st.members.get(&bfid).map(|m| m.name.clone()).or_else(|| st.former.get(&bfid).map(|f| f.name.clone())).unwrap_or_default();
            st.bans.insert(bfid.clone(), Ban { fid: bfid.clone(), by: a.into(), at: ev.ts, reason: clean_name(&b["reason"], 120), name });
            remove_member(st, &bfid, ev.ts, "ban");
            true
        }
        "ban.remove" => {
            if !st.bans.contains_key(&bfid) || !has(perms, BAN_MEMBERS) {
                return false;
            }
            st.bans.shift_remove(&bfid);
            true
        }
        "invite.create" => {
            let code = str_of(b, "code");
            if !has(perms, CREATE_INVITE) || !valid_code(code) || st.invites.contains_key(code) {
                return false;
            }
            let live = st.invites.values().filter(|i| invite_usable(st, &i.code, ev.ts)).count();
            if live >= MAX_INVITES {
                return false;
            }
            let exp = if b["exp"] == 0 { 0.0 } else { b["exp"].as_f64().or_else(|| b["exp"].as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(f64::NAN) };
            if exp != 0.0 && !(exp.is_finite() && exp > ev.ts && exp <= ev.ts + 31.0 * DAY) {
                return false;
            }
            let Some(max) = as_int(&b["max"]).filter(|m| *m <= 1000) else { return false };
            st.invites.insert(code.into(), Invite { code: code.into(), by: a.into(), at: ev.ts, exp, max: max as u32, uses: 0, revoked: false, public: truthy(&b["pub"]) });
            true
        }
        "invite.revoke" => {
            let code = str_of(b, "code");
            let Some(inv) = st.invites.get(code) else { return false };
            if inv.revoked || (inv.by != a && !has(perms, MANAGE_SERVER)) {
                return false;
            }
            st.invites[code].revoked = true;
            true
        }
        "host.offer" => {
            if a != st.owner || !is_member(st, &bfid) || st.hosts.contains(&bfid) || st.host_offers.contains(&bfid) || st.hosts.len() >= MAX_HOSTS {
                return false;
            }
            st.host_offers.push(bfid);
            true
        }
        "host.accept" => {
            if !st.host_offers.iter().any(|x| x == a) || st.hosts.len() >= MAX_HOSTS {
                return false;
            }
            st.host_offers.retain(|x| x != a);
            st.hosts.push(a.into());
            if !st.ever_hosts.iter().any(|x| x == a) {
                st.ever_hosts.push(a.into());
            }
            true
        }
        "host.decline" => {
            if !st.host_offers.iter().any(|x| x == a) {
                return false;
            }
            st.host_offers.retain(|x| x != a);
            true
        }
        "host.revoke" => {
            if a != st.owner || bfid == st.owner || (!st.hosts.contains(&bfid) && !st.host_offers.contains(&bfid)) {
                return false;
            }
            st.hosts.retain(|x| *x != bfid);
            st.host_offers.retain(|x| *x != bfid);
            true
        }
        "host.resign" => {
            if a == st.owner || !st.hosts.iter().any(|x| x == a) {
                return false;
            }
            st.hosts.retain(|x| x != a);
            true
        }
        _ => false,
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub const CONTROL_TYPES: &[&str] = &[
    "srv.create", "srv.update", "srv.delete", "ch.create", "ch.update", "ch.move", "ch.delete", "role.create", "role.update", "role.move", "role.delete",
    "member.join", "member.leave", "member.kick", "member.roles", "member.rename", "ban.add", "ban.remove", "invite.create", "invite.revoke", "host.offer",
    "host.accept", "host.decline", "host.revoke", "host.resign",
];
pub const MESSAGE_TYPES: &[&str] = &["msg", "msg.edit", "msg.del", "react"];

pub fn is_control(t: &str) -> bool {
    CONTROL_TYPES.contains(&t)
}
pub fn is_message(t: &str) -> bool {
    MESSAGE_TYPES.contains(&t)
}

/// Replays control events in (ts, id) order. `genesis` pins the server's
/// creation event (otherwise the oldest `srv.create` wins).
pub fn derive(events: &[Event], genesis: Option<&str>) -> Option<ServerState> {
    let mut list: Vec<&Event> = events.iter().filter(|e| is_control(&e.ty)).collect();
    list.sort_by(|x, y| x.ts.total_cmp(&y.ts).then_with(|| x.id.cmp(&y.id)));
    let mut st: Option<ServerState> = None;
    let mut rejected = Vec::new();
    for ev in list {
        match st.as_mut() {
            None => {
                if ev.ty == "srv.create" && genesis.is_none_or(|g| ev.id == g) {
                    st = create_state(ev);
                }
                if st.is_none() {
                    rejected.push(ev.id.clone());
                }
            }
            Some(s) => {
                if ev.ty == "srv.create" {
                    rejected.push(ev.id.clone());
                    continue;
                }
                if apply(s, ev) {
                    s.applied += 1;
                    s.last = s.last.max(ev.ts);
                } else {
                    rejected.push(ev.id.clone());
                }
            }
        }
    }
    if let Some(s) = st.as_mut() {
        s.rejected = rejected;
    }
    st
}

#[derive(Debug, PartialEq)]
pub struct Check {
    pub ok: bool,
    pub reason: &'static str,
    pub wait: f64,
}

impl Check {
    fn ok() -> Check {
        Check { ok: true, reason: "", wait: 0.0 }
    }
    fn no(reason: &'static str) -> Check {
        Check { ok: false, reason, wait: 0.0 }
    }
}

#[derive(Default)]
pub struct MsgCtx<'a> {
    pub now: Option<f64>,
    pub last_msg_at: Option<f64>,
    pub target: Option<&'a Event>,
}

pub fn check_message(st: Option<&ServerState>, ev: &Event, ctx: &MsgCtx) -> Check {
    let Some(st) = st.filter(|s| !s.deleted) else { return Check::no("gone") };
    if !is_member(st, &ev.author) {
        return Check::no("member");
    }
    let ch_id = ev.ch.as_deref().unwrap_or("");
    let Some(ch) = st.channels.get(ch_id) else { return Check::no("channel") };
    let cp = channel_perms(st, &ev.author, ch_id);
    let b = &ev.body;
    let text_ok = || b["text"].as_str().is_some_and(|t| !t.trim().is_empty() && t.encode_utf16().count() <= 4000);
    match ev.ty.as_str() {
        "msg" => {
            if ch.kind != "text" {
                return Check::no("channel");
            }
            if !has(cp, VIEW_CHANNEL | SEND_MESSAGES) {
                return Check::no("perm");
            }
            if !text_ok() {
                return Check::no("shape");
            }
            if let Some(r) = b.get("reply") {
                if r.as_str().is_none_or(|r| r.len() > 64) {
                    return Check::no("shape");
                }
            }
            let exempt = has(cp, MANAGE_MESSAGES) || has(base_perms(st, &ev.author), MANAGE_CHANNELS);
            if let (true, false, Some(last)) = (ch.slow > 0, exempt, ctx.last_msg_at.filter(|l| *l != 0.0)) {
                let wait = ch.slow as f64 * 1000.0 - (ctx.now.unwrap_or(ev.ts) - last);
                if wait > 500.0 {
                    return Check { ok: false, reason: "slow", wait };
                }
            }
            Check::ok()
        }
        "msg.edit" => {
            if !text_ok() {
                return Check::no("shape");
            }
            match ctx.target {
                Some(t) if t.author == ev.author && t.ty == "msg" => Check::ok(),
                _ => Check::no("perm"),
            }
        }
        "msg.del" => {
            let Some(t) = ctx.target.filter(|t| t.ch == ev.ch) else { return Check::no("target") };
            if t.author != ev.author && !has(cp, MANAGE_MESSAGES) {
                return Check::no("perm");
            }
            Check::ok()
        }
        "react" => {
            if !has(cp, VIEW_CHANNEL | ADD_REACTIONS) {
                return Check::no("perm");
            }
            let e = b["e"].as_str().unwrap_or("");
            if !b["target"].is_string() || e.is_empty() || e.encode_utf16().count() > 16 {
                return Check::no("shape");
            }
            Check::ok()
        }
        _ => Check::no("type"),
    }
}

pub fn visible_channels<'a>(st: &'a ServerState, fid: &str, kind: Option<&str>) -> Vec<&'a Channel> {
    sorted_channels(st, kind).into_iter().filter(|c| has(channel_perms(st, fid, &c.id), VIEW_CHANNEL)).collect()
}

pub fn sorted_roles(st: &ServerState) -> Vec<&Role> {
    let mut v: Vec<&Role> = st.roles.values().collect();
    v.sort_by(|x, y| y.pos.cmp(&x.pos));
    v
}

pub fn member_roles<'a>(st: &'a ServerState, fid: &str) -> Vec<&'a Role> {
    let Some(m) = st.members.get(fid) else { return vec![] };
    let mut v: Vec<&Role> = m.roles.iter().filter_map(|r| st.roles.get(r)).collect();
    v.sort_by(|x, y| y.pos.cmp(&x.pos));
    v
}

pub fn member_color(st: &ServerState, fid: &str) -> String {
    member_roles(st, fid).into_iter().find(|r| !r.color.is_empty()).map(|r| r.color.clone()).unwrap_or_default()
}

pub fn hoist_role<'a>(st: &'a ServerState, fid: &str) -> Option<&'a Role> {
    member_roles(st, fid).into_iter().find(|r| r.hoist)
}

pub fn live_invites(st: &ServerState, now: f64) -> Vec<&Invite> {
    st.invites.values().filter(|i| invite_usable(st, &i.code, now)).collect()
}

#[cfg(test)]
mod tests {
    //! Port of test/e2e/server-state.test.js.
    use super::*;
    use serde_json::json;

    const T0: f64 = 1_700_000_000_000.0;

    fn k(n: u32) -> String {
        format!("{}{:04}", "A".repeat(90), n)
    }

    struct Log {
        seq: u32,
        events: Vec<Event>,
    }

    impl Log {
        fn add(&mut self, author: &str, ty: &str, body: Value) {
            self.seq += 1;
            self.events.push(Event { id: format!("e{:05}", self.seq), gid: "srv1".into(), author: author.into(), ty: ty.into(), body, ts: T0 + self.seq as f64 * 1000.0, ch: None });
        }
        fn st(&self) -> ServerState {
            derive(&self.events, None).expect("state")
        }
    }

    fn msg(author: &str, ch: &str, ty: &str, body: Value) -> Event {
        Event { id: "m".into(), gid: "srv1".into(), author: author.into(), ty: ty.into(), body, ts: T0, ch: Some(ch.into()) }
    }

    #[test]
    fn full_scenario() {
        let mut l = Log { seq: 0, events: vec![] };
        l.add("OWNER", "srv.create", json!({ "name": "Gece Meclisi", "member": { "name": "Lazel", "ik": k(1), "ek": k(2) } }));
        l.add("OWNER", "ch.create", json!({ "id": "ch-genel", "name": "Genel Sohbet", "kind": "text" }));
        l.add("OWNER", "ch.create", json!({ "id": "ch-ses1", "name": "Oyun Odası", "kind": "voice" }));
        l.add("OWNER", "invite.create", json!({ "code": "ABCDEFGH23", "exp": T0 + 7.0 * 86_400_000.0, "max": 3 }));
        l.add("ALICE", "member.join", json!({ "name": "Alice", "ik": k(3), "ek": k(4), "inv": "ABCDEFGH23" }));
        l.add("BOB", "member.join", json!({ "name": "Bob", "ik": k(5), "ek": k(6), "inv": "ABCDEFGH23" }));
        l.add("MALLORY", "member.join", json!({ "name": "Mal", "ik": k(7), "ek": k(8), "inv": "ZZZZZZZZZZ" }));
        let st = l.st();
        assert_eq!(st.owner, "OWNER");
        assert_eq!(st.channels["ch-genel"].name, "genel-sohbet");
        assert_eq!(st.channels["ch-ses1"].name, "Oyun Odası");
        let mut ms: Vec<&String> = st.members.keys().collect();
        ms.sort();
        assert_eq!(ms, ["ALICE", "BOB", "OWNER"]);
        assert_eq!(st.invites["ABCDEFGH23"].uses, 2);
        assert_eq!(base_perms(&st, "OWNER"), ALL);
        assert!(has(channel_perms(&st, "ALICE", "ch-genel"), SEND_MESSAGES));
        assert!(!has(base_perms(&st, "ALICE"), MANAGE_CHANNELS));

        l.add("ALICE", "ch.create", json!({ "id": "ch-alice", "name": "alice", "kind": "text" }));
        assert!(!l.st().channels.contains_key("ch-alice"));

        l.add("OWNER", "role.create", json!({ "id": "r-mod", "name": "Mod", "color": "#22c55e", "perms": MANAGE_CHANNELS | MANAGE_MESSAGES | KICK_MEMBERS | MANAGE_ROLES, "hoist": true }));
        l.add("OWNER", "role.create", json!({ "id": "r-admin", "name": "Admin", "color": "#ef4444", "perms": ADMINISTRATOR, "hoist": true }));
        let st = l.st();
        assert_eq!(st.roles["r-admin"].pos, 1);
        assert_eq!(st.roles["r-mod"].pos, 2);
        l.add("OWNER", "role.move", json!({ "id": "r-admin", "dir": "up" }));
        l.add("OWNER", "member.roles", json!({ "fid": "ALICE", "add": ["r-admin"] }));
        l.add("OWNER", "member.roles", json!({ "fid": "BOB", "add": ["r-mod"] }));
        let st = l.st();
        assert_eq!(st.roles["r-admin"].pos, 2);
        assert_eq!(st.roles["r-mod"].pos, 1);
        assert_eq!(base_perms(&st, "ALICE"), ALL);
        assert_eq!(member_color(&st, "ALICE"), "#ef4444");

        l.add("BOB", "member.kick", json!({ "fid": "ALICE" }));
        l.add("BOB", "ch.create", json!({ "id": "ch-mod", "name": "mod log", "kind": "text" }));
        l.add("BOB", "role.create", json!({ "id": "r-bad", "name": "Bad", "perms": BAN_MEMBERS }));
        l.add("BOB", "member.roles", json!({ "fid": "BOB", "add": ["r-admin"] }));
        let st = l.st();
        assert!(st.members.contains_key("ALICE"));
        assert!(st.channels.contains_key("ch-mod"));
        assert!(!st.roles.contains_key("r-bad"));
        assert!(!st.members["BOB"].roles.contains(&"r-admin".to_string()));

        l.add("OWNER", "ch.create", json!({ "id": "ch-gizli", "name": "gizli", "kind": "text" }));
        l.add("OWNER", "ch.update", json!({ "id": "ch-gizli", "overrides": { "everyone": { "a": 0, "d": VIEW_CHANNEL }, "r-mod": { "a": VIEW_CHANNEL, "d": 0 }, "u:BOB": { "a": 0, "d": SEND_MESSAGES } } }));
        l.add("OWNER", "invite.create", json!({ "code": "CDEFGHJK45", "exp": 0, "max": 0 }));
        l.add("CAROL", "member.join", json!({ "name": "Carol", "ik": k(9), "ek": k(10), "inv": "CDEFGHJK45" }));
        let st = l.st();
        assert!(!has(channel_perms(&st, "CAROL", "ch-gizli"), VIEW_CHANNEL));
        assert!(has(channel_perms(&st, "BOB", "ch-gizli"), VIEW_CHANNEL));
        assert!(!has(channel_perms(&st, "BOB", "ch-gizli"), SEND_MESSAGES));
        assert!(has(channel_perms(&st, "ALICE", "ch-gizli"), SEND_MESSAGES));
        let ids = |v: Vec<&Channel>| v.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(visible_channels(&st, "CAROL", Some("text"))), ["ch-genel", "ch-mod"]);
        assert_eq!(ids(visible_channels(&st, "BOB", Some("text"))), ["ch-genel", "ch-mod", "ch-gizli"]);
        let ctx = MsgCtx::default();
        assert_eq!(check_message(Some(&st), &msg("BOB", "ch-gizli", "msg", json!({ "text": "selam" })), &ctx).reason, "perm");
        assert!(check_message(Some(&st), &msg("CAROL", "ch-genel", "msg", json!({ "text": "selam" })), &ctx).ok);

        let exp = T0 + l.seq as f64 * 1000.0 + 3000.0;
        l.add("OWNER", "invite.create", json!({ "code": "EXPRDHJK22", "exp": exp - 1000.0, "max": 0 }));
        l.seq += 5;
        l.add("DAVE", "member.join", json!({ "name": "Dave", "ik": k(11), "ek": k(12), "inv": "EXPRDHJK22" }));
        l.add("ERIN", "member.join", json!({ "name": "Erin", "ik": k(13), "ek": k(14), "inv": "ABCDEFGH23" }));
        l.add("FRANK", "member.join", json!({ "name": "Frank", "ik": k(15), "ek": k(16), "inv": "ABCDEFGH23" }));
        let st = l.st();
        assert!(!st.members.contains_key("DAVE"));
        assert!(st.members.contains_key("ERIN"));
        assert!(!st.members.contains_key("FRANK"));
        assert_eq!(st.invites["ABCDEFGH23"].uses, 3);

        l.add("ALICE", "ban.add", json!({ "fid": "ERIN", "reason": "spam" }));
        l.add("ERIN", "member.join", json!({ "name": "Erin", "ik": k(13), "ek": k(14), "inv": "CDEFGHJK45" }));
        let st = l.st();
        assert!(!st.members.contains_key("ERIN") && st.bans.contains_key("ERIN"));
        assert_eq!(st.former["ERIN"].reason, "ban");
        l.add("ALICE", "ban.remove", json!({ "fid": "ERIN" }));
        l.add("ERIN", "member.join", json!({ "name": "Erin", "ik": k(13), "ek": k(14), "inv": "CDEFGHJK45" }));
        let st = l.st();
        assert!(st.members.contains_key("ERIN") && !st.bans.contains_key("ERIN"));
        assert!(st.members["ERIN"].roles.is_empty());

        l.add("ALICE", "host.offer", json!({ "fid": "BOB" }));
        l.add("OWNER", "host.offer", json!({ "fid": "BOB" }));
        l.add("OWNER", "host.offer", json!({ "fid": "CAROL" }));
        l.add("BOB", "host.accept", json!({}));
        l.add("CAROL", "host.decline", json!({}));
        let st = l.st();
        assert_eq!(st.hosts, ["OWNER", "BOB"]);
        assert!(st.host_offers.is_empty());
        l.add("ALICE", "member.kick", json!({ "fid": "BOB" }));
        let st = l.st();
        assert_eq!(st.hosts, ["OWNER"]);
        assert!(!st.members.contains_key("BOB"));

        l.add("OWNER", "ch.update", json!({ "id": "ch-genel", "slow": 10, "topic": "Kurallar: kibar ol" }));
        l.add("OWNER", "ch.update", json!({ "id": "ch-genel", "slow": 7 }));
        let st = l.st();
        assert_eq!(st.channels["ch-genel"].slow, 10);
        let slow = check_message(Some(&st), &msg("CAROL", "ch-genel", "msg", json!({ "text": "a" })), &MsgCtx { now: Some(T0 + 4000.0), last_msg_at: Some(T0), target: None });
        assert_eq!(slow.reason, "slow");
        assert!(slow.wait > 5000.0 && slow.wait <= 6000.0);
        assert!(check_message(Some(&st), &msg("CAROL", "ch-genel", "msg", json!({ "text": "a" })), &MsgCtx { now: Some(T0 + 11000.0), last_msg_at: Some(T0), target: None }).ok);
        assert!(check_message(Some(&st), &msg("ALICE", "ch-genel", "msg", json!({ "text": "a" })), &MsgCtx { now: Some(T0 + 1000.0), last_msg_at: Some(T0), target: None }).ok);
        let target = Event { id: "m1".into(), gid: String::new(), author: "ALICE".into(), ty: "msg".into(), body: json!({}), ts: T0, ch: Some("ch-genel".into()) };
        let tctx = MsgCtx { target: Some(&target), ..Default::default() };
        assert_eq!(check_message(Some(&st), &msg("CAROL", "ch-genel", "msg.del", json!({ "target": "m1" })), &tctx).reason, "perm");
        assert!(check_message(Some(&st), &msg("ALICE", "ch-genel", "msg.del", json!({ "target": "m1" })), &tctx).ok);

        l.add("OWNER", "role.delete", json!({ "id": "r-mod" }));
        let st = l.st();
        assert!(!st.roles.contains_key("r-mod") && !st.channels["ch-gizli"].overrides.contains_key("r-mod"));
        assert_eq!(st.roles["r-admin"].pos, 1);

        // Event order must not matter.
        let a = serde_json::to_string(&st).unwrap();
        let mut shuffled = l.events.clone();
        shuffled.reverse();
        assert_eq!(serde_json::to_string(&derive(&shuffled, None).unwrap()).unwrap(), a);
        shuffled.rotate_left(7);
        assert_eq!(serde_json::to_string(&derive(&shuffled, None).unwrap()).unwrap(), a);

        assert_eq!(st.keys["ERIN"], [k(13)]);
        assert!(st.ever_hosts.contains(&"BOB".to_string()));
        let fake = Event { id: "e00000".into(), gid: "srv1".into(), author: "MALLORY".into(), ty: "srv.create".into(), body: json!({ "name": "Ele geçir", "member": { "name": "M", "ik": k(7), "ek": k(8) } }), ts: T0 - 5000.0, ch: None };
        let mut with_fake = l.events.clone();
        with_fake.push(fake);
        assert_eq!(derive(&with_fake, None).unwrap().owner, "MALLORY");
        assert_eq!(derive(&with_fake, Some("e00001")).unwrap().owner, "OWNER");

        l.add("ALICE", "srv.delete", json!({}));
        assert!(!l.st().deleted);
        l.add("OWNER", "srv.delete", json!({}));
        l.add("OWNER", "srv.update", json!({ "name": "Yeni" }));
        let st = l.st();
        assert!(st.deleted && st.name == "Gece Meclisi");
    }

    #[test]
    fn overrides_cannot_escalate() {
        let mut l = Log { seq: 0, events: vec![] };
        l.add("OWNER", "srv.create", json!({ "name": "Deneme", "member": { "name": "Lazel", "ik": k(1), "ek": k(2) } }));
        l.add("OWNER", "ch.create", json!({ "id": "ch-a", "name": "a", "kind": "text" }));
        l.add("OWNER", "invite.create", json!({ "code": "HJKLMNPQ23", "exp": 0, "max": 0 }));
        l.add("DAVE", "member.join", json!({ "name": "Dave", "ik": k(20), "ek": k(21), "inv": "HJKLMNPQ23" }));
        l.add("OWNER", "role.create", json!({ "id": "r-chan", "name": "Kanalci", "perms": MANAGE_CHANNELS | MANAGE_ROLES }));
        l.add("OWNER", "member.roles", json!({ "fid": "DAVE", "add": ["r-chan"] }));
        l.add("DAVE", "ch.update", json!({ "id": "ch-a", "overrides": { "u:DAVE": { "a": MANAGE_MESSAGES, "d": 0 } } }));
        l.add("DAVE", "ch.create", json!({ "id": "ch-b", "name": "b", "kind": "text", "overrides": { "u:DAVE": { "a": MANAGE_MESSAGES, "d": 0 } } }));
        let st = l.st();
        assert!(!has(channel_perms(&st, "DAVE", "ch-a"), MANAGE_MESSAGES));
        assert!(st.channels.contains_key("ch-b"));
        assert!(!has(channel_perms(&st, "DAVE", "ch-b"), MANAGE_MESSAGES));
        l.add("DAVE", "ch.update", json!({ "id": "ch-a", "overrides": { "everyone": { "a": 0, "d": SEND_MESSAGES } } }));
        assert!(l.st().channels["ch-a"].overrides.contains_key("everyone"));
    }

    #[test]
    fn names() {
        assert_eq!(channel_name(&json!("  İstanbul  Sohbet!! "), "text"), "istanbul-sohbet");
        assert_eq!(channel_name(&json!("a -- b"), "text"), "a-b");
        assert_eq!(clean_name(&json!("x\t<y>\n z"), 60), "x y z");
        assert!(valid_code("ABCDEFGH23") && !valid_code("ABCDEFGHI3") && !valid_code("abcdefgh23"));
    }
}
