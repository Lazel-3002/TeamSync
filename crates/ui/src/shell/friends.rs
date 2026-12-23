//! Friends page: tabs (online/all/pending/removed/blocked/add), search, pending
//! requests incl. remembered outgoing ones, the local block and "removed"
//! lists, "Active now" column, badges (port of js/shell-friends.js). The friend rows themselves come from
//! `crate::friends::render_friends`.

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Avatar};
use crate::toast::{self, Kind};
use crate::{dom, modals, state, storage};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::HashSet;

const TAB_KEY: &str = "teamsync_friends_tab";
const REJECT_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;
const LIST_MAX: usize = 300;
const TABS: [&str; 6] = ["online", "all", "pending", "removed", "blocked", "add"];

fn valid_tab(v: &str) -> &str {
    if TABS.contains(&v) {
        v
    } else {
        "online"
    }
}

thread_local! {
    static TAB: RefCell<String> = RefCell::new(valid_tab(&storage::get(TAB_KEY).unwrap_or_default()).to_string());
    /// (hesap, engellenen kimlikler)
    static BLOCKED: RefCell<Option<(String, HashSet<String>)>> = const { RefCell::new(None) };
}

fn out_key(fid: &str) -> String {
    format!("teamsync_outgoing_requests_{fid}")
}

