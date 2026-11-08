//! Room lifecycle: the "connecting…" operation modal, starting a room
//! (create or join), and leaving it (`disconnectApp`).

use crate::dom;
use crate::i18n::{t, tv};
use crate::state;
use crate::storage;
use crate::toast::{self, Kind};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct Operation {
    pub join: bool,
    pub cancelled: Cell<bool>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Rc<Operation>>> = const { RefCell::new(None) };
    static IPC_ATTACHED: Cell<bool> = const { Cell::new(false) };
    static UI_BOUND: Cell<bool> = const { Cell::new(false) };
}

pub fn begin_operation(join: bool, label: &str) -> Rc<Operation> {
    if let Some(prev) = ACTIVE.with(|a| a.borrow().clone()) {
        prev.cancelled.set(true);
    }
    let op = Rc::new(Operation { join, cancelled: Cell::new(false) });
    ACTIVE.with(|a| *a.borrow_mut() = Some(op.clone()));
    dom::set_text_id("room-operation-title", &if join { tv("room.joiningTitle", &[("room", &label)]) } else { tv("room.creatingTitle", &[("room", &label)]) });
    dom::set_text_id("room-operation-detail", &t(if join { "room.joiningDetail" } else { "room.creatingDetail" }));
    dom::show_id("room-operation-modal");
    if let Some(cancel) = dom::by_id_as::<web_sys::HtmlElement>("room-operation-cancel") {
        let op2 = op.clone();
        let cb = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
            if !ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, &op2))) {
                return;
            }
            op2.cancelled.set(true);
            let jt = state::with_mut(|s| {
                s.is_joining = false;
                std::mem::take(&mut s.join_timeout)
            });
            dom::clear_timeout(jt);
            finish_operation(&op2);
            disconnect_app();
            if let Some(b) = dom::by_id_as::<web_sys::HtmlButtonElement>("btn-join") {
                b.set_text_content(Some(&t("common.join")));
                b.set_disabled(false);
            }
            dom::hide_id("step-action");
            dom::show_id(if op2.join { "step-join" } else { "step-create" });
        });
        cancel.set_onclick(Some(wasm_bindgen::JsCast::unchecked_ref(cb.as_ref())));
        cb.forget();
    }
    op
}

pub fn finish_operation(op: &Rc<Operation>) {
    if !ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, op))) {
        return;
    }
    dom::hide_id("room-operation-modal");
    ACTIVE.with(|a| *a.borrow_mut() = None);
}

pub fn finish_active_operation() {
    if let Some(op) = ACTIVE.with(|a| a.borrow().clone()) {
        finish_operation(&op);
    }
}

fn was_cancelled(op: &Option<Rc<Operation>>) -> bool {
    match op {
        Some(o) if o.cancelled.get() => {
            disconnect_app();
            true
        }
        _ => false,
    }
}

pub fn set_conn_status(connected: bool) {
    dom::class_id("conn", "on", connected);
}

pub struct StartOptions {
    pub room_id: String,
    pub password: String,
    pub ptt: bool,
    pub server_name: String,
    pub joining: bool,
    pub sfw: bool,
    pub game_mode: bool,
    pub relay: bool,
}

fn has_custom_turn() -> bool {
    let (url, user, pass) = crate::ice::custom_turn();
    url.starts_with("http") || (!url.is_empty() && !user.is_empty() && !pass.is_empty())
}

