//! Activity lobbies (port of renderer.js L5062-5095, L6146-6262 and
//! L13484-13870). Lobbies travel as JSON (`lobby-list-sync`) and are kept
//! as `serde_json::Value` so foreign fields survive.

use crate::{activities, dom, rtc, state, util};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use teamsync_core::lobby;

const ACTIVITIES: &[&str] = &["wt", "uno", "sb", "poll", "lvs", "wheel", "vampire", "namecity"];
const MAX_PLAYERS: usize = 10;

thread_local! {
    static SPEC_WAS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// Kapanan lobilerin kimlikleri: başkasının eski listesi geri getirmesin.
    static CLOSED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static SPEC_LOOP: dom::Interval = const { dom::Interval::new() };
}

fn activity_name(act: &str) -> String {
    match act {
        "uno" => "UNO".into(),
        "sb" => "Ortak Tarayıcı".into(),
        "poll" => "Hızlı Anket".into(),
        "lvs" => "Video Oynatıcı".into(),
        "wheel" => "Şans Çarkı".into(),
        "vampire" => "Vampir Köylü".into(),
        "namecity" => activities::name_city_text("title", &[]),
        "wt" => "Birlikte İzle".into(),
        other => other.into(),
    }
}

fn members(l: &Value, k: &str) -> Vec<Value> {
    l[k].as_array().cloned().unwrap_or_default()
}

fn without(l: &Value, k: &str, id: &str) -> Value {
    Value::Array(members(l, k).into_iter().filter(|p| p["id"].as_str() != Some(id)).collect())
}

/// İçinde olduğumuz lobi (varsa).
pub fn active_lobby() -> Option<Value> {
    state::with(|s| {
        let id = s.active_lobby_id.as_deref()?;
        s.lobbies.iter().find(|l| l["id"].as_str() == Some(id)).cloned()
    })
}

fn max_players(l: &Value) -> usize {
    l["maxPlayers"].as_u64().map(|m| m as usize).filter(|m| (1..=MAX_PLAYERS).contains(m)).unwrap_or(MAX_PLAYERS)
}

/// Sayaçlar ve açık olan lobi listesi.
fn refresh_views() {
    update_activity_counts();
    if let Some(a) = state::with(|s| s.selected_lobby_activity.clone()) {
        render_lobbies_list(&a);
    }
}

pub fn update_activity_counts() {
    let lobbies = state::with(|s| s.lobbies.clone());
    for act in ACTIVITIES {
        let (mut l, mut p) = (0, 0);
        for lob in lobbies.iter().filter(|l| l["activity"] == *act) {
            l += 1;
            p += members(lob, "players").len();
        }
        if let Some(b) = dom::by_id(&format!("act-{act}-count")) {
            dom::set_text(&b, &format!("Lobi: {l} • Oyuncu: {p}"));
            dom::remove_class(&b, "hidden");
            dom::toggle_class(&b, "vibrant", l > 0);
        }
    }
}

pub fn sync_lobbies_list() {
    let lobbies = state::with(|s| s.lobbies.clone());
    rtc::broadcast(json!({ "type": "lobby-list-sync", "lobbies": lobbies }));
}

/// Host side: the lobby is now "playing" (match-start messages; not the
/// shared browser, which stays joinable at any time).
pub fn mark_playing() {
    set_field("status", json!("playing"));
}

/// Oyun bitti: lobi yeniden katılıma açılır ("Katıl" bir daha gelmiyordu).
pub fn mark_waiting() {
    set_field("status", json!("waiting"));
}

/// UNO kurucusu: listedeki sınır masadaki gerçek koltuk sayısıdır.
pub fn set_seats(n: usize) {
    if active_lobby().is_some_and(|l| l["activity"] == "uno") {
        set_field("maxPlayers", json!(n.clamp(1, MAX_PLAYERS)));
    }
}

/// Kurucuysak etkin lobinin bir alanını değiştirip listeyi yayınlar.
fn set_field(key: &str, value: Value) {
    let changed = state::with_mut(|s| {
        if !s.is_lobby_host {
            return false;
        }
        let Some(id) = s.active_lobby_id.clone() else { return false };
        let Some(lob) = s.lobbies.iter_mut().find(|l| l["id"].as_str() == Some(id.as_str())) else { return false };
        if lob[key] == value {
            return false;
        }
        lob[key] = value;
        true
    });
    if changed {
        dom::set_timeout(100, sync_lobbies_list);
    }
}

