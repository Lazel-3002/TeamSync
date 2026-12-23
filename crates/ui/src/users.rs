//! Room member list: rows, role badges, context menu, profile card, voice
//! state dots (port of renderer.js L6763-7240).
//!
//! Menu strings stay in the original Turkish: they are LEGACY_TEXT_EN keys
//! that the legacy-text translator rewrites for the active language.

use crate::i18n::t;
use crate::moderation::is_peer_moderator;
use crate::shell::ui::icon;
use crate::state::{self, Channel, Friend};
use crate::{dom, toast, volume};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

pub struct UserRow {
    pub id: String,
    pub name: String,
    pub mic: bool,
    pub deaf: bool,
    pub sharing: bool,
    pub is_self: bool,
    pub ip: String,
    pub avatar: Option<String>,
    pub is_founder: bool,
}

pub const FOUNDER_BADGE_SVG: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="M3 8l2 10h14l2-10-5 4-4-7-4 7-5-4z"></path><path d="M5 21h14"></path></svg>"#;
const MOD_BADGE_SVG: &str = r#"<svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" stroke="none"><path d="M12 1L3 5v6c0 5.55 3.84 10.74 9 12 5.16-1.26 9-6.45 9-12V5l-9-4z"/></svg>"#;

fn row(uid: &str) -> Option<HtmlElement> {
    dom::qs(&format!("[data-uid=\"{}\"]", crate::util::css_escape(uid)))
}

fn create_founder_badge() -> HtmlElement {
    let b = dom::create("span");
    b.set_class_name("founder-badge");
    b.set_title("Founder");
    dom::set_attr(&b, "aria-label", "Founder");
    b.set_inner_html(FOUNDER_BADGE_SVG);
    b
}

/// Live crown/shield update after an ownership transfer or role change.
pub fn refresh_user_role_badge(id: &str) {
    let (my_id, founder) = state::with(|s| (s.my_id.clone(), s.founder_id.clone()));
    let dom_id = if id == my_id { "self" } else { id };
    let Some(li) = row(dom_id) else { return };
    let (Some(av), Some(uname)) = (dom::qs_in(&li, ".av"), dom::qs_in(&li, ".uname")) else { return };
    for el in dom::qsa_in(&av, ".founder-badge, .mod-badge") {
        el.remove();
    }
    if founder.as_deref() == Some(id) {
        let _ = av.prepend_with_node_1(&create_founder_badge());
        dom::add_class(&uname, "founder-name");
    } else {
        dom::remove_class(&uname, "founder-name");
        if is_peer_moderator(id) {
            let b = dom::create("div");
            b.set_class_name("mod-badge");
            b.set_title("Yetkili");
            b.set_inner_html(MOD_BADGE_SVG);
            let _ = av.prepend_with_node_1(&b);
        }
    }
}

/// The founder menu button is visible to founder and moderators; the
/// founder-only parts inside the modal are gated separately.
pub fn update_founder_menu_visibility() {
    if let Some(btn) = dom::by_id("founder-settings") {
        dom::toggle_class(&btn, "hidden", !crate::moderation::can_manage_room());
    }
}

/// The control button lives on the user row and on the watched screen card;
/// both follow the same condition.
pub fn update_control_request_button(peer_id: &str) {
    let buttons = dom::qsa(&format!("[data-ctrl=\"{}\"]", crate::util::css_escape(peer_id)));
    if buttons.is_empty() {
        return;
    }
    let can = crate::video::is_peer_screen_open(peer_id);
    let active = crate::control::active_host().as_deref() == Some(peer_id);
    for b in buttons {
        crate::js::set(b.as_ref(), "disabled", !can && !active);
        dom::toggle_class(&b, "is-active", active);
        b.set_title(if active {
            "Denetim penceresini aç"
        } else if can {
            "Uzaktan kontrol iste"
        } else {
            "Kontrol isteği göndermek için önce ekran paylaşımını açın"
        });
        if let Some(label) = dom::qs_in(&b, "span") {
            dom::set_text(&label, if active { "Denetimde" } else { "Denetle" });
        }
    }
}