/// Starts (or joins) a room. Also the entry point for friend-group calls,
/// server voice channels and direct calls (the old `window.TSRoom.start`).
pub async fn start_app(o: StartOptions, op: Option<Rc<Operation>>) -> bool {
    let room_id = o.room_id.to_lowercase();
    let mut relay = o.relay;
    if relay && !has_custom_turn() {
        relay = false;
        toast::show(&t("toast.relayModeNeedsTurn"), Kind::Warn);
    }
    state::with_mut(|s| {
        s.use_relay = relay;
        s.sfw_mode = o.sfw;
        s.sfw_chat_ban_enabled = false;
        s.sfw_chat_ban_threshold = 3;
        s.chat_banned_ids.clear();
        s.chat_violation_counts.clear();
        s.game_mode = o.game_mode;
    });
    if o.sfw {
        toast::show(&t("toast.aiModelsLoading"), Kind::Info);
        crate::chat::load_ai_filter_async().await;
        if was_cancelled(&op) {
            return false;
        }
    }
    dom::hide_id("login");
    crate::bridge::set_voice_session(true);
    let founder = !o.joining;
    let bans = if founder { crate::moderation::load_room_bans(&room_id) } else { Default::default() };
    state::with_mut(|s| {
        s.room = room_id.clone();
        s.password = o.password.clone();
        s.use_ai = storage::get(crate::settings::USER_NOISE_SUPPRESSION_KEY).as_deref() != Some("0");
        s.ptt_mode = o.ptt;
        s.is_room_founder = founder;
        s.friends_only_mode = false;
        s.moderators.clear();
        s.server_muted_ids.clear();
        s.server_muted = false;
        s.banned_ids = bans;
        s.founder_id = if founder { Some(s.my_id.clone()) } else { None };
        s.joined_at = dom::now();
    });
    crate::users::update_founder_menu_visibility();

    let result: Result<(), String> = async {
        let key = crate::crypto::setup_room_key(&o.password).await;
        state::with_mut(|s| s.crypto_key = key);
        if was_cancelled(&op) {
            return Err(String::new());
        }
        dom::spawn(crate::ice::detect_tunnel_interference());
        // TURN preparation runs in the background; it must not delay entering.
        dom::spawn(crate::ice::refresh_dynamic_turn());
        dom::spawn(crate::ice::resolve_turn_hosts_via_doh());
        crate::audio::setup_local_audio(Default::default()).await;
        if was_cancelled(&op) {
            return Err(String::new());
        }
        if !UI_BOUND.with(|b| b.get()) {
            crate::bind::bind_ui();
            crate::files::init_file_transfer();
            crate::audio::setup_vu_meter();
            crate::audio::setup_device_list().await;
            if was_cancelled(&op) {
                return Err(String::new());
            }
            UI_BOUND.with(|b| b.set(true));
        }
        if founder {
            dom::hide_id("login");
            dom::show_id("app");
            if let Some(tb) = dom::qs(".top-bar") {
                dom::set_display(&tb, "flex");
            }
        }
        let sfw = state::with(|s| s.sfw_mode);
        let shown = if sfw { teamsync_core::filter::censor(&o.server_name) } else { o.server_name.clone() };
        let locked = state::with(|s| s.crypto_key.is_some());
        state::with_mut(|s| s.room_name = Some(shown.clone()));
        dom::set_text_id("room-title", &format!("# {shown}{}", if locked { " 🔒" } else { "" }));
        dom::set_text_id("display-server-id", &room_id);
        let (name, avatar, my_id) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone(), s.my_id.clone()));
        crate::users::add_user(crate::users::UserRow {
            id: "self".into(),
            name: format!("{name} ({})", t("common.you")),
            mic: true,
            deaf: false,
            sharing: false,
            is_self: true,
            ip: String::new(),
            avatar,
            is_founder: founder,
        });
        crate::bridge::start_discovery(&my_id, &name, &room_id);
        crate::signaling::setup_internet_signaling(&room_id, &my_id);
        if !IPC_ATTACHED.with(|a| a.replace(true)) {
            crate::bridge::listen("peer-discovered", |p| {
                let Some(v) = crate::js::from_js::<serde_json::Value>(p) else { return };
                let d = crate::rtc::Discovered {
                    id: v["id"].as_str().unwrap_or("").into(),
                    name: v["name"].as_str().unwrap_or("").into(),
                    ip: v["ip"].as_str().unwrap_or("").into(),
                    avatar: None,
                    is_founder: false,
                    is_moderator: false,
                    friend_id: None,
                    joined_at: 0.0,
                };
                dom::spawn(crate::rtc::handle_peer_discovered(d));
            });
            crate::bridge::listen("udp-signal", |p| {
                let Some(v) = crate::js::from_js::<serde_json::Value>(p) else { return };
                crate::rtc::handle_signal(v["id"].as_str().unwrap_or(""), v["ip"].as_str().unwrap_or(""), v["signal"].clone());
            });
        }
        if o.ptt {
            crate::mic::apply_ptt_mode(true);
        }
        set_conn_status(true);
        Ok(())
    }
    .await;
    match result {
        Ok(()) => true,
        Err(e) if e.is_empty() => false,
        Err(e) => {
            if let Some(op) = &op {
                finish_operation(op);
            }
            crate::modals::alert(&format!("{}: {e}", t("alert.error")));
            disconnect_app();
            false
        }
    }
}