fn valid_id(id: &str) -> bool {
    (3..=128).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

// ---------- yerel listeler (Çıkarılanlar / Engellenenler) ----------
// Yalnızca bu cihazda, hesap başına tutulur; sunucuya gönderilmez.

fn removed_key(fid: &str) -> String {
    format!("teamsync_removed_friends_{fid}")
}
fn block_key(fid: &str) -> String {
    format!("teamsync_blocked_{fid}")
}
fn rejected_key(fid: &str) -> String {
    format!("teamsync_rejected_requests_{fid}")
}

fn read_list(key: &str) -> Vec<Value> {
    let list = storage::get_value(key);
    list.as_array().map(|a| a.iter().filter(|r| r["fid"].as_str().is_some_and(valid_id)).cloned().collect()).unwrap_or_default()
}

fn write_list(key: &str, list: &[Value]) {
    storage::set_json(key, &list[list.len().saturating_sub(LIST_MAX)..]);
}

fn fid_of(r: &Value) -> &str {
    r["fid"].as_str().unwrap_or("")
}

/// Avatar yalnızca kısaysa saklanır (base64 resimler localStorage'ı şişirmesin).
fn keep_avatar(src: Option<&str>) -> Option<String> {
    let s = src.filter(|s| !s.is_empty())?;
    let keep = crate::profile_media::is_ref(s) || (s.starts_with("https://") && s.len() < 600) || (s.starts_with("data:image/") && s.len() < 48000);
    keep.then(|| s.to_string())
}

fn clean_name(name: &str, fid: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.chars() {
        if matches!(c, '\r' | '\n' | '\t' | '<' | '>') {
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) {
            out.push(' ');
        }
        out.push(c);
    }
    let out: String = out.trim().chars().take(60).collect();
    if out.is_empty() {
        fid.to_string()
    } else {
        out
    }
}

pub fn blocked_list() -> Vec<Value> {
    let me = state::friend_id();
    if me.is_empty() {
        return Vec::new();
    }
    read_list(&block_key(&me))
}

pub fn is_blocked(fid: &str) -> bool {
    if fid.is_empty() {
        return false;
    }
    let me = state::friend_id();
    let hit = BLOCKED.with(|b| b.borrow().as_ref().filter(|(o, _)| *o == me).map(|(_, s)| s.contains(fid)));
    hit.unwrap_or_else(|| {
        let set: HashSet<String> = blocked_list().iter().map(|r| fid_of(r).to_string()).collect();
        let hit = set.contains(fid);
        BLOCKED.with(|b| *b.borrow_mut() = Some((me, set)));
        hit
    })
}

fn emit_block(fid: &str, blocked: bool) {
    dom::dispatch_custom(dom::document().as_ref(), "ts:blocklist", &crate::js::to_js(&json!({ "fid": fid, "blocked": blocked })));
}

fn block_record(fid: &str, name: &str, avatar: Option<&str>) -> bool {
    let me = state::friend_id();
    if me.is_empty() || !valid_id(fid) || fid == me {
        return false;
    }
    let mut list: Vec<Value> = blocked_list().into_iter().filter(|r| fid_of(r) != fid).collect();
    let mut rec = json!({ "fid": fid, "name": clean_name(name, fid), "blockedAt": dom::now() });
    if let Some(a) = keep_avatar(avatar) {
        rec["avatar"] = json!(a);
    }
    list.push(rec);
    write_list(&block_key(&me), &list);
    BLOCKED.with(|b| *b.borrow_mut() = None);
    forget_removed(fid, true);
    emit_block(fid, true);
    true
}

fn unblock_record(fid: &str) -> bool {
    let me = state::friend_id();
    let list = blocked_list();
    let next: Vec<Value> = list.iter().filter(|r| fid_of(r) != fid).cloned().collect();
    if me.is_empty() || next.len() == list.len() {
        return false;
    }
    write_list(&block_key(&me), &next);
    BLOCKED.with(|b| *b.borrow_mut() = None);
    emit_block(fid, false);
    true
}

/// Yeniden arkadaş olan ya da engellenen kişi listeden kendiliğinden düşer.
pub fn removed_list() -> Vec<Value> {
    let me = state::friend_id();
    if me.is_empty() {
        return Vec::new();
    }
    let list = read_list(&removed_key(&me));
    let pruned: Vec<Value> = list.iter().filter(|r| !state::is_friend(fid_of(r)) && !is_blocked(fid_of(r))).cloned().collect();
    if pruned.len() != list.len() {
        write_list(&removed_key(&me), &pruned);
    }
    pruned
}

pub fn record_removed(fid: &str, name: &str, avatar: Option<&str>) {
    let me = state::friend_id();
    if me.is_empty() || !valid_id(fid) || is_blocked(fid) {
        return;
    }
    let mut list: Vec<Value> = read_list(&removed_key(&me)).into_iter().filter(|r| fid_of(r) != fid).collect();
    let mut rec = json!({ "fid": fid, "name": clean_name(name, fid), "removedAt": dom::now() });
    if let Some(a) = keep_avatar(avatar) {
        rec["avatar"] = json!(a);
    }
    list.push(rec);
    write_list(&removed_key(&me), &list);
}

pub fn forget_removed(fid: &str, quiet: bool) {
    let me = state::friend_id();
    if me.is_empty() {
        return;
    }
    let list = read_list(&removed_key(&me));
    let next: Vec<Value> = list.iter().filter(|r| fid_of(r) != fid).cloned().collect();
    if next.len() != list.len() {
        write_list(&removed_key(&me), &next);
    }
    if !quiet {
        render();
    }
}

pub fn was_removed(fid: &str) -> bool {
    removed_list().iter().any(|r| fid_of(r) == fid)
}

// Reddedilenler 7 gün hatırlanır: eski sürümler aynı isteği her dakika yeniden yazıyor.
fn rejected_map() -> Map<String, Value> {
    let me = state::friend_id();
    if me.is_empty() {
        return Map::new();
    }
    let now = dom::now();
    let map = storage::get_value(&rejected_key(&me)).as_object().cloned().unwrap_or_default();
    map.into_iter().filter(|(_, at)| at.as_f64().is_some_and(|at| now - at < REJECT_MS)).collect()
}

pub fn set_rejected(id: &str, on: bool) {
    let me = state::friend_id();
    if me.is_empty() {
        return;
    }
    let mut map = rejected_map();
    if on {
        map.insert(id.to_string(), json!(dom::now()));
    } else if map.remove(id).is_none() {
        return;
    }
    storage::set_json(&rejected_key(&me), &map);
}

pub fn was_rejected(id: &str) -> bool {
    rejected_map().contains_key(id)
}

#[derive(Clone)]
struct Out {
    id: String,
    at: f64,
    name: Option<String>,
    /// Sunucu isteği kabul etti: kayıt sunucuda artık yoksa reddedilmiştir.
    srv: bool,
}

fn outgoing() -> Vec<Out> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return Vec::new();
    }
    let raw: Vec<Value> = storage::get_value(&out_key(&fid)).as_array().cloned().unwrap_or_default();
    let now = dom::now();
    let list: Vec<Out> = raw
        .iter()
        .filter_map(|r| Some(Out { id: r["id"].as_str()?.to_string(), at: r["at"].as_f64().unwrap_or(0.0), name: r["name"].as_str().map(str::to_string), srv: r["srv"] == true }))
        .collect();
    let pruned: Vec<Out> = list
        .iter()
        .filter(|r| valid_id(&r.id) && !state::with(|s| s.friends.get(&r.id).is_some_and(|f| !f.temporary)) && now - r.at < 30.0 * 24.0 * 3600.0 * 1000.0)
        .cloned()
        .collect();
    if pruned.len() != raw.len() {
        save_outgoing(&pruned);
    }
    pruned
}

