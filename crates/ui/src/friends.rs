//! Friends list, incoming friend requests, "join my room" requests and room
//! invites. List actions use `data-act` attributes with one delegated
//! listener (the old markup used inline `onclick="window.fn(...)"`).

use crate::dom;
use crate::i18n::{t, tv};
use crate::modals;
use crate::state::{self, Friend};
use crate::toast::{self, Kind};
use crate::util::{escape_html, safe_avatar_url, safe_dom_id};
use serde_json::{json, Value};
use std::cell::Cell;
use wasm_bindgen::JsCast;

const FRIENDS_VISIBLE_MAX: usize = 6;
const JOIN_REQ_TIMEOUT_MS: i32 = 30000;

thread_local! {
    static BOUND: Cell<bool> = const { Cell::new(false) };
    static PANEL_WIDTH: Cell<f64> = const { Cell::new(0.0) };
    static OBSERVING: Cell<bool> = const { Cell::new(false) };
    static JOIN_REQ_TIMER: dom::Timer = const { dom::Timer::new() };
    static JOIN_ANSWER_TIMER: dom::Timer = const { dom::Timer::new() };
    static JOIN_RETRY: dom::Interval = const { dom::Interval::new() };
    static LAST_INVITE_SENT: Cell<f64> = const { Cell::new(0.0) };
    static PENDING_JOIN_REQ: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
}

/// Old builds stored some room friendships under the session UUID instead of
/// the persistent KNK-… id; nobody listens on such a topic.
pub fn is_persistent_friend_id(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let b = id.as_bytes();
    let is_uuid = id.len() == 36
        && [8, 13, 18, 23].iter().all(|&i| b[i] == b'-')
        && id.chars().enumerate().all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_hexdigit());
    !is_uuid
}

fn warn_stale(fid: &str) {
    let name = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).unwrap_or_else(|| fid.to_string());
    toast::show(&format!("\"{name}\" {}", t("toast.staleFriendRequest")), Kind::Warn);
}

fn ensure_bound() {
    if BOUND.with(|b| b.replace(true)) {
        return;
    }
    if let Some(list) = dom::by_id("friends-list") {
        dom::on_el(&list, "click", |e| {
            let Some(target) = dom::closest(&e, "[data-act]") else { return };
            let Some(li) = dom::closest_el(&target, ".friend-item") else {
                if target.get_attribute("data-act").as_deref() == Some("add-friend") {
                    dom::click_id("btn-show-add-friend");
                }
                return;
            };
            let fid = li.get_attribute("data-fid").unwrap_or_default();
            match target.get_attribute("data-act").as_deref() {
                Some("profile") => {
                    dom::stop(&e);
                    show_friend_profile(&fid, Some(target.clone().into()));
                }
                Some("dm") => crate::dm::open_dm(&fid),
                Some("join") => request_join_room(&fid),
                Some("mute") => toggle_mute_friend(&fid),
                Some("remove") => {
                    let f = fid.clone();
                    dom::spawn(async move { remove_friend(&f).await });
                }
                _ => {}
            }
        });
    }
    if let Some(list) = dom::by_id("invites-list") {
        dom::on_el(&list, "click", |e| {
            let Some(b) = dom::closest(&e, "[data-invite-act]") else { return };
            let idx: usize = b.get_attribute("data-idx").and_then(|i| i.parse().ok()).unwrap_or(usize::MAX);
            if b.get_attribute("data-invite-act").as_deref() == Some("accept") {
                accept_invite(idx);
            } else {
                reject_invite(idx);
            }
        });
    }
}

const SVG_CHAT: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path></svg>"#;
const SVG_JOIN: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="20" height="12" rx="2"></rect><path d="M6 12h4"></path><path d="M8 10v4"></path><line x1="15" y1="13" x2="15.01" y2="13"></line><line x1="18" y1="11" x2="18.01" y2="11"></line></svg>"#;
const SVG_MUTED: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><line x1="23" y1="9" x2="17" y2="15"></line><line x1="17" y1="9" x2="23" y2="15"></line></svg>"#;
const SVG_SOUND: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><path d="M19.07 4.93a10 10 0 0 1 0 14.14M15.54 8.46a5 5 0 0 1 0 7.07"></path></svg>"#;
const SVG_REMOVE: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="8.5" cy="7" r="4"></circle><line x1="23" y1="11" x2="17" y2="11"></line></svg>"#;