pub fn add_user(u: UserRow) {
    if row(&u.id).is_some() {
        return;
    }
    let li = dom::create("li");
    li.set_class_name("user");
    dom::set_attr(&li, "data-uid", &u.id);
    dom::set_attr(&li, "data-real-name", &u.name);
    let shown = if u.is_self { u.name.clone() } else { volume::display_name(&u.id, &u.name) };
    let avatar = crate::util::safe_avatar_url(u.avatar.as_deref().unwrap_or(""));
    let avatar_html = if avatar.is_empty() {
        dom::esc(&u.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
    } else {
        format!(
            r#"<img src="{}" style="width:100%; height:100%; object-fit:cover; border-radius:50%;" />"#,
            dom::esc(&avatar)
        )
    };
    let founder_badge = if u.is_founder {
        format!(r#"<span class="founder-badge" title="Founder" aria-label="Founder">{FOUNDER_BADGE_SVG}</span>"#)
    } else {
        String::new()
    };
    let ctrl = if u.is_self {
        String::new()
    } else {
        format!(
            r#"<button data-ctrl="{}" title="Uzaktan kontrol iste" aria-label="Uzaktan kontrol iste">{}</button>"#,
            dom::esc(&u.id),
            icon("mousePointer", 14)
        )
    };
    li.set_inner_html(&format!(
        r#"
    <div class="av">
      {founder_badge}
      {avatar_html}
      <div class="st"></div>
    </div>
    <div class="uname {}" style="flex:1;">
      <div class="uname-text" style="font-weight:bold;">{}</div>
    </div>
    <div class="uact" style="display:flex; align-items:center; gap:8px;">
      <div id="ping-{}" class="uping" title="Gecikme" style="font-size:11px; font-weight:bold;">--ms</div>
      {ctrl}
    </div>
  "#,
        if u.is_founder { "founder-name" } else { "" },
        dom::esc(&shown),
        dom::esc(&u.id),
    ));
    if let Some(list) = dom::by_id("users") {
        let _ = list.append_child(&li);
    }
    if !u.is_self {
        let id = u.id.clone();
        if let Some(b) = dom::qs_in(&li, "[data-ctrl]") {
            let id = id.clone();
            dom::on_el(&b, "click", move |_| {
                crate::control::request_control(&id);
            });
        }
        update_control_request_button(&id);
        // Menu opens on left and right click (Discord-like).
        for ev in ["click", "contextmenu"] {
            let (id, name) = (id.clone(), u.name.clone());
            dom::on_el(&li, ev, move |e| {
                if dom::closest(&e, "[data-ctrl]").is_some() {
                    return;
                }
                e.prevent_default();
                let me = e.unchecked_ref::<web_sys::MouseEvent>();
                show_user_context_menu(me.client_x(), me.client_y(), &id, &name);
            });
        }
    }
    let _ = (u.mic, u.deaf, u.sharing, &u.ip);
    crate::shell::tiles::add(&u.id);
    update_empty_grid();
}

/// Room session UUID → persistent friend id (KNK-...). DMs and friend
/// requests go to `teamsync/user/<friendId>`; the session UUID reaches no one.
pub fn resolve_peer_friend_id(target: &str) -> Option<String> {
    if state::is_friend(target) {
        return Some(target.to_string());
    }
    state::peer(target).and_then(|p| p.borrow().friend_id.clone())
}

pub fn open_server_dm(target: &str, name: &str) {
    let Some(fid) = resolve_peer_friend_id(target) else {
        toast::warn(&t("toast.userIdNotReady"));
        return;
    };
    state::with_mut(|s| {
        s.friends.entry(fid.clone()).or_insert_with(|| Friend { name: name.to_string(), online: true, temporary: true, ..Default::default() });
    });
    crate::dm::open_dm(&fid);
    dom::class_id("server-dm-modal", "hidden", false);
    if crate::shell::core::is_active() && state::with(|s| s.active_dm.is_some()) {
        dom::class_id("server-dm-modal", "hidden", true);
        let active = state::with(|s| s.active_dm.clone());
        crate::shell::core::set_view("dm", active.as_deref());
    }
}

pub async fn send_room_friend_request(target: &str) {
    let Some(fid) = resolve_peer_friend_id(target) else {
        toast::warn(&t("toast.userIdNotReady"));
        return;
    };
    if crate::friends::is_blocked(&fid) {
        toast::warn(&t("friends.blockedNoAdd"));
        return;
    }
    match crate::presence::deliver_friend_request(&fid).await.as_deref() {
        Some("toast.waitingForConnection") => toast::warn(&t("toast.connectionNotReady")),
        Some(k) => toast::warn(&t(k)),
        None => toast::ok(&t("toast.friendRequestSent")),
    }
}

fn is_real_friend(fid: &Option<String>) -> bool {
    fid.as_ref().is_some_and(|f| state::with(|s| s.friends.get(f).is_some_and(|f| !f.temporary)))
}

/// Profile card of a room member (js/profile.js replaced the old modal).
pub fn show_room_user_profile(target: &str, name: &str) {
    crate::shell::profile::show_room_peer(target, name, crate::shell::ui::Anchor::Center);
}

/// Volume block of the context menu; `data-volchan` lets
/// `sync_peer_volume_controls` paint both channels.
fn build_menu_volume_block(target: &str, chan: Channel, label: &str, hint: &str) -> HtmlElement {
    let c = chan.name();
    let wrap = dom::create("div");
    wrap.set_class_name(if chan == Channel::Screen { "ucm-vol ucm-vol-screen" } else { "ucm-vol" });
    let tag = |el: &Element, role: &str| {
        dom::set_attr(el, "data-volfor", target);
        dom::set_attr(el, "data-volrole", role);
        dom::set_attr(el, "data-volchan", c);
    };
    tag(&wrap, "wrap");
    let header = dom::create_with("div", "ucm-vol-header", "");
    let l = dom::create("span");
    dom::set_text(&l, label);
    let val = dom::create_with("span", "ucm-vol-val", "");
    tag(&val, "value");
    let _ = header.append_child(&l);
    let _ = header.append_child(&val);
    let row = dom::create_with("div", "ucm-vol-row", "");
    let mute = dom::create_with("button", "ucm-vol-mute", "");
    dom::set_attr(&mute, "type", "button");
    tag(&mute, "icon");
    let range: HtmlInputElement = dom::create("input").unchecked_into();
    range.set_type("range");
    range.set_class_name("ucm-vol-slider");
    tag(&range, "slider");
    range.set_min("0");
    range.set_max("200");
    range.set_step("1");
    {
        let (t, r) = (target.to_string(), range.clone());
        dom::on_el(&range, "input", move |_| {
            let v = r.value().parse::<f64>().unwrap_or(0.0);
            volume::set_user_volume_percent(&t, volume::quantize_percent(v), chan);
        });
    }
    {
        let t = target.to_string();
        dom::on_el(&range, "dblclick", move |_| volume::set_user_volume_percent(&t, 100.0, chan));
    }
    {
        let t = target.to_string();
        dom::on_el(&mute, "click", move |_| {
            volume::toggle_peer_mute(&t, chan);
        });
    }
    let h = dom::create_with("div", "ucm-vol-hint", "");
    dom::set_text(&h, hint);
    // Clicking the slider must not close the menu.
    dom::on_el(&wrap, "click", |e| e.stop_propagation());
    let _ = row.append_child(&mute);
    let _ = row.append_child(&range);
    let _ = wrap.append_child(&header);
    let _ = wrap.append_child(&row);
    let _ = wrap.append_child(&h);
    wrap
}

const ICON_PROFILE: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"></path><circle cx="12" cy="7" r="4"></circle></svg>"#;
const ICON_PEN: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M17 3a2.83 2.83 0 0 1 4 4L7.5 20.5 2 22l1.5-5.5L17 3z"></path></svg>"#;
const ICON_UNFRIEND: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="8.5" cy="7" r="4"></circle><line x1="23" y1="11" x2="17" y2="11"></line></svg>"#;
const ICON_ADD: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="8.5" cy="7" r="4"></circle><line x1="20" y1="8" x2="20" y2="14"></line><line x1="23" y1="11" x2="17" y2="11"></line></svg>"#;
const ICON_MSG: &str = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"></path></svg>"#;

fn menu_item(menu: &HtmlElement, html: &str, danger: bool, f: impl FnMut(web_sys::Event) + 'static) -> HtmlElement {
    let b = dom::create("button");
    b.set_class_name(if danger { "user-context-menu-item danger" } else { "user-context-menu-item" });
    b.set_inner_html(html);
    dom::on_el(&b, "click", f);
    let _ = menu.append_child(&b);
    b
}

pub fn show_user_context_menu(x: i32, y: i32, target: &str, name: &str) {
    dom::remove_id("user-custom-context-menu");
    let menu = dom::create("div");
    menu.set_id("user-custom-context-menu");
    menu.set_class_name("user-context-menu");
    dom::set_style(&menu, "left", &format!("{x}px"));
    dom::set_style(&menu, "top", &format!("{y}px"));

    let fid = resolve_peer_friend_id(target);
    let is_friend = is_real_friend(&fid);
    let nick = volume::nickname(target);

    let title = dom::create("div");
    dom::set_attr(&title, "style", "padding: 6px 12px; border-bottom: 1px solid rgba(255,255,255,0.05); margin-bottom: 4px;");
    let tn = dom::create("div");
    dom::set_attr(&tn, "style", "font-size: 12px; font-weight: bold; color: var(--txt-main);");
    dom::set_text(&tn, nick.as_deref().unwrap_or(name));
    let _ = title.append_child(&tn);
    if nick.is_some() {
        let rn = dom::create("div");
        dom::set_attr(&rn, "style", "font-size: 10px; color: var(--txt-mut); margin-top: 1px;");
        dom::set_text(&rn, name);
        let _ = title.append_child(&rn);
    }
    let _ = menu.append_child(&title);

    // Per-person volume (0–200 %, perceptual, this device only).
    let _ = menu.append_child(&build_menu_volume_block(target, Channel::Mic, "Kullanıcı Ses Seviyesi", "Çift tık: %100 • Shift: ince ayar"));
    if state::peer(target).is_some_and(|p| p.borrow().screen_audio) {
        let _ = menu.append_child(&build_menu_volume_block(target, Channel::Screen, "Ekran Sesi", "Müzik/oyun sesi — mikrofondan bağımsız"));
    }

    let m = menu.clone();
    let (t1, n1) = (target.to_string(), name.to_string());
    menu_item(&menu, &format!("{ICON_PROFILE} Profili Görüntüle"), false, move |_| {
        show_room_user_profile(&t1, &n1);
        m.remove();
    });

    let m = menu.clone();
    let (t2, n2, nk) = (target.to_string(), name.to_string(), nick.clone());
    let label = if nick.is_some() { "Lakabı Değiştir" } else { "Lakap Koy" };
    menu_item(&menu, &format!("{ICON_PEN} {label}"), false, move |_| {
        m.remove();
        let (t2, n2, nk) = (t2.clone(), n2.clone(), nk.clone());
        dom::spawn(async move {
            let msg = format!("\"{n2}\" için bir lakap belirle. Lakabı sadece sen görürsün; boş bırakıp kaydedersen lakap silinir.");
            let Some(result) = crate::modals::prompt("Lakap Koy", &msg, nk.as_deref().unwrap_or(""), "Lakap yaz...", 32).await else {
                return;
            };
            volume::set_nickname(&t2, &result);
            match volume::nickname(&t2) {
                Some(n) => toast::ok(&format!("{} {n}", t("toast.nicknameSavedPrefix"))),
                None => toast::ok(&t("toast.nicknameRemoved")),
            }
        });
    });

    let m = menu.clone();
    if is_friend {
        let f = fid.clone().unwrap_or_default();
        menu_item(&menu, &format!("{ICON_UNFRIEND} Arkadaşı Sil"), true, move |_| {
            // Onayı remove_friend kendisi sorar.
            m.remove();
            let f = f.clone();
            dom::spawn(async move { crate::friends::remove_friend(&f).await });
        });
    } else {
        let t3 = target.to_string();
        menu_item(&menu, &format!("{ICON_ADD} Arkadaş Ekle"), false, move |_| {
            let t3 = t3.clone();
            dom::spawn(async move { send_room_friend_request(&t3).await });
            m.remove();
        });
    }

    if let Some(f) = fid.filter(|f| state::with(|s| s.friend_id != *f)) {
        let (m, n) = (menu.clone(), name.to_string());
        let label = format!("{} <span>{}</span>", icon("ban", 14), dom::esc(&t("friends.block")));
        menu_item(&menu, &label, true, move |_| {
            m.remove();
            let (f, n) = (f.clone(), n.clone());
            dom::spawn(async move {
                crate::shell::friends::confirm_block(&f, &n).await;
            });
        });
    }

    let m = menu.clone();
    let (t4, n4) = (target.to_string(), name.to_string());
    menu_item(&menu, &format!("{ICON_MSG} Mesaj Gönder"), false, move |_| {
        open_server_dm(&t4, &n4);
        m.remove();
    });

    // While sharing my screen I can hand control to a viewer unasked.
    if state::with(|s| s.is_sharing) {
        let (controlled_by, offer) = state::with(|s| (s.controlled_by.clone(), s.pending_control_offer.clone()));
        let controlling_this = controlled_by.as_deref() == Some(target);
        let busy_other = controlled_by.is_some() && !controlling_this;
        let pending = offer.as_ref().is_some_and(|(p, _)| p == target);
        let m = menu.clone();
        if controlling_this {
            menu_item(&menu, &format!("{} <span>Denetimi Geri Al</span>", icon("ban", 14)), true, move |_| {
                crate::control::stop_being_controlled(true);
                toast::info(&t("toast.controlRevoked"));
                m.remove();
            });
        } else {
            let t5 = target.to_string();
            let label = if pending { "Teklif gönderildi…" } else { "Denetim Ver" };
            let b = menu_item(&menu, &format!("{} <span>{label}</span>", icon("mousePointer", 14)), false, move |_| {
                crate::control::offer_control(&t5);
                m.remove();
            });
            crate::js::set(b.as_ref(), "disabled", busy_other || pending);
            b.set_title(if busy_other {
                "Denetim şu anda başka bir kullanıcıda."
            } else if pending {
                "Denetim teklifi gönderildi, yanıt bekleniyor."
            } else {
                "Bu kişiye denetim ver (istemesini beklemeden)"
            });
        }
    }

    let m = menu.clone();
    let close = menu_item(&menu, &format!("{} <span>Kapat</span>", icon("x", 14)), true, move |_| m.remove());
    dom::set_attr(&close, "style", "border-top: 1px solid rgba(255,255,255,0.05); margin-top: 4px;");

    let _ = dom::body().append_child(&menu);
    volume::sync_peer_volume_controls(target, None);

    let m = menu.clone();
    dom::set_timeout(50, move || {
        let slot: std::rc::Rc<std::cell::RefCell<Option<dom::Listener>>> = Default::default();
        let s2 = slot.clone();
        let l = dom::Listener::new(dom::document().as_ref(), "click", false, move |ev| {
            let inside = dom::event_target_el(&ev).is_some_and(|t| m.contains(Some(&t)));
            if !inside {
                m.remove();
                if let Some(l) = s2.borrow_mut().take() {
                    l.remove();
                }
            }
        });
        *slot.borrow_mut() = Some(l);
    });
}

/// Status dot of a row: muted / deaf / speaking / sharing.
pub fn update_user_ui(uid: &str) {
    let Some(item) = row(uid) else { return };
    let Some(st) = dom::qs_in(&item, ".st") else { return };
    st.set_class_name("st");
    if uid == "self" {
        let (mic, deaf) = state::with(|s| (s.mic_enabled, s.deafened));
        // Sağırken mikrofon da kapalıdır; önce sağırlığa bakılmazsa hiç görünmez.
        if deaf {
            dom::add_class(&st, "deaf");
        } else if !mic {
            dom::add_class(&st, "muted");
        } else if crate::audio::is_speaking_locally() {
            dom::add_class(&st, "speaking");
        }
    } else if let Some(p) = state::peer(uid) {
        let (mic, deaf, sharing) = {
            let p = p.borrow();
            (p.mic, p.deaf, p.sharing)
        };
        let speaking = state::with(|s| s.speaking_peers.contains_key(uid));
        if speaking && mic {
            dom::add_class(&st, "speaking");
        } else if deaf {
            dom::add_class(&st, "deaf");
        } else if !mic {
            dom::add_class(&st, "muted");
        }
        if sharing {
            dom::add_class(&st, "share");
        }
    }
    crate::shell::tiles::update(uid);
    if uid == "self" {
        crate::shell::core::on_self_voice_state();
    }
}

pub fn update_empty_grid() {
    let Some(grid) = dom::by_id("grid") else { return };
    if dom::qs_in(&grid, ".vcard, .ptile").is_some() {
        if let Some(e) = dom::qs_in(&grid, ".empty") {
            e.remove();
        }
    }
}