async fn join_clicked() {
    dom::hide_id("error-modal");
    let room_id = dom::value("join-id").trim().to_lowercase();
    if room_id.is_empty() {
        crate::modals::alert(&t("alert.serverIdRequired"));
        return;
    }
    let Some(btn) = dom::by_id_as::<web_sys::HtmlButtonElement>("btn-join") else { return };
    let original = btn.text_content().unwrap_or_default();
    btn.set_text_content(Some("Aranıyor..."));
    btn.set_disabled(true);
    state::with_mut(|s| s.is_joining = true);
    let op = begin_operation(true, &room_id);
    let started = start_app(
        StartOptions {
            room_id: room_id.clone(),
            password: dom::value("join-password"),
            ptt: storage::get("teamsync_ptt_enabled").as_deref() == Some("1"),
            server_name: format!("Sunucu {room_id}"),
            joining: true,
            sfw: false,
            game_mode: false,
            relay: dom::checked("join-useRelay"),
        },
        Some(op.clone()),
    )
    .await;
    if !started || op.cancelled.get() {
        btn.set_text_content(Some(&original));
        btn.set_disabled(false);
        return;
    }
    // Nobody found within 15 s → no such room (or timed out).
    let old = state::with_mut(|s| std::mem::take(&mut s.join_timeout));
    dom::clear_timeout(old);
    let tid = dom::set_timeout(15000, move || {
        btn.set_text_content(Some(&original));
        btn.set_disabled(false);
        let (joining, room, peers) = state::with(|s| (s.is_joining, s.room.clone(), s.peers.len()));
        if !joining || room != room_id {
            return;
        }
        if peers == 0 {
            finish_operation(&op);
            disconnect_app();
            dom::set_text_id("error-text", "Böyle bir sunucu bulunamadı veya bağlantı zaman aşımına uğradı. Lütfen ID'yi kontrol edin.");
            dom::show_id("error-modal");
        }
    });
    state::with_mut(|s| s.join_timeout = tid);
}

async fn create_clicked() {
    dom::hide_id("error-modal");
    let jt = state::with_mut(|s| {
        s.is_joining = false;
        std::mem::take(&mut s.join_timeout)
    });
    dom::clear_timeout(jt);
    let name = {
        let n = dom::value("create-name").trim().to_string();
        if n.is_empty() {
            "Oyun Odası".to_string()
        } else {
            n
        }
    };
    let room_id = format!("ts-{}", crate::util::uuid());
    let sfw = dom::checked("create-useSFW");
    if sfw && teamsync_core::filter::is_profane(&name) {
        toast::show(&t("toast.familyFriendlyPartyName"), Kind::Danger);
        return;
    }
    let bitrate = dom::value("create-bitrate").parse::<u32>().ok().filter(|b| *b > 0).unwrap_or(128);
    state::with_mut(|s| s.audio_bitrate = bitrate);
    let op = begin_operation(false, &name);
    let started = start_app(
        StartOptions {
            room_id,
            password: dom::value("create-password"),
            ptt: storage::get("teamsync_ptt_enabled").as_deref() == Some("1"),
            server_name: name,
            joining: false,
            sfw,
            game_mode: dom::checked("create-gameMode"),
            relay: dom::checked("create-useRelay"),
        },
        Some(op.clone()),
    )
    .await;
    if started && !op.cancelled.get() {
        finish_operation(&op);
    }
}