fn friend_row(fid: &str, f: &Friend) -> String {
    let status = crate::shell::status::status_of(fid);
    let online_cls = if status != "offline" { "online" } else { "" };
    let presence = crate::shell::status::presence_of(fid);
    let in_room = f.online && f.room.as_deref().is_some_and(|r| !r.is_empty());
    let avatar = safe_avatar_url(f.avatar.as_deref().unwrap_or(""));
    let initial = f.name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
    let avatar_html = if avatar.is_empty() {
        format!(
            "<div class=\"friend-avatar friend-avatar-initial\" style=\"background:{};\">{}</div>",
            crate::shell::ui::color_from_string(fid),
            escape_html(&initial)
        )
    } else {
        format!("<img src=\"{}\" class=\"friend-avatar\" />", escape_html(&avatar))
    };
    let sub = match &presence {
        Some(p) if p["act"].is_object() => format!(
            "<span class=\"friend-sub is-activity\">{}</span>",
            escape_html(&tv("activity.playingLine", &[("name", &p["act"]["n"].as_str().unwrap_or(""))]))
        ),
        Some(p) if p["cs"].is_object() => {
            let e = p["cs"]["e"].as_str().unwrap_or("");
            let tx = p["cs"]["t"].as_str().unwrap_or("");
            format!("<span class=\"friend-sub\">{}</span>", escape_html(&format!("{}{tx}", if e.is_empty() { String::new() } else { format!("{e} ") })))
        }
        _ => {
            let seen = if status == "offline" { crate::teams::last_seen::label(fid) } else { String::new() };
            let label = if seen.is_empty() { t(&format!("status.{status}")) } else { tv("presence.lastSeen", &[("when", &seen)]) };
            format!("<span class=\"friend-sub fs-text s-{}\">{}</span>", escape_html(&status), escape_html(&label))
        }
    };
    format!(
        r#"<div class="friend-info" data-act="dm" style="cursor:pointer;">
  <div class="friend-avatar-wrap" data-act="profile" title="{about}">{avatar_html}<div class="friend-status fs-dot s-{status} {online_cls}" id="{dot_id}"></div></div>
  <div class="friend-copy"><b class="friend-name">{name}</b>{sub}{room}</div>
</div>
<div class="friend-actions">
  <button class="icon-btn sm friend-action-chat" style="display: flex; align-items: center; justify-content: center;" data-act="dm" title="{msg}">{SVG_CHAT}</button>
  {join}
  <button class="icon-btn sm friend-action-mute {muted_cls}" style="display: flex; align-items: center; justify-content: center;" data-act="mute" title="{mute_title}">{mute_svg}</button>
  <button class="icon-btn sm friend-action-remove" style="display: flex; align-items: center; justify-content: center;" data-act="remove" title="{remove}">{SVG_REMOVE}</button>
</div>"#,
        about = escape_html(&t("profile.aboutMe")),
        dot_id = safe_dom_id("status-", fid),
        name = escape_html(&f.name),
        room = if in_room {
            format!(
                "<div class=\"friend-presence\"><svg width=\"8\" height=\"8\" viewBox=\"0 0 24 24\" fill=\"currentColor\" stroke=\"none\"><circle cx=\"12\" cy=\"12\" r=\"12\"></circle></svg><span>{}</span></div>",
                escape_html(&t("friends.inVoice"))
            )
        } else {
            String::new()
        },
        msg = escape_html(&t("friends.message")),
        join = if in_room {
            format!(
                "<button class=\"icon-btn sm friend-action-join\" style=\"display: flex; align-items: center; justify-content: center;\" data-act=\"join\" title=\"{}\">{SVG_JOIN}</button>",
                escape_html(&t("friends.joinRoom"))
            )
        } else {
            String::new()
        },
        muted_cls = if f.is_muted { "is-on" } else { "" },
        mute_title = escape_html(&t(if f.is_muted { "profile.unmute" } else { "profile.mute" })),
        mute_svg = if f.is_muted { SVG_MUTED } else { SVG_SOUND },
        remove = escape_html(&t("profile.removeFriend")),
    )
}

