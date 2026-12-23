//! Room UI bindings (port of bindUI, renderer.js L10886-11453): voice
//! controls, settings/founder panels, focus controls and room shortcuts.

use crate::i18n::t;
use crate::moderation::{self, can_moderate_target, is_peer_moderator};
use crate::shell::ui::icon;
use crate::{audio, chat, dom, focus, mic, rtc, settings, sounds, state, storage, toast, users, volume};
use serde_json::json;
use wasm_bindgen::JsCast;
use web_sys::{Event, HtmlInputElement, HtmlSelectElement};

fn input_of(e: &Event) -> Option<HtmlInputElement> {
    e.target().and_then(|t| t.dyn_into().ok())
}

const MIC_THRESHOLD_KEY: &str = "teamsync_mic_threshold";

pub fn bind_ui() {
    if let Some(th) = dom::input("mic-thresh") {
        // Kaydırıcı gerçek eşikten başlar (eskiden 20 gösterip eşik 3'tü).
        if let Some(v) = storage::get(MIC_THRESHOLD_KEY).and_then(|v| v.parse().ok()).filter(|v| (0.0..=100.0).contains(v)) {
            state::with_mut(|s| s.mic_threshold = v);
        }
        th.set_value(&state::with(|s| s.mic_threshold).to_string());
        dom::on_el(&th, "input", |e| {
            if let Some(v) = input_of(&e).and_then(|i| i.value().parse::<f64>().ok()) {
                state::with_mut(|s| s.mic_threshold = v);
                storage::set(MIC_THRESHOLD_KEY, &v.to_string());
            }
        });
    }
    if let Some(es) = dom::input("echo-shield") {
        let on = storage::get("teamsync_echo_shield").as_deref() == Some("1");
        audio::set_echo_shield(on);
        es.set_checked(on);
        let e2 = es.clone();
        dom::on_el(&es, "change", move |_| {
            let on = e2.checked();
            audio::set_echo_shield(on);
            storage::set("teamsync_echo_shield", if on { "1" } else { "0" });
            toast::info(&t(if on { "toast.echoShieldOn" } else { "toast.echoShieldOff" }));
        });
    }

    dom::on_click("mic", |_| mic::on_mic_button());
    dom::on_click("deaf", |_| mic::toggle_deafen());
    dom::on_click("share", |_| {
        dom::spawn(async {
            if state::with(|s| s.is_sharing) {
                crate::screen::stop_screen_share();
                sounds::play("off");
            } else if !crate::screen::is_share_starting() {
                crate::screen::show_share_modal().await;
                sounds::play("on");
            }
        })
    });
    dom::on_click("rec", |_| {
        if state::with(|s| s.is_recording) {
            crate::screen::stop_recording();
            sounds::play("off");
        } else {
            crate::screen::start_recording();
            sounds::play("on");
        }
    });
    dom::on_click("vol", |_| {
        if let Some(p) = dom::by_id("volpop") {
            dom::toggle_class(&p, "hidden", !dom::has_class(&p, "hidden"));
        }
    });
    if let Some(vs) = dom::by_id("volslider") {
        dom::on_el(&vs, "input", |e| {
            if let Some(i) = input_of(&e) {
                settings::apply_speaker_volume(i.value().parse().unwrap_or(100.0), true);
            }
        });
    }
    dom::on_click("share-cancel", |_| dom::class_id("share-modal", "hidden", true));

    dom::on_click("settings", |_| {
        dom::class_id("settings-modal", "hidden", false);
        dom::set_value("turn-url", &storage::get_or("teamsync_turn_url", ""));
        dom::set_value("turn-user", &storage::get_or("teamsync_turn_user", ""));
        dom::set_value("turn-pass", &storage::get_or("teamsync_turn_pass", ""));
        dom::set_checked("settings-ptt", storage::get("teamsync_ptt_enabled").as_deref() == Some("1"));
        dom::spawn(async {
            let on = crate::bridge::get_hardware_acceleration().await;
            dom::set_checked("settings-hwaccel", on);
        });
    });
    if let Some(hw) = dom::by_id("settings-hwaccel") {
        dom::on_el(&hw, "change", |e| {
            if let Some(i) = input_of(&e) {
                let on = i.checked();
                dom::spawn(async move {
                    crate::bridge::set_hardware_acceleration(on).await;
                });
                toast::info(&t("settings.hwSaved"));
            }
        });
    }

    dom::on_click("founder-settings", |_| render_founder_panel());
    dom::on_click("founder-settings-close", |_| dom::class_id("founder-settings-modal", "hidden", true));
    bind_founder_toggles();

    dom::on_click("settings-save", |_| {
        for (k, id) in [("teamsync_turn_url", "turn-url"), ("teamsync_turn_user", "turn-user"), ("teamsync_turn_pass", "turn-pass")] {
            storage::set(k, dom::value(id).trim());
        }
        let ptt = dom::checked("settings-ptt");
        storage::set("teamsync_ptt_enabled", if ptt { "1" } else { "0" });
        // Applied live while in a room.
        if crate::room::in_room() {
            mic::apply_ptt_mode(ptt);
        }
        toast::ok(&t("settings.saved"));
        dom::class_id("settings-modal", "hidden", true);
    });
    dom::on_click("settings-close", |_| dom::class_id("settings-modal", "hidden", true));
    dom::on_click("leave", |_| dom::class_id("leave-modal", "hidden", false));
    dom::on_click("leave-cancel", |_| dom::class_id("leave-modal", "hidden", true));
    dom::on_click("leave-confirm", |_| {
        dom::class_id("leave-modal", "hidden", true);
        crate::room::disconnect_app();
    });
    dom::on_click("error-ok", |_| dom::class_id("error-modal", "hidden", true));

    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        if dom::event_target_el(&e).is_some_and(|t| matches!(t.tag_name().as_str(), "INPUT" | "TEXTAREA")) {
            return;
        }
        // M/D/C/S/R/F run only through the shortcut gate (crate::shortcuts);
        // this listener keeps Escape, which the gate never swallows.
        let Some(k) = dom::as_kb(&e) else { return };
        match k.code().as_str() {
            // Esc outside fullscreen (and with no modal open) leaves focus.
            "Escape" if focus::focused().is_some() && dom::document().fullscreen_element().is_none() => {
                if dom::qs(".modal:not(.hidden)").is_some() {
                    return;
                }
                if focus::is_locked() {
                    toast::info(&t("toast.focusLockedExit"));
                    return;
                }
                focus::exit_focus();
            }
            _ => {}
        }
    });

    dom::on_click("act-btn", |_| {
        rtc::broadcast(json!({ "type": "lobby-sync-request" }));
        crate::lobbies::update_activity_counts();
        let search = dom::input("activity-search");
        if let Some(s) = &search {
            s.set_value("");
        }
        focus::filter_activity_cards("");
        dom::class_id("activities-modal", "hidden", false);
        dom::raf(move || {
            if let Some(s) = search {
                let o = web_sys::FocusOptions::new();
                o.set_prevent_scroll(true);
                let _ = s.focus_with_options(&o);
            }
        });
    });
    dom::on_click("act-close", |_| dom::class_id("activities-modal", "hidden", true));

    // e.detail > 1 is the second click of a double click: swallow it so a
    // double click is one action, not "on + off".
    let single = |e: &Event| {
        e.stop_propagation();
        e.dyn_ref::<web_sys::UiEvent>().map(|u| u.detail()).unwrap_or(1) <= 1
    };
    dom::on_click("focus-lock-btn", move |e| {
        if !single(&e) {
            return;
        }
        let on = !focus::is_locked();
        focus::set_locked(on);
        toast::info(&t(if on { "toast.focusLockedOn" } else { "toast.focusLockedOff" }));
    });
    dom::on_click("focus-fullscreen-btn", move |e| {
        if single(&e) {
            focus::toggle_focus_fullscreen();
        }
    });
    dom::on_click("focus-exit-btn", move |e| {
        if !single(&e) {
            return;
        }
        if focus::is_locked() {
            toast::info(&t("toast.focusLockedExit"));
        } else if focus::is_minimized() {
            focus::restore_focus();
        } else {
            focus::minimize_focus();
        }
    });
    // Browser-driven fullscreen exit (Esc): resync button + layout both ways.
    dom::on_el(dom::document().as_ref(), "fullscreenchange", |_| {
        focus::update_fullscreen_btn();
        if dom::document().fullscreen_element().is_none() {
            focus::sync_focus_layout();
            dom::raf(focus::sync_focus_layout);
        }
    });
    dom::on_el(dom::window().as_ref(), "resize", |_| focus::sync_focus_layout());
    let cb = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(focus::sync_focus_layout);
    if let Ok(obs) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
        if let Some(a) = dom::by_id("focus-area") {
            obs.observe(&a);
        }
        if let Some(m) = dom::qs(".main") {
            obs.observe(&m);
        }
    }
    cb.forget();

    // Every static activity card is focusable from the start and lives in #grid.
    if let Some(grid) = dom::by_id("grid") {
        for id in ["wb-card", "wt-card", "sb-card", "uno-card", "poll-card", "lvs-card", "wheel-card", "namecity-card"] {
            if let Some(el) = dom::by_id(id) {
                if el.parent_element().as_ref() != Some(grid.as_ref()) {
                    let _ = grid.append_child(&el);
                }
                focus::make_card_focusable(&el);
            }
        }
    }
    chat::bind();
    crate::activities::init_ui();
}