fn save_outgoing(list: &[Out]) {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    let start = list.len().saturating_sub(100);
    let v: Vec<Value> = list[start..]
        .iter()
        .map(|r| {
            let mut o = json!({ "id": r.id, "at": r.at });
            if let Some(n) = &r.name {
                o["name"] = json!(n);
            }
            if r.srv {
                o["srv"] = json!(true);
            }
            o
        })
        .collect();
    storage::set_json(&out_key(&fid), &v);
}

pub fn on_friend_request_sent(id: &str, accepted: bool) {
    let mut list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
    list.push(Out { id: id.into(), at: dom::now(), name: None, srv: accepted });
    save_outgoing(&list);
    show_add_message(&tv("friends.requestSentTo", &[("id", &id)]), "ok", None);
    render();
}

pub fn mark_outgoing_sent(id: &str) {
    let mut list = outgoing();
    let Some(r) = list.iter_mut().find(|r| r.id == id && !r.srv) else { return };
    r.srv = true;
    save_outgoing(&list);
}

/// Sunucuya ulaşmış giden istekler: (kimlik, gönderilme zamanı).
pub fn sent_outgoing() -> Vec<(String, f64)> {
    outgoing().into_iter().filter(|r| r.srv).map(|r| (r.id, r.at)).collect()
}

pub fn remember_outgoing(id: &str, at: f64, name: Option<&str>) {
    let mut list = outgoing();
    let name = name.filter(|n| !n.is_empty());
    match list.iter_mut().find(|r| r.id == id) {
        Some(f) => {
            if f.srv && (name.is_none() || f.name.as_deref() == name) {
                return;
            }
            f.srv = true;
            if let Some(n) = name {
                f.name = Some(n.into());
            }
        }
        None => list.push(Out { id: id.into(), at: if at > 0.0 { at } else { dom::now() }, name: name.map(str::to_string), srv: true }),
    }
    save_outgoing(&list);
    render();
}

pub fn drop_outgoing(id: &str) {
    let list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
    save_outgoing(&list);
    render();
}

pub fn outgoing_ids() -> Vec<String> {
    outgoing().into_iter().map(|r| r.id).collect()
}

pub fn was_requested(id: &str) -> bool {
    outgoing().iter().any(|r| r.id == id)
}

/// Mesajın yanındaki düğme.
pub struct AddAction<'a> {
    pub act: &'a str,
    pub fid: &'a str,
    pub label: String,
}