pub fn render_friends() {
    let (Some(flist), Some(badge), Some(invites)) = (dom::by_id("friends-list"), dom::by_id("invite-badge"), dom::by_id("invites-list")) else {
        return;
    };
    ensure_bound();
    let (requests, friends) = state::with(|s| (s.friend_requests.clone(), s.friends.clone()));
    if requests.is_empty() {
        dom::set_display(&badge, "none");
    } else {
        dom::set_display(&badge, "flex");
        dom::set_text(&badge, &requests.len().to_string());
    }
    if requests.is_empty() {
        invites.set_inner_html(&format!("<li class=\"muted\" style=\"text-align: center; padding: 12px;\">{}</li>", t("invites.empty")));
    } else {
        invites.set_inner_html(
            &requests
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    format!(
                        r#"<li class="invite-item"><div style="font-size: 13px;"><b>{}</b><br><span class="muted">{}</span></div>
<div class="invite-actions">
<button class="icon-btn sm" style="background: rgba(16, 185, 129, 0.2); color: #6ee7b7; border-color: rgba(16, 185, 129, 0.3);" data-invite-act="accept" data-idx="{i}" title="Kabul Et">✓</button>
<button class="icon-btn sm" style="background: rgba(239, 68, 68, 0.2); color: #fca5a5; border-color: rgba(239, 68, 68, 0.3);" data-invite-act="reject" data-idx="{i}" title="Reddet">✕</button>
</div></li>"#,
                        escape_html(&r.name),
                        escape_html(&r.id)
                    )
                })
                .collect::<String>(),
        );
    }
    if friends.is_empty() {
        flist.set_inner_html(&format!(
            r#"<li class="muted menu-empty-friends"><span data-i18n="menu.noFriends">{}</span>
<button type="button" class="menu-empty-friends-cta" data-act="add-friend" data-i18n="menu.addFriend">{}</button></li>"#,
            escape_html(&t("menu.noFriends")),
            escape_html(&t("menu.addFriend"))
        ));
    } else {
        flist.set_inner_html("");
        for (fid, f) in &friends {
            let li = dom::create("li");
            li.set_class_name("friend-item");
            let status = crate::shell::status::status_of(fid);
            dom::set_attr(&li, "data-fid", fid);
            dom::set_attr(&li, "data-online", if status != "offline" { "1" } else { "0" });
            dom::set_attr(&li, "data-status", &status);
            dom::set_attr(&li, "data-muted", if f.is_muted { "1" } else { "0" });
            dom::set_attr(&li, "data-temp", if f.temporary { "1" } else { "0" });
            li.set_inner_html(&friend_row(fid, f));
            let _ = flist.append_child(&li);
        }
    }
    update_friends_list_cap();
    crate::shell::core::on_friends_rendered();
}

fn update_friends_list_cap() {
    let Some(list) = dom::by_id("friends-list") else { return };
    let items = dom::qsa_in(&list, ".friend-item");
    if items.is_empty() {
        let _ = list.style().remove_property("--friends-list-cap");
        return;
    }
    let total: f64 = items
        .iter()
        .take(FRIENDS_VISIBLE_MAX)
        .map(|i| dom::rect(i).height() + dom::computed_style(i, "margin-bottom").trim_end_matches("px").parse::<f64>().unwrap_or(0.0))
        .sum();
    if total == 0.0 {
        return;
    }
    let next = format!("{}px", total.ceil());
    if list.style().get_property_value("--friends-list-cap").unwrap_or_default() != next {
        let _ = list.style().set_property("--friends-list-cap", &next);
    }
    if OBSERVING.with(|o| o.get()) {
        return;
    }
    let Some(section) = dom::closest_el(&list, ".menu-friends-section") else { return };
    OBSERVING.with(|o| o.set(true));
    let cb = wasm_bindgen::closure::Closure::<dyn FnMut(js_sys::Array)>::new(|entries: js_sys::Array| {
        let w = entries.get(0).dyn_into::<web_sys::ResizeObserverEntry>().map(|e| e.content_rect().width()).unwrap_or(0.0);
        if (w - PANEL_WIDTH.with(|p| p.get())).abs() < 1.0 {
            return;
        }
        PANEL_WIDTH.with(|p| p.set(w));
        update_friends_list_cap();
    });
    if let Ok(obs) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
        obs.observe(&section);
    }
    cb.forget();
}