fn refresh_sfw_chat_ban_settings() {
    let (founder, sfw, enabled) = state::with(|s| (s.is_room_founder, s.sfw_mode, s.sfw_chat_ban_enabled));
    dom::class_id("founder-sfw-chat-ban-settings", "hidden", !founder || !sfw);
    dom::set_checked("founder-sfw-chat-ban", enabled);
    dom::set_value("founder-sfw-chat-ban-threshold", &chat::sfw_chat_ban_threshold().to_string());
}

fn reopen_founder_panel() {
    render_founder_panel();
}

fn icon_label(name: &str, label: &str) -> String {
    format!(r#"<span style="display:inline-flex;align-items:center;gap:4px;">{}<span>{label}</span></span>"#, icon(name, 13))
}

/// "Yasaklananlar": yanlışlıkla yasaklanan kişi geri alınabilsin.
fn render_banned_list(founder: bool) {
    dom::remove_id("founder-banned-list");
    let people = if founder { moderation::banned_list() } else { Vec::new() };
    let Some(players) = dom::by_id("founder-player-list").filter(|_| !people.is_empty()) else { return };
    let host = dom::create("div");
    host.set_id("founder-banned-list");
    dom::set_attr(&host, "style", "margin-top:16px; display:flex; flex-direction:column; gap:8px;");
    let title = dom::create("div");
    dom::set_attr(&title, "style", "font-weight:bold; display:flex; align-items:center; gap:8px;");
    title.set_inner_html(&format!("{}<span>{}</span>", icon("ban", 16), dom::esc(&t("founder.bannedList"))));
    let _ = host.append_child(&title);
    for (id, name) in people {
        let row = dom::create("div");
        dom::set_attr(&row, "style", "display:flex; align-items:center; justify-content:space-between; gap:8px;");
        let label = dom::create("span");
        dom::set_text(&label, &if id.is_empty() { t("founder.bannedUnknown") } else { name });
        let b = small_btn(&dom::esc(&t("servers.unban")), "");
        dom::on_el(&b, "click", move |_| {
            moderation::unban(&id);
            reopen_founder_panel();
        });
        let _ = row.append_child(&label);
        let _ = row.append_child(&b);
        let _ = host.append_child(&row);
    }
    let _ = players.insert_adjacent_element("afterend", &host);
}

const MUTE_ICON: &str = r#"<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><line x1="1" y1="1" x2="23" y2="23"></line><path d="M9 9v3a3 3 0 0 0 5.12 2.12"></path><path d="M15 9.34V4a3 3 0 0 0-5.94-.6"></path><path d="M17 16.95A7 7 0 0 1 5 12v-2"></path><path d="M19 10v2a7 7 0 0 1-.11 1.23"></path><line x1="12" y1="19" x2="12" y2="23"></line><line x1="8" y1="23" x2="16" y2="23"></line></svg>"#;
const UNMUTE_ICON: &str = r#"<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"></path><path d="M19 10v2a7 7 0 0 1-14 0v-2"></path><line x1="12" y1="19" x2="12" y2="23"></line><line x1="8" y1="23" x2="16" y2="23"></line></svg>"#;
const KICK_ICON: &str = r#"<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"></path><polyline points="16 17 21 12 16 7"></polyline><line x1="21" y1="12" x2="9" y2="12"></line></svg>"#;

fn small_btn(html: &str, style: &str) -> web_sys::HtmlElement {
    let b = dom::create_with("button", "btn-sec btn-sm", html);
    dom::set_attr(&b, "style", &format!("padding:4px 8px; font-size:12px;{style}"));
    b
}

/// Founder / moderator panel; re-rendered after every action so toggles
/// show the current state.
fn render_founder_panel() {
    dom::class_id("founder-settings-modal", "hidden", false);
    let (friends_only, sfw, game, use_ai, founder, my_id) =
        state::with(|s| (s.friends_only_mode, s.sfw_mode, s.game_mode, s.use_ai, s.is_room_founder, s.my_id.clone()));
    dom::set_checked("founder-friends-only", friends_only);
    dom::set_checked("founder-sfw-mode", sfw);
    refresh_sfw_chat_ban_settings();
    dom::set_checked("founder-game-mode", game);
    dom::set_checked("founder-auto-host", state::with(|s| s.auto_host));
    dom::set_checked("founder-noise-suppression", use_ai);
    if let Some(b) = dom::by_id_as::<HtmlSelectElement>("founder-bitrate") {
        b.set_value(&rtc::audio_bitrate_kbps().to_string());
    }
    // Server-wide settings and role buttons are founder-only.
    dom::class_id("founder-owner-only-settings", "hidden", !founder);
    dom::set_text_id("founder-modal-title-text", if founder { "Kurucu Ayarları" } else { "Oyuncu Yönetimi (Yetkili)" });
    dom::set_text_id(
        "founder-modal-subtitle",
        &if founder {
            t("founder.panelHint")
        } else {
            "Kurucu tarafından sana yetki verildi: oyuncuları susturabilir veya atabilirsin.".to_string()
        },
    );
    render_banned_list(founder);
    let Some(list) = dom::by_id("founder-player-list") else { return };
    list.set_inner_html("");
    let peers = state::peers();
    if peers.is_empty() {
        list.set_inner_html(r#"<div class="muted" style="text-align: center; font-size: 13px;">Sunucuda kimse yok.</div>"#);
        return;
    }
    for (peer_id, p) in peers {
        let pname = p.borrow().name.clone();
        let div = dom::create("div");
        dom::set_attr(&div, "style", "display:flex; align-items:center; justify-content:space-between; background:rgba(255,255,255,0.05); padding:8px 12px; border-radius:6px; flex-wrap:wrap; gap:6px;");
        let name_span = dom::create("span");
        let role = if is_peer_moderator(&peer_id) { r#" <span style="color:#60a5fa; font-size:11px; font-weight:normal;">(Yetkili)</span>"# } else { "" };
        let shown = volume::display_name(&peer_id, if pname.is_empty() { "Bilinmeyen" } else { &pname });
        name_span.set_inner_html(&format!("{}{role}", dom::esc(&shown)));
        dom::set_style(&name_span, "font-weight", "500");
        let actions = dom::create("div");
        dom::set_attr(&actions, "style", "display:flex; gap:8px; flex-wrap:wrap;");

        if can_moderate_target(&my_id, &peer_id) {
            let muted = state::with(|s| s.server_muted_ids.contains(&peer_id));
            let mb = small_btn(&if muted { format!("{UNMUTE_ICON} Sesini Aç") } else { format!("{MUTE_ICON} Sustur") }, "");
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&mb, "click", move |_| {
                if muted {
                    rtc::broadcast(json!({ "type": "force_unmute", "targetId": id }));
                    state::with_mut(|s| s.server_muted_ids.remove(&id));
                    toast::info(&format!("{n} {}", t("toast.peerUnmutedByFounder")));
                } else {
                    rtc::broadcast(json!({ "type": "force_mute", "targetId": id }));
                    state::with_mut(|s| s.server_muted_ids.insert(id.clone()));
                    toast::info(&format!("{n} {}", t("toast.peerMutedByFounder")));
                }
                reopen_founder_panel();
            });
            let kb = small_btn(&format!("{KICK_ICON} At"), " color:var(--danger); border-color:rgba(239, 68, 68, 0.3);");
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&kb, "click", move |_| {
                let (id, n) = (id.clone(), n.clone());
                dom::spawn(async move {
                    if !crate::modals::confirm("Oyuncuyu At", &format!("\"{n}\" sunucudan atılsın mı?")).await {
                        return;
                    }
                    rtc::broadcast(json!({ "type": "kick_peer", "targetId": id }));
                    toast::info(&format!("{n} {}", t("toast.peerKicked")));
                });
            });
            let _ = actions.append_child(&mb);
            let _ = actions.append_child(&kb);
        } else {
            let note = dom::create("span");
            dom::set_attr(&note, "style", "font-size:11px; color:var(--txt-mut);");
            dom::set_text(&note, "Korumalı");
            let _ = actions.append_child(&note);
        }

        if founder {
            let now_mod = is_peer_moderator(&peer_id);
            let modb = small_btn(&icon_label("shield", if now_mod { "Yetkiyi Al" } else { "Yetki Ver" }), "");
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&modb, "click", move |_| {
                let (id, n) = (id.clone(), n.clone());
                dom::spawn(async move {
                    let msg = if now_mod {
                        format!("\"{n}\" adlı kişinin yetkilisi (moderatör) yetkisi alınsın mı?")
                    } else {
                        format!("\"{n}\" adlı kişiye yetkili (moderatör) yetkisi verilsin mi? Bu kişi oyuncuları susturabilir ve atabilir.")
                    };
                    if !crate::modals::confirm_with(if now_mod { "Yetkiyi Al" } else { "Yetki Ver" }, &msg, now_mod, "").await {
                        return;
                    }
                    state::with_mut(|s| {
                        if now_mod {
                            s.moderators.remove(&id);
                        } else {
                            s.moderators.insert(id.clone());
                        }
                    });
                    rtc::broadcast(json!({ "type": "set_moderator", "targetId": id, "value": !now_mod }));
                    users::refresh_user_role_badge(&id);
                    toast::info(&format!("{n} {}", t(if now_mod { "toast.moderatorRevokedName" } else { "toast.moderatorGrantedName" })));
                    reopen_founder_panel();
                });
            });
            let tb = small_btn(&icon_label("crown", "Devret"), " color:var(--warn); border-color:rgba(251, 191, 36, 0.3);");
            dom::toggle_class(&tb, "hidden", !moderation::can_be_founder(&peer_id));
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&tb, "click", move |_| {
                let (id, n) = (id.clone(), n.clone());
                dom::spawn(async move {
                    let msg = format!("Sunucu sahipliğini \"{n}\" adlı kişiye devretmek istediğine emin misin? Bu işlemden sonra kurucu yetkisini kaybedeceksin.");
                    if !crate::modals::confirm("Sahipliği Devret", &msg).await || !moderation::transfer_founder_to(&id, false) {
                        return;
                    }
                    dom::class_id("founder-settings-modal", "hidden", true);
                    toast::info(&format!("{} {n} {}", t("toast.ownershipTransferredPrefix"), t("toast.ownershipTransferredSuffix")));
                });
            });
            let bb = small_btn(&icon_label("ban", "Yasakla"), " color:var(--danger); border-color:rgba(239, 68, 68, 0.3);");
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&bb, "click", move |_| {
                let (id, n) = (id.clone(), n.clone());
                dom::spawn(async move {
                    let msg = format!("\"{n}\" bu sunucudan kalıcı olarak yasaklansın mı? Bu kişi bir daha bu odaya giremez.");
                    if !crate::modals::confirm("Kalıcı Yasakla", &msg).await || !state::with(|s| s.is_room_founder) {
                        return;
                    }
                    moderation::ban_peer(&id);
                    toast::info(&format!("{n} {}", t("toast.peerBannedPermanently")));
                    reopen_founder_panel();
                });
            });
            let banned = chat::is_chat_banned(&peer_id);
            let cb = small_btn(
                &icon_label("messageCircle", if banned { "Sohbet yasağını kaldır" } else { "Sohbetten yasakla" }),
                if banned { " color:var(--ok); border-color:rgba(74,222,128,0.3);" } else { " color:var(--warn); border-color:rgba(251,191,36,0.3);" },
            );
            let (id, n) = (peer_id.clone(), pname.clone());
            dom::on_el(&cb, "click", move |_| {
                let (id, n) = (id.clone(), n.clone());
                dom::spawn(async move {
                    let action = if banned { "sohbet yasağı kaldırılsın mı?" } else { "sohbetten yasaklansın mı?" };
                    if !crate::modals::confirm("Sohbet Moderasyonu", &format!("\"{n}\" {action}")).await {
                        return;
                    }
                    chat::set_chat_ban(&id, !banned, true);
                    toast::info(&format!("{n} {}", t(if banned { "toast.chatBanRemovedSuffix" } else { "toast.chatBannedSuffix" })));
                    reopen_founder_panel();
                });
            });
            for b in [modb, tb, bb, cb] {
                let _ = actions.append_child(&b);
            }
        }
        let _ = div.append_child(&name_span);
        let _ = div.append_child(&actions);
        let _ = list.append_child(&div);
    }
}