fn sfw_text(s: &str) -> String {
    if state::with(|st| st.sfw_mode) {
        teamsync_core::filter::censor(s)
    } else {
        s.to_string()
    }
}

pub fn render_lobbies_list(activity: &str) {
    let Some(container) = dom::by_id("lobby-items-container") else { return };
    container.set_inner_html("");
    let list: Vec<Value> = state::with(|s| s.lobbies.iter().filter(|l| l["activity"] == activity).cloned().collect());
    let players: usize = list.iter().map(|l| members(l, "players").len()).sum();
    dom::set_text_id("act-lobby-stats", &format!("Aktif Lobi: {} • Toplam Oyuncu: {players}", list.len()));
    if list.is_empty() {
        container.set_inner_html(r#"<div class="muted" style="text-align:center; padding: 20px;">Henüz aktif lobi yok. İlk lobiyi siz oluşturun!</div>"#);
        return;
    }
    for lob in list {
        let row = dom::create_with("div", "lobby-row", "");
        dom::set_attr(&row, "style", "display:flex; justify-content:space-between; align-items:center; padding:10px 12px; border-radius:8px;");
        let max = max_players(&lob);
        let pc = members(&lob, "players").len();
        let sc = members(&lob, "spectators").len();
        let name = sfw_text(lob["name"].as_str().unwrap_or(""));
        let host = sfw_text(lob["hostName"].as_str().unwrap_or(""));
        let spec = if sc > 0 { format!("({sc} İzleyici)") } else { String::new() };
        let info = format!("Kurucu: {} • Oyuncular: {pc}/{max} {spec}", dom::esc(&host));
        let playing = lob["status"] == "playing";
        let join = if !playing && pc < max {
            r#"<button class="btn-pri btn-sm join-btn" style="padding:4px 10px; font-size:12px;">Katıl</button>"#
        } else {
            ""
        };
        let watch = if lob["activity"] != "sb" {
            r#"<button class="btn-sec btn-sm spectate-btn" style="padding:4px 10px; font-size:12px;">İzle</button>"#
        } else {
            ""
        };
        row.set_inner_html(&format!(
            r#"
      <div>
        <div style="font-weight:bold; color:var(--txt-main);">{}</div>
        <div style="font-size:11px; color:var(--txt-mut); margin-top:2px;">{info}</div>
        <div style="font-size:10px; font-weight:bold; color:{}; margin-top:4px;">{}</div>
      </div>
      <div style="display:flex; gap:8px;">
        {join}
        {watch}
      </div>
    "#,
            dom::esc(&name),
            if playing { "var(--warn)" } else { "var(--ok)" },
            if playing { "Devam Ediyor" } else { "Bekliyor" }
        ));
        let id = lob["id"].as_str().unwrap_or("").to_string();
        if let Some(b) = dom::qs_in(&row, ".join-btn") {
            let id = id.clone();
            dom::on_el(&b, "click", move |_| join_lobby(&id, false));
        }
        if let Some(b) = dom::qs_in(&row, ".spectate-btn") {
            dom::on_el(&b, "click", move |_| join_lobby(&id, true));
        }
        let _ = container.append_child(&row);
    }
}

fn close_activity_modal() {
    dom::class_id("activities-modal", "hidden", true);
    dom::class_id("act-lobby-card", "hidden", true);
    dom::class_id("act-list-card", "hidden", false);
}

pub fn join_lobby(lobby_id: &str, spectate: bool) {
    let (known, other) = state::with(|s| (s.lobbies.iter().any(|l| l["id"].as_str() == Some(lobby_id)), s.active_lobby_id.as_deref().is_some_and(|a| a != lobby_id)));
    if !known {
        return;
    }
    if other {
        leave_active_lobby();
    }
    let Some(lob) = state::with_mut(|s| {
        s.active_lobby_id = Some(lobby_id.to_string());
        s.spectating = spectate;
        let lob = s.lobbies.iter().find(|l| l["id"] == json!(lobby_id)).cloned()?;
        s.is_lobby_host = lob["hostId"].as_str() == Some(s.my_id.as_str());
        Some(lob)
    }) else {
        return;
    };
    let act = lob["activity"].as_str().unwrap_or("").to_string();
    activities::on_join_lobby(&act, lob["hostId"].as_str().unwrap_or(""), false);
    let (my_id, my_name) = state::with(|s| (s.my_id.clone(), s.my_name.clone()));
    rtc::broadcast(json!({ "type": "lobby-join-req", "lobbyId": lobby_id, "peerId": my_id, "name": my_name, "spectate": spectate }));
    close_activity_modal();
    activities::launch(&act);
}

pub fn leave_active_lobby() {
    let Some(lobby_id) = state::with(|s| s.active_lobby_id.clone()) else { return };
    let lob = state::with(|s| s.lobbies.iter().find(|l| l["id"] == json!(lobby_id)).cloned());
    if let Some(l) = &lob {
        activities::on_leave_lobby(l["activity"].as_str().unwrap_or(""));
    }
    let (was_host, my_id) = state::with_mut(|s| {
        s.active_lobby_id = None;
        s.spectating = false;
        (std::mem::replace(&mut s.is_lobby_host, false), s.my_id.clone())
    });
    if was_host {
        let promote = state::with_mut(|s| {
            let idx = s.lobbies.iter().position(|l| l["id"] == json!(lobby_id))?;
            let next = lobby::next_host(&s.lobbies[idx], &my_id);
            let Some((id, name)) = next else {
                s.lobbies.remove(idx);
                return None;
            };
            let lob = &mut s.lobbies[idx];
            lob["hostId"] = json!(id);
            lob["hostName"] = json!(name);
            lob["players"] = without(lob, "players", &my_id);
            Some(id)
        });
        match promote {
            Some(next) => rtc::broadcast_to(&next, json!({ "type": "lobby-promote-host", "lobbyId": lobby_id })),
            None => {
                CLOSED.with(|c| c.borrow_mut().insert(lobby_id.clone()));
            }
        }
    } else if let Some(l) = &lob {
        state::with_mut(|s| {
            if let Some(own) = s.lobbies.iter_mut().find(|x| x["id"] == json!(lobby_id)) {
                for k in ["players", "spectators"] {
                    own[k] = without(own, k, &my_id);
                }
            }
        });
        if let Some(h) = l["hostId"].as_str() {
            rtc::broadcast_to(h, json!({ "type": "lobby-leave-req", "lobbyId": lobby_id, "peerId": my_id }));
        }
    }
    activities::reset_lobby_activities();
    refresh_views();
    sync_lobbies_list();
}

/// Kapanmış lobide kalınırsa oda geneli etkinlik mesajları hep düşer.
pub fn exit_dead_lobby(lob: &Value, silent: bool) {
    let Some(id) = lob["id"].as_str().map(str::to_string) else { return };
    let was_active = state::with_mut(|s| {
        if s.active_lobby_id.as_deref() != Some(id.as_str()) {
            return false;
        }
        s.lobbies.retain(|l| l["id"].as_str() != Some(id.as_str()));
        s.active_lobby_id = None;
        s.is_lobby_host = false;
        s.spectating = false;
        true
    });
    if !was_active {
        return;
    }
    CLOSED.with(|c| c.borrow_mut().insert(id));
    activities::on_dead_lobby(lob["activity"].as_str().unwrap_or(""));
    activities::reset_lobby_activities();
    refresh_views();
    if !silent {
        crate::toast::warn(&crate::i18n::t("lobby.closed"));
    }
}

/// Kuruculuk bize geçince etkinliği de yönetebilelim. Tekrar çağrılması zararsız.
fn on_lobby_host_takeover() {
    let (host, me) = state::with(|s| (s.is_lobby_host, s.my_id.clone()));
    if let Some(l) = active_lobby().filter(|l| host && l["hostId"].as_str() == Some(me.as_str())) {
        activities::take_host(l["activity"].as_str().unwrap_or(""));
    }
}

/// Removes a departed peer from every lobby; promotes the next host.
pub fn on_peer_left(peer_id: &str) {
    let (changed, dead) = state::with_mut(|s| {
        let (my_id, active) = (s.my_id.clone(), s.active_lobby_id.clone());
        let mut changed = false;
        let mut dead = None;
        let mut promote_me = false;
        s.lobbies.retain_mut(|lob| {
            let had = |k: &str| members(lob, k).iter().any(|p| p["id"].as_str() == Some(peer_id));
            if !(had("players") || had("spectators")) {
                return true;
            }
            changed = true;
            for k in ["players", "spectators"] {
                lob[k] = without(lob, k, peer_id);
            }
            if lob["hostId"].as_str() == Some(peer_id) {
                let is_active = active.is_some() && lob["id"].as_str() == active.as_deref();
                match lobby::next_host(lob, peer_id) {
                    // İçinde olmadığımız bir lobinin kurucusu olamayız.
                    Some((id, _)) if id == my_id && !is_active => return false,
                    Some((id, name)) => {
                        promote_me |= id == my_id;
                        lob["hostId"] = json!(id);
                        lob["hostName"] = json!(name);
                    }
                    None => {
                        if is_active {
                            dead = Some(lob.clone());
                        }
                        return false;
                    }
                }
            }
            true
        });
        if promote_me {
            s.is_lobby_host = true;
        }
        (changed, dead)
    });
    // Yalnız izleyicisi kalan lobi silindiyse ölü kimlikte takılı kalma.
    if let Some(l) = &dead {
        exit_dead_lobby(l, false);
    } else {
        // Liste yayınlandıktan sonra: diğerleri yeni kurucuyu önce tanısın.
        dom::set_timeout(0, on_lobby_host_takeover);
    }
    if changed {
        refresh_views();
        sync_lobbies_list();
        if state::with(|s| s.is_lobby_host) {
            if let Some(l) = active_lobby() {
                activities::on_lobby_roster(l["activity"].as_str().unwrap_or(""));
            }
        }
    }
}

fn clean_member(p: &Value) -> Option<Value> {
    let id = p["id"].as_str().filter(|i| util::is_valid_peer_id(i))?;
    Some(json!({ "id": id, "name": util::trunc(p["name"].as_str().unwrap_or(""), 120) }))
}

/// Lobby protocol messages; handled without needing a peer connection.
pub fn handle_message(peer_id: &str, ty: &str, msg: &Value) -> bool {
    match ty {
        "lobby-list-sync" => {
            // Validate peer data: a non-array `players` used to throw inside
            // removePeer and skip later cleanup such as founder succession.
            let sfw = state::with(|s| s.sfw_mode);
            let incoming: Vec<Value> = msg["lobbies"]
                .as_array()
                .into_iter()
                .flatten()
                .take(50)
                .filter(|l| {
                    l["id"].as_str().is_some_and(|i| i.len() <= 128)
                        && l["activity"].is_string()
                        && l["hostId"].as_str().is_some_and(util::is_valid_peer_id)
                })
                .map(|l| {
                    let mut l = l.clone();
                    let clean = |k: &str, l: &Value| -> Value {
                        Value::Array(members(l, k).iter().filter_map(clean_member).take(50).collect())
                    };
                    let (players, specs) = (clean("players", &l), clean("spectators", &l));
                    let mut name = util::trunc(l["name"].as_str().unwrap_or(""), 120);
                    let mut host = util::trunc(l["hostName"].as_str().unwrap_or(""), 120);
                    if sfw {
                        name = teamsync_core::filter::censor(&name);
                        host = teamsync_core::filter::censor(&host);
                    }
                    l["name"] = json!(name);
                    l["hostName"] = json!(host);
                    l["players"] = players;
                    l["spectators"] = specs;
                    l["status"] = json!(if l["status"] == "playing" { "playing" } else { "waiting" });
                    l
                })
                .collect();
            let before = active_lobby();
            let merged = CLOSED.with(|c| state::with(|s| lobby::merge(&s.lobbies, &incoming, peer_id, &s.my_id, s.active_lobby_id.as_deref(), &c.borrow())));
            CLOSED.with(|c| c.borrow_mut().extend(merged.dropped));
            state::with_mut(|s| s.lobbies = merged.list);
            let active = active_lobby();
            let (i_host, me) = state::with(|s| (s.is_lobby_host, s.my_id.clone()));
            if let (Some(b), None, false) = (&before, &active, i_host) {
                exit_dead_lobby(b, false);
            }
            if !i_host && active.as_ref().is_some_and(|l| l["hostId"].as_str() == Some(me.as_str())) {
                state::with_mut(|s| s.is_lobby_host = true);
                dom::set_timeout(0, on_lobby_host_takeover);
            }
            refresh_views();
            if let Some(l) = active {
                activities::on_lobby_host(l["activity"].as_str().unwrap_or(""), l["hostId"].as_str().unwrap_or(""));
            }
            true
        }
        "lobby-join-req" => {
            let lobby = msg["lobbyId"].as_str().unwrap_or("");
            // Kişi yalnızca kendi adına katılabilir / ayrılabilir.
            let Some(member) = clean_member(&json!({ "id": msg["peerId"], "name": msg["name"] })).filter(|m| m["id"].as_str() == Some(peer_id)) else { return true };
            let pid = peer_id.to_string();
            let joined = state::with_mut(|s| {
                if !s.is_lobby_host || s.active_lobby_id.as_deref() != Some(lobby) {
                    return None;
                }
                let lob = s.lobbies.iter_mut().find(|l| l["id"] == json!(lobby))?;
                let k = if msg["spectate"].as_bool().unwrap_or(false) { "spectators" } else { "players" };
                let mut list = members(lob, k);
                if !list.iter().any(|p| p["id"].as_str() == Some(pid.as_str())) {
                    list.push(member);
                    lob[k] = Value::Array(list);
                }
                lob["activity"].as_str().map(str::to_string)
            });
            if let Some(act) = joined {
                sync_lobbies_list();
                activities::on_lobby_roster(&act);
                // Direct state sync for the joining peer.
                activities::sync_lobby_joiner(&act, &pid);
            }
            true
        }
        "lobby-leave-req" => {
            let lobby = msg["lobbyId"].as_str().unwrap_or("");
            let pid = msg["peerId"].as_str().unwrap_or("");
            if pid != peer_id {
                return true;
            }
            let changed = state::with_mut(|s| {
                if !s.is_lobby_host || s.active_lobby_id.as_deref() != Some(lobby) {
                    return None;
                }
                let lob = s.lobbies.iter_mut().find(|l| l["id"] == json!(lobby))?;
                for k in ["players", "spectators"] {
                    lob[k] = without(lob, k, pid);
                }
                Some(lob["activity"].as_str().unwrap_or("").to_string())
            });
            if let Some(act) = changed {
                sync_lobbies_list();
                activities::on_lobby_roster(&act);
            }
            true
        }
        "lobby-promote-host" => {
            let lobby = msg["lobbyId"].as_str();
            let act = state::with_mut(|s| {
                let id = s.active_lobby_id.clone().filter(|a| Some(a.as_str()) == lobby)?;
                s.is_lobby_host = true;
                let (me, name) = (s.my_id.clone(), s.my_name.clone());
                let lob = s.lobbies.iter_mut().find(|l| l["id"] == json!(id))?;
                // Yerel kayıt güncellenmezse sonraki eşitlemede lobi "başkasının" diye silinir.
                let old = lob["hostId"].as_str().unwrap_or("").to_string();
                if old != me {
                    lob["players"] = without(lob, "players", &old);
                }
                lob["hostId"] = json!(me);
                lob["hostName"] = json!(name);
                lob["activity"].as_str().map(str::to_string)
            });
            match act {
                Some(a) => {
                    activities::on_lobby_host(&a, &state::my_id());
                    on_lobby_host_takeover();
                    refresh_views();
                    sync_lobbies_list();
                }
                // Aynı anda biz de ayrıldık: sahipsiz kalan lobi listelerden düşsün.
                None => sync_lobbies_list(),
            }
            true
        }
        "lobby-sync-request" => {
            if state::with(|s| !s.lobbies.is_empty()) {
                sync_lobbies_list();
            }
            true
        }
        _ => false,
    }
}

/// Spectators get read-only activity controls.
pub fn check_spectator_ui() {
    let spec = state::with(|s| s.spectating);
    if let Some(i) = dom::input("wt-url") {
        i.set_disabled(spec);
    }
    dom::class_id("wt-load", "hidden", spec);
    if let Some(c) = dom::by_id("wt-player-container") {
        dom::set_style(&c, "pointer-events", if spec { "none" } else { "auto" });
    }
    if spec {
        for id in ["poll-setup", "poll-end", "poll-new", "wheel-setup"] {
            dom::class_id(id, "hidden", true);
        }
    } else {
        activities::poll::sync_host_controls();
    }
    if let Some(c) = dom::by_id("poll-opts-container") {
        dom::set_style(&c, "pointer-events", if spec { "none" } else { "auto" });
    }
    for id in ["wheel-spin-btn", "wheel-spin-again", "wheel-reset-btn", "lvs-file", "lvs-load"] {
        dom::class_id(id, "hidden", spec);
    }
    if let Some(p) = dom::by_id("lvs-player") {
        dom::set_style(&p, "pointer-events", if spec { "none" } else { "auto" });
        if spec {
            dom::remove_attr(&p, "controls");
        } else {
            dom::set_attr(&p, "controls", "true");
        }
    }
}

/// Enforced only while a lobby is active (+ once after leaving to unlock);
/// the old unconditional 300 ms loop restyled the DOM 3×/s for nothing.
fn start_spectator_enforcer() {
    SPEC_LOOP.with(|l| {
        l.set(500, || {
            let (active, ui) = state::with(|s| (s.active_lobby_id.is_some(), s.ui_active));
            let was = SPEC_WAS_ACTIVE.with(|w| w.replace(active));
            if !active && !was {
                return;
            }
            let once_more = !active && was;
            if !once_more && !ui {
                return;
            }
            check_spectator_ui();
        })
    });
}

fn open_lobby_panel(act: &str) {
    state::with_mut(|s| s.selected_lobby_activity = Some(act.to_string()));
    dom::class_id("act-list-card", "hidden", true);
    dom::class_id("act-lobby-card", "hidden", false);
    let title = if act == "namecity" {
        activities::name_city_text("lobbies", &[])
    } else {
        format!("{} Lobileri", activity_name(act))
    };
    dom::set_text_id("act-lobby-title", &title);
    render_lobbies_list(act);
}

fn create_lobby() {
    let Some(act) = state::with(|s| s.selected_lobby_activity.clone()) else { return };
    if state::with(|s| s.active_lobby_id.is_some()) {
        leave_active_lobby();
    }
    let (my_id, my_name, sfw) = state::with(|s| (s.my_id.clone(), s.my_name.clone(), s.sfw_mode));
    let name = if act == "namecity" {
        activities::name_city_text("lobbyName", &[("name", &my_name)])
    } else {
        let n = format!("{my_name}'in {} Lobisi", activity_name(&act));
        if sfw { teamsync_core::filter::censor(&n) } else { n }
    };
    let lobby = json!({
        "id": format!("LOB-{}", util::uuid()),
        "activity": act,
        "name": name,
        "hostId": my_id,
        "hostName": my_name,
        "players": [{ "id": my_id, "name": my_name }],
        "spectators": [],
        "status": "waiting"
    });
    state::with_mut(|s| {
        s.active_lobby_id = lobby["id"].as_str().map(str::to_string);
        s.lobbies.push(lobby);
        s.is_lobby_host = true;
        s.spectating = false;
    });
    activities::on_join_lobby(&act, &my_id, true);
    update_activity_counts();
    sync_lobbies_list();
    close_activity_modal();
    activities::launch(&act);
}

pub fn bind() {
    if let Some(search) = dom::input("activity-search") {
        let s2 = search.clone();
        dom::on_el(&search, "input", move |_| crate::focus::filter_activity_cards(&s2.value()));
    }
    for sc in dom::qsa("[data-activity-shortcut]") {
        let act = dom::data(&sc, "activityShortcut").unwrap_or_default();
        dom::on_el(&sc, "click", move |_| dom::click_id(&format!("card-act-{act}")));
    }
    for act in ACTIVITIES {
        if let Some(card) = dom::by_id(&format!("card-act-{act}")) {
            dom::on_el(&card, "click", move |_| open_lobby_panel(act));
            let c2 = card.clone();
            dom::on_el(&card, "keydown", move |e| {
                let k = dom::key_of(&e);
                if k == "Enter" || k == " " {
                    e.prevent_default();
                    c2.click();
                }
            });
        }
        if let Some(arrow) = dom::by_id(&format!("arrow-act-{act}")) {
            dom::on_el(&arrow, "click", move |e| {
                e.stop_propagation();
                open_lobby_panel(act);
            });
        }
    }
    dom::on_click("act-lobby-back", |_| {
        state::with_mut(|s| s.selected_lobby_activity = None);
        dom::class_id("act-lobby-card", "hidden", true);
        dom::class_id("act-list-card", "hidden", false);
    });
    dom::on_click("act-lobby-close", |_| {
        state::with_mut(|s| s.selected_lobby_activity = None);
        close_activity_modal();
    });
    dom::on_click("btn-create-new-lobby", |_| create_lobby());
    start_spectator_enforcer();
}