/// Friend profile card anchored to the avatar (js/profile.js replaced the
/// old profile modal).
pub fn show_friend_profile(fid: &str, anchor: Option<web_sys::Element>) {
    let a = anchor.map(crate::shell::ui::Anchor::El).unwrap_or(crate::shell::ui::Anchor::Center);
    crate::shell::profile::show_friend(fid, a);
}

pub fn toggle_mute_friend(fid: &str) {
    let ok = state::with_mut(|s| match s.friends.get_mut(fid) {
        Some(f) => {
            f.is_muted = !f.is_muted;
            true
        }
        None => false,
    });
    if ok {
        crate::accounts::save_profile();
    }
}

pub async fn remove_friend(id: &str) {
    if modals::confirm("⚠️ Arkadaşlıktan Çıkar", "Bu kişiyi arkadaşlıktan çıkarmak istediğine emin misin?").await {
        state::with_mut(|s| {
            s.friends.shift_remove(id);
        });
        crate::accounts::save_profile();
        if let Some(c) = state::global_mqtt() {
            c.unsubscribe(&format!("teamsync/user/{id}/presence"));
        }
    }
}

fn publish_join_event(target: &str, payload: &Value) -> bool {
    if !is_persistent_friend_id(target) {
        return false;
    }
    match state::global_mqtt() {
        Some(c) if c.connected() => {
            c.publish(&format!("teamsync/user/{target}/events"), &payload.to_string(), crate::mqtt::PubOpts::QOS1);
            true
        }
        _ => false,
    }
}

/// Asks a friend who is in a room to let us in (retried 8× every 1.5 s;
/// only the answer to THIS request may auto-join us).
pub fn request_join_room(fid: &str) {
    if !is_persistent_friend_id(fid) {
        warn_stale(fid);
        return;
    }
    if !state::global_mqtt().is_some_and(|c| c.connected()) {
        toast::show(&t("toast.waitingForConnection"), Kind::Warn);
        return;
    }
    let req = state::with(|s| json!({ "type": "room_join_request", "id": s.friend_id, "name": s.my_name }));
    state::with_mut(|s| s.pending_join_target = Some((fid.to_string(), dom::now())));
    let attempts = std::rc::Rc::new(Cell::new(0u32));
    let target = fid.to_string();
    let publish = move || {
        let n = attempts.get();
        attempts.set(n + 1);
        if n >= 8 || !publish_join_event(&target, &req) {
            if n + 1 >= 8 {
                JOIN_RETRY.with(|r| r.clear());
            }
        }
    };
    publish();
    JOIN_RETRY.with(|r| r.set(1500, publish));
    toast::show(&t("toast.joinRequestSent"), Kind::Info);
    JOIN_ANSWER_TIMER.with(|tm| {
        tm.set(40000, || {
            JOIN_RETRY.with(|r| r.clear());
            state::with_mut(|s| s.pending_join_target = None);
            toast::show(&t("toast.joinRequestNoResponse"), Kind::Warn);
        })
    });
}

pub fn stop_join_request_timers() {
    JOIN_RETRY.with(|r| r.clear());
    JOIN_ANSWER_TIMER.with(|t| t.clear());
}

/// Incoming "let me join" card (auto-declined after 30 s).
pub fn show_join_request_note(id: &str, name: &str) {
    PENDING_JOIN_REQ.with(|p| *p.borrow_mut() = Some((id.to_string(), name.to_string())));
    dom::set_text_id("join-req-name", name);
    let Some(note) = dom::by_id("join-request-note") else { return };
    dom::remove_class(&note, "hidden");
    if let Some(bar) = dom::by_id("join-req-timer-bar") {
        dom::set_style(&bar, "transition", "none");
        dom::set_style(&bar, "width", "100%");
        let _ = bar.offset_width();
        dom::set_style(&bar, "transition", &format!("width {JOIN_REQ_TIMEOUT_MS}ms linear"));
        dom::set_style(&bar, "width", "0%");
    }
    JOIN_REQ_TIMER.with(|tm| {
        tm.set(JOIN_REQ_TIMEOUT_MS, || {
            decline_pending_join();
            close_join_request_note();
        })
    });
}