/// "Kurucu: bağlantısı en iyi olan" anahtarı, kurucu ayarlarının başında.
fn mount_auto_host_switch() {
    let Some(host) = dom::by_id("founder-owner-only-settings") else { return };
    let row = dom::create_with(
        "div",
        "founder-autohost-row",
        &format!(
            r#"<label for="founder-auto-host" style="font-weight:bold; display:flex; align-items:center; gap:8px;">{}<span data-i18n="founder.autoHost">{}</span></label>
      <label class="switch"><input type="checkbox" id="founder-auto-host"><span class="slider round"></span></label>"#,
            icon("crown", 16),
            dom::esc(&t("founder.autoHost"))
        ),
    );
    dom::set_attr(&row, "style", "margin-top:20px; display:flex; align-items:center; justify-content:space-between; gap:12px;");
    let desc = dom::create_with("p", "muted", "");
    dom::set_attr(&desc, "style", "margin-top:10px; font-size:12px;");
    dom::set_attr(&desc, "data-i18n", "founder.autoHostDesc");
    dom::set_text(&desc, &t("founder.autoHostDesc"));
    let _ = host.prepend_with_node_2(&row, &desc);
    if let Some(el) = dom::input("founder-auto-host") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            if !moderation::set_room_auto_host(e2.checked()) {
                e2.set_checked(state::with(|s| s.auto_host));
            }
        });
    }
}