pub fn bind() {
    dom::on_click("btn-join", |_| dom::spawn(join_clicked()));
    dom::on_click("btn-create", |_| dom::spawn(create_clicked()));
    dom::on_click("btn-show-join", |_| {
        dom::hide_id("step-action");
        if let Some(c) = dom::qs(".login-card") {
            dom::remove_class(&c, "expanded");
        }
        dom::show_id("step-join");
    });
    dom::on_click("btn-show-create", |_| {
        dom::hide_id("error-modal");
        dom::hide_id("step-action");
        if let Some(c) = dom::qs(".login-card") {
            dom::remove_class(&c, "expanded");
        }
        dom::show_id("step-create");
    });
    for btn in dom::qsa(".btn-back") {
        dom::on_el(&btn, "click", |_| {
            for id in ["step-join", "step-create", "step-add-friend"] {
                dom::hide_id(id);
            }
            dom::show_id("step-action");
            if let Some(c) = dom::qs(".login-card") {
                dom::add_class(&c, "expanded");
            }
        });
    }
    dom::on_click("btn-copy-id", |_| {
        let id = dom::by_id("display-server-id").map(|e| dom::text_of(&e)).unwrap_or_default();
        let p = dom::copy_to_clipboard(&id);
        dom::spawn(async move {
            if crate::js::await_promise(p).await.is_ok() {
                toast::show(&format!("{}{id}", t("toast.idCopiedWithValue")), Kind::Ok);
            }
        });
    });
}

/// Leaves the room and returns to the start screen.
pub fn disconnect_app() {
    crate::activities::shared_browser::reset_state();
    if state::with(|s| s.is_recording) {
        crate::screen::stop_recording();
    }
    let (local, screen, processed) = state::with(|s| (s.local_stream.clone(), s.screen_stream.clone(), s.processed_stream.clone()));
    for st in [local, screen, processed].into_iter().flatten() {
        crate::audio::stop_stream(&st);
    }
    if let Some(tb) = dom::qs(".top-bar") {
        dom::set_display(&tb, "none");
    }
    crate::audio::teardown_local_audio();
    crate::bridge::stop_discovery();
    for (id, _) in state::peers() {
        crate::rtc::remove_peer(&id);
    }
    state::with_mut(|s| {
        s.peers.clear();
        s.speaking_peers.clear();
        s.room_presence_of.clear();
        s.incoming_dm_files.clear();
        s.room_files.clear();
    });
    dom::set_html_id("users", "");
    dom::set_html_id("msgs", "");
    crate::shell::tiles::clear();
    crate::chat::reset_after_leave();
    for c in dom::qsa(".vcard") {
        dom::add_class(&c, "hidden");
    }
    crate::activities::whiteboard::reset();
    if dom::by_id("empty-state").is_none() {
        if let Some(grid) = dom::by_id("grid") {
            let empty = dom::create("div");
            empty.set_id("empty-state");
            empty.set_class_name("empty");
            empty.set_inner_html(&format!(
                r#"<h2><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-3px;"><circle cx="12" cy="12" r="2"></circle><path d="M16.24 7.76a6 6 0 0 1 0 8.49"></path><path d="M7.76 16.24a6 6 0 0 1 0-8.49"></path><path d="M19.07 4.93a10 10 0 0 1 0 14.14"></path><path d="M4.93 19.07a10 10 0 0 1 0-14.14"></path></svg> <span data-i18n="room.waiting">{}</span></h2><p data-i18n="room.waitingDesc">{}</p>"#,
                dom::esc(&t("room.waiting")),
                dom::esc(&t("room.waitingDesc"))
            ));
            let _ = grid.prepend_with_node_1(&empty);
        }
    }
    if state::with(|s| s.ptt_mode) {
        crate::bridge::unregister_ptt();
    }
    crate::signaling::stop();
    state::with_mut(|s| {
        s.room.clear();
        s.join_acceptance_room = None;
        s.moderators.clear();
        s.server_muted_ids.clear();
        s.banned_ids.clear();
        s.server_muted = false;
        s.founder_id = None;
    });
    crate::bridge::set_voice_session(false);
    crate::friends::close_join_request_note();
    crate::friends::stop_join_request_timers();
    dom::hide_id("founder-settings");
    dom::hide_id("app");
    dom::show_id("login");
    for id in ["step-name", "step-join", "step-create", "step-add-friend"] {
        dom::hide_id(id);
    }
    dom::show_id("step-action");
    if let Some(c) = dom::qs(".login-card") {
        dom::add_class(&c, "expanded");
    }
    crate::friends::render_friends();
}

pub fn in_room() -> bool {
    state::with(|s| !s.room.is_empty())
}