fn decline_pending_join() {
    if let Some((id, _)) = PENDING_JOIN_REQ.with(|p| p.borrow().clone()) {
        let msg = state::with(|s| json!({ "type": "room_join_declined", "id": s.friend_id, "name": s.my_name }));
        publish_join_event(&id, &msg);
    }
}

pub fn close_join_request_note() {
    JOIN_REQ_TIMER.with(|t| t.clear());
    dom::hide_id("join-request-note");
    PENDING_JOIN_REQ.with(|p| *p.borrow_mut() = None);
}

pub fn accept_invite(idx: usize) {
    let Some(req) = state::with(|s| s.friend_requests.get(idx).cloned()) else { return };
    if req.id.is_empty() {
        return;
    }
    state::with_mut(|s| {
        s.friends.insert(req.id.clone(), Friend { name: req.name.clone(), ..Default::default() });
        s.friend_requests.remove(idx);
    });
    crate::accounts::save_profile();
    let from = req.id.clone();
    dom::spawn(async move {
        crate::presence::friend_request_rpc("respond_friend_request", json!({ "p_from": from, "p_accept": true })).await;
    });
    if let Some(c) = state::global_mqtt().filter(|c| c.connected()) {
        let msg = state::with(|s| json!({ "type": "friend_accepted", "id": s.friend_id, "name": s.my_name }));
        c.publish(&format!("teamsync/user/{}/events", req.id), &msg.to_string(), crate::mqtt::PubOpts::QOS1);
        c.subscribe(&format!("teamsync/user/{}/presence", req.id), 0);
    }
    toast::show(&format!("{} {}", req.name, t("toast.becameFriends")), Kind::Ok);
}

pub fn reject_invite(idx: usize) {
    let Some(req) = state::with(|s| s.friend_requests.get(idx).cloned()) else { return };
    state::with_mut(|s| {
        s.friend_requests.remove(idx);
    });
    crate::accounts::save_profile();
    dom::spawn(async move {
        crate::presence::friend_request_rpc("respond_friend_request", json!({ "p_from": req.id, "p_accept": false })).await;
    });
}

/// Invites an online friend into the current room (max 1 per 5 s).
pub fn send_server_invite(fid: &str) {
    if !is_persistent_friend_id(fid) {
        warn_stale(fid);
        return;
    }
    let now = dom::now();
    let remaining = 5000.0 - (now - LAST_INVITE_SENT.with(|l| l.get()));
    if remaining > 0.0 {
        toast::show(&format!("{} {} {}", t("toast.inviteRateLimitedPrefix"), (remaining / 1000.0).ceil(), t("toast.inviteRateLimitedSuffix")), Kind::Warn);
        return;
    }
    match state::global_mqtt() {
        Some(c) if c.connected() => {
            LAST_INVITE_SENT.with(|l| l.set(now));
            let msg = state::with(|s| json!({ "type": "server_invite_received", "id": s.friend_id, "name": s.my_name, "roomId": s.room, "password": s.password }));
            c.publish(&format!("teamsync/user/{fid}/events"), &msg.to_string(), crate::mqtt::PubOpts::default());
            toast::show(&t("toast.inviteSent"), Kind::Ok);
        }
        _ => toast::show(&t("toast.connectionIssue"), Kind::Warn),
    }
}