fn bind_founder_toggles() {
    mount_auto_host_switch();
    if let Some(el) = dom::input("founder-friends-only") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            let on = e2.checked();
            state::with_mut(|s| s.friends_only_mode = on);
            rtc::broadcast(json!({ "type": "founder_settings_update", "friendsOnlyMode": on }));
            toast::info(&t(if on { "toast.friendsOnlyOn" } else { "toast.friendsOnlyOff" }));
        });
    }
    if let Some(el) = dom::input("founder-sfw-mode") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            if !state::with(|s| s.is_room_founder) {
                e2.set_checked(state::with(|s| s.sfw_mode));
                return;
            }
            let on = e2.checked();
            state::with_mut(|s| s.sfw_mode = on);
            if on {
                crate::room::censor_room_title();
                chat::load_ai_filter();
            }
            refresh_sfw_chat_ban_settings();
            let enabled = state::with(|s| s.sfw_chat_ban_enabled);
            rtc::broadcast(json!({
                "type": "founder_settings_update",
                "sfwMode": on,
                "sfwChatBanEnabled": enabled,
                "sfwChatBanThreshold": chat::sfw_chat_ban_threshold()
            }));
            toast::info(&t(if on { "toast.aiProtectionOn" } else { "toast.aiProtectionOff" }));
        });
    }
    if let Some(el) = dom::input("founder-sfw-chat-ban") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            if !state::with(|s| s.is_room_founder) {
                return;
            }
            let on = e2.checked();
            state::with_mut(|s| s.sfw_chat_ban_enabled = on);
            rtc::broadcast(json!({ "type": "founder_settings_update", "sfwChatBanEnabled": on }));
            toast::info(&t(if on { "toast.autoChatBanOn" } else { "toast.autoChatBanOff" }));
        });
    }
    if let Some(el) = dom::input("founder-sfw-chat-ban-threshold") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            if !state::with(|s| s.is_room_founder) {
                return;
            }
            let v = e2.value().trim().parse::<f64>().map(|v| v as i64).unwrap_or(3).clamp(1, 100) as u32;
            state::with_mut(|s| s.sfw_chat_ban_threshold = v);
            e2.set_value(&v.to_string());
            rtc::broadcast(json!({ "type": "founder_settings_update", "sfwChatBanThreshold": v }));
        });
    }
    for b in dom::qsa("[data-sfw-chat-ban-step]") {
        let b2 = b.clone();
        dom::on_el(&b, "click", move |_| {
            if !state::with(|s| s.is_room_founder) {
                return;
            }
            let Some(input) = dom::input("founder-sfw-chat-ban-threshold") else { return };
            let step: i64 = dom::data(&b2, "sfwChatBanStep").and_then(|v| v.parse().ok()).unwrap_or(0);
            let cur: i64 = input.value().trim().parse::<f64>().map(|v| v as i64).unwrap_or(3);
            input.set_value(&(cur + step).clamp(1, 100).to_string());
            let init = web_sys::EventInit::new();
            init.set_bubbles(true);
            if let Ok(ev) = Event::new_with_event_init_dict("change", &init) {
                let _ = input.dispatch_event(&ev);
            }
        });
    }
    if let Some(el) = dom::input("founder-game-mode") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            let on = e2.checked();
            state::with_mut(|s| s.game_mode = on);
            rtc::broadcast(json!({ "type": "founder_settings_update", "gameMode": on }));
            toast::info(&t(if on { "toast.gameModeOn" } else { "toast.gameModeOff" }));
        });
    }
    // The noise-suppression toggle is locked in this release (the old handler
    // returned before applying); keep it showing the room value.
    if let Some(el) = dom::input("founder-noise-suppression") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| e2.set_checked(state::with(|s| s.use_ai)));
    }
    if let Some(el) = dom::by_id_as::<HtmlSelectElement>("founder-bitrate") {
        let e2 = el.clone();
        dom::on_el(&el, "change", move |_| {
            let kbps: u32 = e2.value().parse().ok().filter(|v| *v > 0).unwrap_or(128);
            state::with_mut(|s| s.audio_bitrate = kbps);
            dom::spawn(rtc::apply_audio_bitrate_to_peers());
            rtc::broadcast(json!({ "type": "set_bitrate", "value": kbps }));
            toast::ok(&format!("{} {kbps} {}", t("toast.audioQualitySetPrefix"), t("toast.audioQualitySetSuffix")));
        });
    }
}