/// kind: ""|"ok"|"error"|"warn"|"loading"
pub fn show_add_message(text: &str, kind: &str, action: Option<AddAction>) {
    let Some(el) = dom::by_id("add-friend-msg") else { return };
    el.set_class_name(&format!("add-friend-msg {kind}"));
    dom::set_attr(&el, "role", if matches!(kind, "error" | "warn") { "alert" } else { "status" });
    if text.is_empty() {
        dom::set_text(&el, "");
        return;
    }
    let icon = match kind {
        "ok" => "check",
        "error" | "warn" => "alert",
        "loading" => "clock",
        _ => "",
    };
    let ico = if icon.is_empty() { String::new() } else { format!(r#"<span class="afm-ico">{}</span>"#, ui::icon(icon, 15)) };
    let act = action
        .map(|a| format!(r#"<button type="button" class="afm-act" data-afm="{}" data-fid="{}">{}</button>"#, esc(a.act), esc(a.fid), esc(&a.label)))
        .unwrap_or_default();
    el.set_inner_html(&format!(r#"{ico}<span class="afm-text">{}</span>{act}"#, esc(text)));
}

pub fn add_friend_error(text: &str) {
    show_add_message(text, "error", None);
}

// ---------- kullanıcı eylemleri: engelle / engeli kaldır / tekrar ekle ----------

fn name_of(fid: &str, fallback: &str) -> String {
    let known = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty());
    if let Some(n) = known {
        return n;
    }
    if !fallback.is_empty() {
        return fallback.to_string();
    }
    let rec = blocked_list().into_iter().chain(removed_list()).find(|r| fid_of(r) == fid);
    rec.and_then(|r| r["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string)).unwrap_or_else(|| fid.to_string())
}

pub async fn confirm_block(fid: &str, name: &str) -> bool {
    if !valid_id(fid) || fid == state::friend_id() {
        return false;
    }
    let who = name_of(fid, name);
    let body = t(if state::is_friend(fid) { "friends.blockConfirmFriend" } else { "friends.blockConfirm" });
    if !modals::confirm(&tv("friends.blockTitle", &[("name", &who)]), &body).await {
        return false;
    }
    apply_block(fid, &who);
    true
}

fn apply_block(fid: &str, name: &str) {
    // Arkadaşlık kalkar; kişi Çıkarılanlar'a DEĞİL Engellenenler'e düşer.
    let (friend, had_request) = state::with_mut(|s| {
        let f = s.friends.shift_remove(fid);
        let before = s.friend_requests.len();
        s.friend_requests.retain(|r| r.id != fid);
        (f, before != s.friend_requests.len())
    });
    block_record(fid, name, friend.as_ref().and_then(|f| f.avatar.as_deref()));
    if let (Some(_), Some(c)) = (&friend, state::global_mqtt()) {
        c.unsubscribe(&format!("teamsync/user/{fid}/presence"));
    }
    crate::dm::leave_dm(fid);
    if was_requested(fid) {
        let list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != fid).collect();
        save_outgoing(&list);
        clear_outgoing_request(fid);
    }
    if friend.is_some() || had_request {
        crate::accounts::save_profile();
    }
    crate::friends::render_friends();
    toast::show(&tv("friends.blockedToast", &[("name", &name)]), Kind::Info);
    render();
}

/// Onaysız engelle (arkadaşsa arkadaşlığı da kaldırır).
pub fn block(fid: &str, name: &str) -> bool {
    if !valid_id(fid) || fid == state::friend_id() {
        return false;
    }
    apply_block(fid, &name_of(fid, name));
    true
}

pub fn unblock(fid: &str) -> bool {
    unblock_record(fid)
}

pub fn unblock_user(fid: &str, quiet: bool) -> bool {
    let who = name_of(fid, "");
    if !unblock_record(fid) {
        return false;
    }
    if !quiet {
        toast::show(&tv("friends.unblockedToast", &[("name", &who)]), Kind::Ok);
    }
    render();
    true
}

fn clear_outgoing_request(fid: &str) {
    let id = fid.to_string();
    dom::spawn(async move {
        crate::presence::friend_request_rpc("clear_friend_request", json!({ "p_to": id })).await;
    });
}

async fn request_friend(fid: &str) {
    crate::presence::send_friend_request_to(fid, false).await;
    render();
}

/// "  knk-1a2b 3c4d " → "KNK-1A2B3C4D"; metin içinde bir KNK- kimliği varsa o alınır.
pub fn normalize_id(raw: &str) -> String {
    let s: String = raw.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    let ok = |c: &char| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '-');
    for (i, _) in s.match_indices("KNK-") {
        let tail: String = s[i + 4..].chars().take_while(|c| ok(c)).take(124).collect();
        if tail.len() >= 3 {
            return format!("KNK-{tail}");
        }
    }
    s
}

pub fn set_tab(next: &str) {
    let next = valid_tab(next);
    TAB.with(|t| *t.borrow_mut() = next.to_string());
    storage::set(TAB_KEY, next);
    render();
    if next == "add" {
        dom::set_timeout(30, || dom::focus_id("friend-id-input"));
    }
}

pub fn render() {
    let Some(list) = dom::by_id("friends-list") else { return };
    let tab = TAB.with(|t| t.borrow().clone());
    for b in dom::qsa("#friends-tabs [data-ftab]") {
        dom::toggle_class(&b, "active", dom::data(&b, "ftab").as_deref() == Some(tab.as_str()));
    }
    let list_tab = matches!(tab.as_str(), "online" | "all");
    let people_tab = matches!(tab.as_str(), "removed" | "blocked");
    dom::class_id("friends-pane-list", "hidden", !list_tab);
    dom::class_id("friends-pane-people", "hidden", !people_tab);
    dom::class_id("friends-pane-pending", "hidden", tab != "pending");
    dom::class_id("friends-pane-add", "hidden", tab != "add");
    dom::set_attr(&list, "data-filter", if list_tab { &tab } else { "all" });
    let q = dom::input("friends-search").map(|i| i.value().trim().to_lowercase()).unwrap_or_default();
    let mut visible = 0;
    for li in dom::qsa("#friends-list > .friend-item") {
        let name = dom::qs_in(&li, ".friend-name").map(|n| dom::text_of(&n).to_lowercase()).unwrap_or_default();
        let fid = dom::data(&li, "fid").unwrap_or_default().to_lowercase();
        let miss = !q.is_empty() && !name.contains(&q) && !fid.contains(&q);
        dom::toggle_class(&li, "fl-search-miss", miss);
        let flag = |k: &str| dom::data(&li, k).as_deref() == Some("1");
        let passes = !flag("temp") && (tab != "online" || flag("online"));
        if passes && !miss {
            visible += 1;
        }
    }
    let count_key = if tab == "online" { "friends.countOnline" } else { "friends.countAll" };
    dom::set_text_id("friends-count", &tv(count_key, &[("n", &visible)]));
    if let Some(empty) = dom::by_id("friends-empty") {
        let key = if !q.is_empty() {
            "friends.emptySearch"
        } else {
            if tab == "online" {
                "friends.emptyOnline"
            } else {
                "friends.emptyAll"
            }
        };
        empty.set_inner_html(&format!(r#"<div class="friends-empty-art">{}</div><p>{}</p>"#, ui::GAMEPAD_SVG, esc(&t(key))));
        dom::toggle_class(&empty, "hidden", visible > 0 || !list_tab);
    }
    if people_tab {
        render_people(tab == "blocked");
    }
    render_pending();
    render_active_now();
    render_badges();
}

fn fmt_date(ts: f64) -> String {
    let opts = crate::js::to_js(&json!({ "day": "numeric", "month": "short", "year": "numeric" }));
    let lang = dom::attr(&dom::html(), "lang").filter(|l| !l.is_empty()).unwrap_or_else(|| "tr".into());
    js_sys::Date::new(&ts.into()).to_locale_date_string(&lang, &opts).into()
}

/// Çıkarılanlar / Engellenenler sekmeleri.
fn render_people(blocked: bool) {
    let Some(host) = dom::by_id("people-list") else { return };
    let at = |r: &Value| r[if blocked { "blockedAt" } else { "removedAt" }].as_f64().unwrap_or(0.0);
    let mut rows = if blocked { blocked_list() } else { removed_list() };
    rows.sort_by(|a, b| at(b).total_cmp(&at(a)));
    dom::set_text_id("people-count", &tv(if blocked { "friends.countBlocked" } else { "friends.countRemoved" }, &[("n", &rows.len())]));
    if rows.is_empty() {
        host.set_inner_html(&format!(
            r#"<li class="friends-empty people-empty"><div class="friends-empty-art">{}</div><p>{}</p></li>"#,
            ui::icon(if blocked { "shield" } else { "userMinus" }, 40),
            esc(&t(if blocked { "friends.emptyBlocked" } else { "friends.emptyRemoved" }))
        ));
        return;
    }
    let requested = outgoing_ids();
    let btn = |act: &str, icon: &str, label: &str, cls: &str| {
        format!(r#"<button type="button" class="people-btn {cls}" data-p-act="{act}">{}<span>{}</span></button>"#, ui::icon(icon, 15), esc(&t(label)))
    };
    let html: String = rows
        .iter()
        .map(|r| {
            let fid = fid_of(r);
            let name = r["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(fid);
            let when = tv(if blocked { "friends.blockedAt" } else { "friends.removedAt" }, &[("date", &fmt_date(at(r)))]);
            let actions = if blocked {
                btn("unblock", "unlock", "friends.unblock", "") + &btn("unblock-add", "userPlus", "profile.addFriend", "")
            } else {
                let first = if requested.iter().any(|x| x == fid) {
                    format!(r#"<span class="people-state">{}{}</span>"#, ui::icon("clock", 14), esc(&t("friends.requestPending")))
                } else {
                    btn("readd", "userPlus", "friends.readd", "is-pri")
                };
                let forget = esc(&t("friends.forget"));
                format!(
                    r#"{first}{}<button type="button" class="people-btn is-icon" data-p-act="forget" title="{forget}" aria-label="{forget}">{}</button>"#,
                    btn("block", "ban", "friends.block", "is-danger"),
                    ui::icon("x", 15)
                )
            };
            format!(
                r#"
        <li class="people-item {}" data-fid="{}" data-name="{}">
          {}
          <div class="people-copy"><b>{}</b><small>{} · {}</small></div>
          <div class="people-actions">{actions}</div>
        </li>"#,
                if blocked { "is-blocked" } else { "is-removed" },
                esc(fid),
                esc(name),
                ui::avatar_html(&Avatar { src: r["avatar"].as_str(), name, seed: Some(fid), size: 36, ..Default::default() }),
                esc(name),
                esc(&when),
                esc(fid)
            )
        })
        .collect();
    host.set_inner_html(&html);
}

fn on_people_click(e: &web_sys::Event) {
    let Some(b) = dom::closest(e, "[data-p-act]") else { return };
    let Some(row) = dom::closest_el(&b, ".people-item") else { return };
    let fid = dom::data(&row, "fid").unwrap_or_default();
    let name = dom::data(&row, "name").unwrap_or_default();
    match dom::data(&b, "pAct").as_deref() {
        Some("forget") => forget_removed(&fid, false),
        Some("block") => dom::spawn(async move {
            confirm_block(&fid, &name).await;
        }),
        Some("unblock") => {
            unblock_user(&fid, false);
        }
        Some("readd") => {
            dom::set_attr(&b, "disabled", "");
            dom::spawn(async move { request_friend(&fid).await });
        }
        Some("unblock-add") => dom::spawn(async move {
            if modals::confirm_with(&t("friends.unblock"), &tv("friends.unblockAddConfirm", &[("name", &name)]), false, "").await {
                unblock_user(&fid, true);
                request_friend(&fid).await;
            }
        }),
        _ => {}
    }
}

/// Arkadaş satırındaki "..." menüsü.
pub fn open_row_menu(fid: &str, anchor: web_sys::Element) {
    let Some(f) = state::with(|s| s.friends.get(fid).cloned()) else { return };
    let row = |icon: &str, k: &str, label: &str, cls: &str| {
        format!(
            r#"<button type="button" class="ts-menu-row {cls}" data-fmenu="{k}">{}<span class="ts-menu-text"><span>{}</span></span></button>"#,
            ui::icon(icon, 18),
            esc(&t(label))
        )
    };
    let html = format!(
        r#"
      <div class="ts-menu ts-row-menu friend-row-menu" data-i18n-ignore>
        {}{}{}
        <div class="ts-menu-sep"></div>
        {}{}
      </div>"#,
        row("user", "profile", "friends.viewProfile", ""),
        if f.is_muted { row("bell", "mute", "profile.unmute", "") } else { row("bellOff", "mute", "profile.mute", "") },
        row("copy", "copy", "status.copyId", ""),
        row("userMinus", "remove", "friends.removeTitle", "is-danger"),
        row("ban", "block", "friends.block", "is-danger"),
    );
    let pop = ui::popover(&html, ui::Anchor::El(anchor.clone()), "", "bottom", None);
    let (fid, name) = (fid.to_string(), f.name);
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-fmenu]") else { return };
        ui::close_popover();
        match dom::data(&b, "fmenu").as_deref() {
            Some("profile") => crate::shell::profile::show_friend(&fid, ui::Anchor::El(anchor.clone())),
            Some("mute") => crate::friends::toggle_mute_friend(&fid),
            Some("copy") => ui::copy_text(&fid),
            Some("remove") => {
                let f = fid.clone();
                dom::spawn(async move { crate::friends::remove_friend(&f).await });
            }
            Some("block") => {
                let (f, n) = (fid.clone(), name.clone());
                dom::spawn(async move {
                    confirm_block(&f, &n).await;
                });
            }
            _ => {}
        }
    });
}

pub fn after_render() {
    render();
}

const SVG_OK: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"><polyline points="20 6 9 17 4 12"/></svg>"#;
const SVG_X: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#;

fn render_pending() {
    let Some(host) = dom::by_id("pending-list") else { return };
    let incoming: Vec<(String, String, Option<usize>)> =
        state::with(|s| s.friend_requests.iter().enumerate().map(|(i, r)| (r.id.clone(), r.name.clone(), Some(i))).collect());
    let out: Vec<(String, String, Option<usize>)> = outgoing()
        .into_iter()
        .map(|r| {
            let name = r.name.clone().or_else(|| state::with(|s| s.friends.get(&r.id).map(|f| f.name.clone()))).unwrap_or_else(|| r.id.clone());
            (r.id, name, None)
        })
        .collect();
    let all: Vec<_> = incoming.into_iter().chain(out).collect();
    dom::set_text_id("pending-count", &tv("friends.countPending", &[("n", &all.len())]));
    if all.is_empty() {
        host.set_inner_html(&format!(r#"<li class="friends-empty"><div class="friends-empty-art">{}</div><p>{}</p></li>"#, ui::GAMEPAD_SVG, esc(&t("friends.emptyPending"))));
        return;
    }
    let html: String = all
        .iter()
        .map(|(id, name, idx)| {
            let shown = if name.is_empty() { id } else { name };
            let dir = if idx.is_some() { "in" } else { "out" };
            let accept = idx.map(|i| format!(r#"<button type="button" class="round-act ok" data-accept="{i}" title="{}">{SVG_OK}</button>"#, esc(&t("friends.accept")))).unwrap_or_default();
            let (attr, title) = match idx {
                Some(i) => (format!(r#"data-reject="{i}""#), t("friends.reject")),
                None => (format!(r#"data-cancel="{}""#, esc(id)), t("friends.cancelRequest")),
            };
            format!(
                r#"
      <li class="pending-item" data-dir="{dir}">
        {}
        <div class="pending-copy"><b>{}</b><small>{} · {}</small></div>
        <div class="pending-actions">
          {accept}
          <button type="button" class="round-act danger" {attr} title="{}">{SVG_X}</button>
        </div>
      </li>"#,
                ui::avatar_html(&Avatar { name: shown, seed: Some(id), size: 32, ..Default::default() }),
                esc(shown),
                esc(&t(if idx.is_some() { "friends.incoming" } else { "friends.outgoing" })),
                esc(id),
                esc(&title)
            )
        })
        .collect();
    host.set_inner_html(&html);
}

fn render_active_now() {
    let Some(host) = dom::by_id("active-now-list") else { return };
    let friends: Vec<(String, crate::state::Friend)> = state::with(|s| s.friends.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    let rows: Vec<(String, crate::state::Friend, Value)> = friends
        .into_iter()
        .filter(|(_, f)| f.online && !f.temporary)
        .filter_map(|(fid, f)| {
            let p = crate::shell::status::presence_of(&fid).unwrap_or(Value::Null);
            let in_room = f.room.as_deref().is_some_and(|r| !r.is_empty());
            (p["act"].is_object() || in_room).then_some((fid, f, p))
        })
        .collect();
    if rows.is_empty() {
        host.set_inner_html(&format!(
            r#"<div class="active-now-empty"><strong>{}</strong><p>{}</p></div>"#,
            esc(&t("friends.activeNowEmpty")),
            esc(&t("friends.activeNowDesc"))
        ));
        return;
    }
    let html: String = rows
        .iter()
        .map(|(fid, f, p)| {
            let act = &p["act"];
            let has_act = act.is_object();
            let st = crate::shell::status::status_of(fid);
            let in_room = f.room.as_deref().is_some_and(|r| !r.is_empty());
            format!(
                r#"
        <div class="an-card" data-fid="{}">
          <div class="an-head">
            {}
            <div class="an-copy"><b>{}</b><small>{}</small></div>
            {}
          </div>
          {}
          {}
        </div>"#,
                esc(fid),
                ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&st), ..Default::default() }),
                esc(&f.name),
                if has_act { esc(act["n"].as_str().unwrap_or("")) } else { esc(&t("friends.inVoice")) },
                if has_act { ui::game_art_html(act["sid"].as_i64().unwrap_or(0), None, 32) } else { String::new() },
                if has_act {
                    format!(
                        r#"<div class="an-activity">{}<span>{}</span>{}</div>"#,
                        ui::GAMEPAD_SVG,
                        esc(act["n"].as_str().unwrap_or("")),
                        ui::since_html(act["startLocal"].as_f64().unwrap_or(0.0), "an-time")
                    )
                } else {
                    String::new()
                },
                if in_room { format!(r#"<button type="button" class="an-join" data-join="{}">{}</button>"#, esc(fid), esc(&t("friends.joinRoom"))) } else { String::new() },
            )
        })
        .collect();
    host.set_inner_html(&html);
}

pub fn render_badges() {
    let set = |id: &str, n: usize| {
        if let Some(el) = dom::by_id(id) {
            dom::set_text(&el, &if n > 99 { "99+".into() } else { n.to_string() });
            dom::toggle_class(&el, "hidden", n == 0);
        }
    };
    let pending = state::with(|s| s.friend_requests.len());
    set("side-requests-badge", pending);
    set("ftab-pending-badge", pending);
    set("rail-home-badge", crate::shell::dm::total_unread());
}

pub fn bind() {
    if let Some(tabs) = dom::by_id("friends-tabs") {
        dom::on_el(&tabs, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-ftab]") {
                set_tab(&dom::data(&b, "ftab").unwrap_or_default());
            }
        });
    }
    if let Some(s) = dom::by_id("friends-search") {
        dom::on_el(&s, "input", |_| render());
    }
    if let Some(pl) = dom::by_id("pending-list") {
        dom::on_el(&pl, "click", |e| {
            if let Some(a) = dom::closest(&e, "[data-accept]") {
                crate::friends::accept_invite(dom::data(&a, "accept").and_then(|v| v.parse().ok()).unwrap_or(0));
            } else if let Some(r) = dom::closest(&e, "[data-reject]") {
                crate::friends::reject_invite(dom::data(&r, "reject").and_then(|v| v.parse().ok()).unwrap_or(0));
            } else if let Some(c) = dom::closest(&e, "[data-cancel]") {
                let id = dom::data(&c, "cancel").unwrap_or_default();
                let list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
                save_outgoing(&list);
                clear_outgoing_request(&id);
                render();
            }
        });
    }
    if let Some(an) = dom::by_id("active-now-list") {
        dom::on_el(&an, "click", |e| {
            if let Some(j) = dom::closest(&e, "[data-join]") {
                crate::friends::request_join_room(&dom::data(&j, "join").unwrap_or_default());
                return;
            }
            if let Some(card) = dom::closest(&e, "[data-fid]") {
                crate::shell::profile::show_friend(&dom::data(&card, "fid").unwrap_or_default(), ui::Anchor::El(card.into()));
            }
        });
    }
    if let Some(pl) = dom::by_id("people-list") {
        dom::on_el(&pl, "click", |e| on_people_click(&e));
    }
    if let Some(m) = dom::by_id("add-friend-msg") {
        dom::on_el(&m, "click", |e| {
            let Some(b) = dom::closest(&e, "[data-afm]") else { return };
            match dom::data(&b, "afm").as_deref() {
                Some("pending") => set_tab("pending"),
                Some("unblock") => {
                    unblock_user(&dom::data(&b, "fid").unwrap_or_default(), false);
                    show_add_message("", "", None);
                }
                _ => {}
            }
        });
    }
    if let Some(i) = dom::by_id("friend-id-input") {
        dom::on_el(&i, "input", |_| show_add_message("", "", None));
        dom::on_el(&i, "paste", |e| {
            let clip = crate::js::get(e.as_ref(), "clipboardData");
            let text = crate::js::call(&clip, "getData", &["text".into()]).ok().and_then(|v| v.as_string()).filter(|s| !s.is_empty());
            let Some(text) = text else { return };
            dom::prevent(&e);
            dom::set_value("friend-id-input", &normalize_id(&text));
            show_add_message("", "", None);
        });
        dom::on_el(&i, "keydown", |e| {
            if dom::key_of(&e) == "Enter" {
                dom::click_id("btn-add-friend");
            }
        });
    }
    dom::on_el(dom::document().as_ref(), "ts:presence", |_| render_active_now());
    dom::on_el(dom::document().as_ref(), "ts:blocklist", |_| {
        if TAB.with(|t| matches!(t.borrow().as_str(), "blocked" | "removed")) {
            render();
        }
    });
}
