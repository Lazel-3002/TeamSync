//! Participant tiles in the call grid (port of js/call-tiles.js). Tiles are
//! re-rendered only when their content key changes; speaking/muted classes
//! toggle cheaply on every update.

use crate::i18n::t;
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::{dom, state};
use std::cell::RefCell;
use indexmap::IndexMap;
use serde_json::Value;
use web_sys::HtmlElement;

const MIC_OFF: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="2" y1="2" x2="22" y2="22"/><path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2"/><path d="M5 10v2a7 7 0 0 0 12 5"/><path d="M15 9.34V5a3 3 0 0 0-5.68-1.33"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12"/></svg>"#;
const DEAF: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="2" y1="2" x2="22" y2="22"/><path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 3-6.7"/><path d="M9.5 3.3A9 9 0 0 1 21 12v7"/></svg>"#;

struct Tile {
    el: HtmlElement,
    key: String,
}

thread_local! {
    static TILES: RefCell<IndexMap<String, Tile>> = RefCell::new(IndexMap::new());
}

struct Info {
    name: String,
    avatar: Option<String>,
    seed: String,
    mic_off: bool,
    deaf: bool,
    speaking: bool,
    sharing: bool,
    activity: Option<Value>,
    profile: crate::shell::profile::Profile,
}

fn peer_info(uid: &str) -> Option<Info> {
    if uid == "self" {
        let (name, avatar, fid, mic, deaf, sharing) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone(), s.friend_id.clone(), s.mic_enabled, s.deafened, s.is_sharing));
        let act = crate::shell::activity::mine().map(|g| serde_json::json!({ "n": g.name, "sid": g.steam_app_id, "startLocal": g.started_at }));
        return Some(Info {
            name,
            avatar,
            seed: fid,
            mic_off: !mic,
            deaf,
            speaking: crate::audio::is_speaking_locally() && mic,
            sharing,
            activity: act,
            profile: crate::shell::profile::mine(),
        });
    }
    let p = state::peer(uid)?;
    let (pname, avatar, fid, mic, deaf, sharing) = {
        let p = p.borrow();
        (p.name.clone(), p.avatar.clone(), p.friend_id.clone(), p.mic, p.deaf, p.sharing)
    };
    let fp = fid.as_deref().and_then(crate::shell::status::presence_of);
    let rp = state::with(|s| s.room_presence_of.get(uid).cloned()).unwrap_or(Value::Null);
    let activity = Some(rp["act"].clone()).filter(|a| a.is_object()).or_else(|| fp.as_ref().map(|f| f["act"].clone()).filter(|a| a.is_object()));
    Some(Info {
        name: crate::volume::display_name(uid, if pname.is_empty() { "?" } else { &pname }),
        avatar,
        seed: fid.clone().unwrap_or_else(|| uid.to_string()),
        mic_off: !mic,
        deaf,
        speaking: state::with(|s| s.speaking_peers.contains_key(uid)) && mic,
        sharing,
        activity,
        profile: fid.as_deref().and_then(crate::shell::profile::profile_of).unwrap_or_default(),
    })
}

fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn tile_bg(i: &Info) -> String {
    let p = &i.profile;
    let c = [&p.banner_color, &p.accent, &p.avatar_color].into_iter().find(|c| !c.is_empty()).cloned().unwrap_or_default();
    if is_hex(&c) {
        c
    } else {
        ui::color_from_string(if i.seed.is_empty() { &i.name } else { &i.seed })
    }
}