pub fn render_server_friends() {
    let Some(list) = dom::by_id("server-friends-list") else { return };
    let (friends, room) = state::with(|s| (s.friends.clone(), s.room.clone()));
    let rows: String = friends
        .iter()
        .filter(|(_, f)| f.online && !(f.room.as_deref() == Some(room.as_str()) && !room.is_empty()))
        .map(|(fid, f)| {
            format!(
                r#"<li class="friend-item" data-fid="{}"><div class="friend-info"><div class="friend-status online"></div><div><b>{}</b></div></div>
<div class="friend-actions"><button class="btn-pri btn-sm" style="padding: 6px 12px; border-radius: 6px; cursor:pointer;" data-invite-friend="{}">Davet Et</button></div></li>"#,
                escape_html(fid),
                escape_html(&f.name),
                escape_html(fid)
            )
        })
        .collect();
    if friends.values().all(|f| !f.online) {
        list.set_inner_html("<li class=\"muted\" style=\"text-align: center; padding: 16px;\">Şu an çevrimiçi arkadaşın yok.</li>");
    } else if rows.is_empty() {
        list.set_inner_html("<li class=\"muted\" style=\"text-align: center; padding: 16px;\">Davet edilecek arkadaş bulunamadı.</li>");
    } else {
        list.set_inner_html(&rows);
    }
}

pub async fn add_friend_clicked() {
    let target = dom::value("friend-id-input").trim().to_uppercase();
    let fail = |key: &str| {
        crate::shell::friends::add_friend_error(&t(key));
        if !dom::by_id("add-friend-msg").is_some_and(|m| m.offset_parent().is_some()) {
            toast::show(&t(key), Kind::Warn);
        }
    };
    if target.is_empty() || target == state::friend_id() || !crate::util::is_valid_friend_event_id(&target) {
        return fail("friends.errorValidId");
    }
    if state::is_friend(&target) {
        return fail("friends.errorAlreadyFriend");
    }
    let Some(btn) = dom::by_id_as::<web_sys::HtmlButtonElement>("btn-add-friend") else { return };
    if btn.disabled() {
        return;
    }
    btn.set_disabled(true);
    let err = crate::presence::deliver_friend_request(&target).await;
    btn.set_disabled(false);
    match err.as_deref() {
        Some("toast.waitingForConnection") => toast::show(&t("toast.waitingForConnection"), Kind::Warn),
        Some(k) => fail(k),
        None => {
            toast::show(&t("toast.friendRequestSent"), Kind::Ok);
            dom::set_value("friend-id-input", "");
            dom::hide_id("step-add-friend");
            dom::show_id("step-action");
            if let Some(c) = dom::qs(".login-card") {
                dom::add_class(&c, "expanded");
            }
        }
    }
}

pub fn bind() {
    dom::on_click("btn-show-add-friend", |_| {
        dom::hide_id("step-action");
        if let Some(c) = dom::qs(".login-card") {
            dom::remove_class(&c, "expanded");
        }
        dom::show_id("step-add-friend");
    });
    dom::on_click("btn-show-invites", |_| dom::show_id("invites-modal"));
    dom::on_click("invites-close", |_| dom::hide_id("invites-modal"));
    dom::on_click("btn-add-friend", |_| dom::spawn(add_friend_clicked()));
    dom::on_click("join-req-accept", |_| {
        if let Some((target, _)) = PENDING_JOIN_REQ.with(|p| p.borrow().clone()) {
            let (room, pw, fid, name) = state::with(|s| (s.room.clone(), s.password.clone(), s.friend_id.clone(), s.my_name.clone()));
            if !room.is_empty() {
                let resp = json!({ "type": "room_join_accepted", "id": fid, "name": name, "roomId": room, "password": pw });
                publish_join_event(&target, &resp);
                for d in [500, 1500] {
                    let (t2, r2) = (target.clone(), resp.clone());
                    dom::set_timeout(d, move || {
                        publish_join_event(&t2, &r2);
                    });
                }
            }
        }
        close_join_request_note();
    });
    dom::on_click("join-req-deny", |_| {
        JOIN_RETRY.with(|r| r.clear());
        decline_pending_join();
        close_join_request_note();
    });
    dom::on_click("btn-show-server-invites", |_| {
        render_server_friends();
        dom::show_id("server-invites-modal");
    });
    dom::on_click("server-invites-close", |_| dom::hide_id("server-invites-modal"));
    if let Some(list) = dom::by_id("server-friends-list") {
        dom::on_el(&list, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-invite-friend]") {
                send_server_invite(&b.get_attribute("data-invite-friend").unwrap_or_default());
            }
        });
    }
}

pub fn has_pending_join_request() -> bool {
    PENDING_JOIN_REQ.with(|p| p.borrow().is_some())
}