fn render(uid: &str) {
    let Some(el) = TILES.with(|t| t.borrow().get(uid).map(|t| t.el.clone())) else { return };
    let Some(info) = peer_info(uid) else { return };
    let act_key = info.activity.as_ref().map(|a| format!("{}|{}|{}", a["n"], a["sid"], a["startLocal"])).unwrap_or_default();
    let bg = tile_bg(&info);
    let key = [
        info.name.clone(),
        info.avatar.clone().unwrap_or_default(),
        info.mic_off.to_string(),
        info.deaf.to_string(),
        info.sharing.to_string(),
        act_key,
        info.profile.frame.clone(),
        info.profile.avatar_anim_url.clone(),
        bg.clone(),
    ]
    .join("§");
    dom::toggle_class(&el, "speaking", info.speaking);
    dom::toggle_class(&el, "is-muted", info.mic_off);
    dom::toggle_class(&el, "is-deaf", info.deaf);
    dom::toggle_class(&el, "is-sharing", info.sharing);
    let changed = TILES.with(|t| {
        let mut t = t.borrow_mut();
        let Some(tile) = t.get_mut(uid) else { return false };
        if tile.key == key {
            return false;
        }
        tile.key = key;
        true
    });
    if !changed {
        return;
    }
    dom::set_style(&el, "--tile-bg", &bg);
    let icon = if info.deaf {
        format!(r#"<span class="ptile-ico">{DEAF}</span>"#)
    } else if info.mic_off {
        format!(r#"<span class="ptile-ico">{MIC_OFF}</span>"#)
    } else {
        String::new()
    };
    let act = info
        .activity
        .as_ref()
        .map(|a| {
            let n = a["n"].as_str().unwrap_or("");
            format!(
                r#"<div class="ptile-activity" title="{}">{}<span>{}</span>{}</div>"#,
                esc(n),
                ui::GAMEPAD_SVG,
                esc(n),
                ui::since_html(a["startLocal"].as_f64().unwrap_or(0.0), "")
            )
        })
        .unwrap_or_default();
    el.set_inner_html(&format!(
        r#"
      <div class="ptile-center">
        {}
      </div>
      {}
      <div class="ptile-lbl">
        {icon}
        <span class="ptile-name">{}</span>
      </div>
      {act}"#,
        ui::avatar_html(&Avatar {
            src: info.avatar.as_deref(),
            name: &info.name,
            seed: Some(&info.seed),
            size: 80,
            frame: &info.profile.frame,
            anim: Some(&info.profile.avatar_anim_url),
            animate: false,
            color: Some(&info.profile.avatar_color),
            cls: "ptile-av",
            ..Default::default()
        }),
        if info.sharing { format!(r#"<span class="ptile-live">{}</span>"#, esc(&t("call.live"))) } else { String::new() },
        esc(&info.name),
    ));
}

fn ensure_invite_tile() {
    let Some(g) = dom::by_id("grid") else { return };
    let invite = dom::qs_in(&g, ".ptile-invite");
    let n = TILES.with(|t| t.borrow().len());
    if n == 1 && invite.is_none() {
        let b = dom::create("button");
        dom::set_attr(&b, "type", "button");
        b.set_class_name("ptile ptile-invite");
        dom::set_attr(&b, "data-i18n-ignore", "");
        b.set_inner_html(&format!(
            r#"
        <span class="ptile-invite-icon"><svg viewBox="0 0 24 24" width="28" height="28" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="8.5" cy="7" r="4"/><line x1="20" y1="8" x2="20" y2="14"/><line x1="23" y1="11" x2="17" y2="11"/></svg></span>
        <strong>{}</strong>
        <small>{}</small>"#,
            esc(&t("call.inviteTitle")),
            esc(&t("call.inviteDesc"))
        ));
        dom::on_el(&b, "click", |_| dom::click_id("btn-show-server-invites"));
        match dom::qsa_in(&g, ".ptile[data-tile-uid]").pop() {
            Some(last) => {
                let _ = last.after_with_node_1(&b);
            }
            None => {
                let _ = g.prepend_with_node_1(&b);
            }
        }
    } else if n > 1 {
        if let Some(i) = invite {
            i.remove();
        }
    }
}

pub fn add(uid: &str) {
    let Some(g) = dom::by_id("grid") else { return };
    if TILES.with(|t| t.borrow().contains_key(uid)) {
        return;
    }
    let el = dom::create("div");
    el.set_class_name("ptile");
    el.set_id(&format!("pt-{}", uid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect::<String>()));
    dom::set_attr(&el, "data-tile-uid", uid);
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_tab_index(0);
    for ev in ["click", "contextmenu"] {
        let (u, e2) = (uid.to_string(), el.clone());
        dom::on_el(&el, ev, move |e| {
            e.prevent_default();
            if u == "self" {
                crate::shell::profile::show_self_card(Anchor::El(e2.clone().into()));
            } else if let Some(m) = dom::as_mouse(&e) {
                let name = state::peer(&u).map(|p| p.borrow().name.clone()).unwrap_or_default();
                crate::users::show_user_context_menu(m.client_x(), m.client_y(), &u, &name);
            }
        });
    }
    let existing = dom::qsa_in(&g, ".ptile[data-tile-uid]");
    if uid == "self" || existing.is_empty() {
        match dom::qs_in(&g, ".empty") {
            Some(empty) if uid != "self" => {
                let _ = empty.after_with_node_1(&el);
            }
            _ => {
                let _ = g.prepend_with_node_1(&el);
            }
        }
    } else if let Some(last) = existing.last() {
        let _ = last.after_with_node_1(&el);
    }
    TILES.with(|t| t.borrow_mut().insert(uid.to_string(), Tile { el, key: String::new() }));
    render(uid);
    ensure_invite_tile();
    crate::users::update_empty_grid();
}

pub fn remove(uid: &str) {
    if let Some(t) = TILES.with(|t| t.borrow_mut().shift_remove(uid)) {
        t.el.remove();
        ensure_invite_tile();
    }
}

pub fn update(uid: &str) {
    if TILES.with(|t| t.borrow().contains_key(uid)) {
        render(uid);
    }
}

pub fn update_all() {
    let ids: Vec<String> = TILES.with(|t| t.borrow().keys().cloned().collect());
    for id in ids {
        render(&id);
    }
}

pub fn clear() {
    for (_, t) in TILES.with(|t| std::mem::take(&mut *t.borrow_mut())) {
        t.el.remove();
    }
    if let Some(i) = dom::qs("#grid .ptile-invite") {
        i.remove();
    }
}

pub fn has(uid: &str) -> bool {
    TILES.with(|t| t.borrow().contains_key(uid))
}

pub fn init() {
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:presence", |_| update_all());
    dom::on_el(doc.as_ref(), "ts:profile", |_| update_all());
    dom::on_el(doc.as_ref(), "ts:activity", |_| update("self"));
    dom::on_el(doc.as_ref(), "ts:status", |_| update("self"));
}
