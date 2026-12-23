//! Server UI: rail icons, channel sidebar with voice occupants, channel view
//! (replies, edits, reactions, mentions, slow mode), member list with hoisted
//! roles, member card, invite cards (port of js/ui/server-view.js).

use crate::i18n::{format_time, t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::space::servers::{self as X, SubmitError};
use crate::{dom, state, storage, toast};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use teamsync_core::server_state::{self as ss, p as P, ServerState};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

/// Kanalda ilk çizilen olay sayısı; "daha eski" düğmesi bu kadar artırır.
const WINDOW: usize = 400;
const GROUP_GAP: f64 = 7.0 * 60.0 * 1000.0;
const PANEL_KEY: &str = "teamsync_server_members_panel";

mod icon {
    pub const HASH: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><line x1="4" y1="9" x2="20" y2="9"/><line x1="4" y1="15" x2="20" y2="15"/><line x1="10" y1="3" x2="8" y2="21"/><line x1="16" y1="3" x2="14" y2="21"/></svg>"#;
    pub const VOICE: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg>"#;
    pub const LOCK: &str = r#"<svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>"#;
    pub const GEAR: &str = r#"<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-2.82 1.17V21a2 2 0 0 1-4 0v-.09a1.65 1.65 0 0 0-2.82-1.17l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 3.1 14H3a2 2 0 0 1 0-4h.09a1.65 1.65 0 0 0 1.17-2.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9.9 3.1V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 2.82 1.17l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 20.9 10H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#;
    pub const PLUS: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>"#;
    pub const MIC_OFF: &str = r#"<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="2" y1="2" x2="22" y2="22"/><path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2"/><path d="M5 10v2a7 7 0 0 0 12 5"/><path d="M15 9.34V5a3 3 0 0 0-5.68-1.33"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12"/></svg>"#;
    pub const DEAF: &str = r#"<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="2" y1="2" x2="22" y2="22"/><path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 3-6.7"/><path d="M9.5 3.3A9 9 0 0 1 21 12v7"/></svg>"#;
    pub const CROWN: &str = r##"<svg viewBox="0 0 24 24" width="14" height="14" fill="#f0b232" stroke="none"><path d="M2 7l5 5 5-8 5 8 5-5-2 12H4z"/></svg>"##;
    pub const HOST: &str = r#"<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="3" width="20" height="7" rx="2"/><rect x="2" y="14" width="20" height="7" rx="2"/><line x1="6" y1="6.5" x2="6.01" y2="6.5"/><line x1="6" y1="17.5" x2="6.01" y2="17.5"/></svg>"#;
    pub const REACT: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" y1="9" x2="9.01" y2="9"/><line x1="15" y1="9" x2="15.01" y2="9"/></svg>"#;
    pub const REPLY: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="9 17 4 12 9 7"/><path d="M20 18v-2a4 4 0 0 0-4-4H4"/></svg>"#;
    pub const EDIT: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z"/></svg>"#;
    pub const TRASH: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6M14 11v6"/><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/></svg>"#;
}

#[derive(Default)]
struct View {
    active_sid: Option<String>,
    view_sid: Option<String>,
    view_ch: Option<String>,
    reply_to: Option<(String, String)>,
    editing: Option<String>,
    cooldown: HashMap<String, f64>,
    /// Kanal başına gönderilmemiş metin (kanal değişince karışmasın).
    drafts: HashMap<String, String>,
    /// "Daha eski" ile pencereye eklenen olay sayısı.
    extra: usize,
    /// Sonraki çizimde ekrandaki mesaj yerinde kalsın.
    hold: bool,
}

thread_local! {
    static V: RefCell<View> = RefCell::new(View::default());
    static RENDER_TOKEN: Cell<u32> = const { Cell::new(0) };
    static COOLDOWN_TIMER: dom::Interval = const { dom::Interval::new() };
    static HYDRATING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn me() -> String {
    state::friend_id()
}
fn v<R>(f: impl FnOnce(&mut View) -> R) -> R {
    V.with(|x| f(&mut x.borrow_mut()))
}
fn view_sid() -> Option<String> {
    v(|x| x.view_sid.clone())
}
fn view_ch() -> Option<String> {
    v(|x| x.view_ch.clone())
}
fn active_sid() -> Option<String> {
    v(|x| x.active_sid.clone())
}

fn channel_key(sid: Option<&str>, ch: Option<&str>) -> Option<String> {
    Some(format!("{}|{}", sid?, ch?))
}
fn current_key() -> Option<String> {
    v(|x| channel_key(x.view_sid.as_deref(), x.view_ch.as_deref()))
}

/// Görünen kanalı değiştirir; yazılan metin eski kanalın taslağı olarak kalır.
fn set_channel(sid: Option<String>, ch: Option<String>) {
    let old = current_key();
    let new = channel_key(sid.as_deref(), ch.as_deref());
    v(|x| {
        x.view_sid = sid;
        x.view_ch = ch;
    });
    if old == new {
        return;
    }
    let input = dom::input("srv-input");
    let typed = input.as_ref().map(|i| i.value()).unwrap_or_default();
    let next = v(|x| {
        x.reply_to = None;
        x.editing = None;
        x.extra = 0;
        if let Some(k) = old {
            if typed.trim().is_empty() {
                x.drafts.remove(&k);
            } else {
                x.drafts.insert(k, typed);
            }
        }
        new.and_then(|k| x.drafts.remove(&k)).unwrap_or_default()
    });
    if let Some(i) = input {
        i.set_value(&next);
    }
}

fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let s: String = if words.len() > 1 {
        words[0].chars().take(1).chain(words[1].chars().take(1)).collect()
    } else {
        words.first().copied().unwrap_or("?").chars().take(2).collect()
    };
    s.chars().map(crate::util::tr_upper).collect()
}

pub fn server_icon_html(name: &str, icon: &str, size: u32, seed: &str) -> String {
    if !icon.is_empty() && ss::valid_icon(icon) {
        return format!(r#"<img class="srv-icon-img" src="{}" alt="" draggable="false" style="width:{size}px;height:{size}px" />"#, esc(icon));
    }
    format!(
        r#"<span class="srv-icon-initials" style="background:{};font-size:{}px">{}</span>"#,
        ui::color_from_string(if seed.is_empty() { name } else { seed }),
        (size as f64 * 0.36).round(),
        esc(&initials(if name.is_empty() { "?" } else { name }))
    )
}

fn perms_in(sid: &str, ch: Option<&str>) -> u32 {
    let me = me();
    X::with_state(sid, |st| match ch {
        Some(c) => ss::channel_perms(st, &me, c),
        None => ss::base_perms(st, &me),
    })
    .unwrap_or(0)
}

fn can(sid: &str, bit: u32, ch: Option<&str>) -> bool {
    ss::has(perms_in(sid, ch), bit)
}

pub fn can_manage_anything(sid: &str) -> bool {
    let p = perms_in(sid, None);
    [P::MANAGE_SERVER, P::MANAGE_ROLES, P::MANAGE_CHANNELS, P::KICK_MEMBERS, P::BAN_MEMBERS].iter().any(|b| ss::has(p, *b))
}

pub fn member_avatar(sid: &str, fid: &str, size: u32, with_status: bool) -> String {
    let pres = X::member_presence(sid, fid);
    let name = X::member_name(sid, fid);
    let is_me = fid == me();
    let prof = if is_me { Some(crate::shell::profile::mine()) } else { crate::shell::profile::profile_of(fid) }.unwrap_or_default();
    let src = if is_me { state::with(|s| s.my_avatar.clone()) } else { pres.as_ref().map(|p| p.av.clone()) };
    let status = with_status.then(|| pres.as_ref().map(|p| if p.online { if p.st.is_empty() { "online".to_string() } else { p.st.clone() } } else { "offline".into() }).unwrap_or_else(|| "offline".into()));
    ui::avatar_html(&Avatar {
        src: src.as_deref(),
        name: &name,
        seed: Some(fid),
        size,
        status: status.as_deref(),
        frame: &prof.frame,
        color: Some(&prof.avatar_color),
        ..Default::default()
    })
}

fn name_style(st: &ServerState, fid: &str) -> String {
    let c = ss::member_color(st, fid);
    if c.is_empty() {
        String::new()
    } else {
        format!(r#" style="color:{}""#, esc(&c))
    }
}

pub fn member_count_text(n: usize) -> String {
    tv(if n == 1 { "servers.memberCountOne" } else { "servers.memberCount" }, &[("n", &n)])
}

pub fn render_rail() {
    let Some(host) = dom::by_id("rail-spaces") else { return };
    let active = active_sid();
    let list = X::list();
    let html: String = list
        .iter()
        .map(|s| {
            // Yalnız baş harfler anlamsız duruyordu: ad görünür, ipucu "Sunucu: ad".
            let label = esc(&tv(if s.online { "servers.railLabel" } else { "servers.railOffline" }, &[("name", &s.name)]));
            let is_active = active.as_deref() == Some(s.sid.as_str());
            format!(
                r#"
      <button type="button" class="rail-btn rail-server {} {} {}"
        data-sid="{}" title="{label}" aria-label="{label}"{} data-i18n-ignore>
        <span class="rail-pill"></span>
        <span class="rail-icon">{}</span>
        <span class="rail-server-name" aria-hidden="true">{}</span>
        {}
      </button>"#,
                if is_active { "active" } else { "" },
                if s.online { "" } else { "is-offline" },
                if s.unread > 0 { "has-unread" } else { "" },
                esc(&s.sid),
                if is_active { r#" aria-current="page""# } else { "" },
                server_icon_html(&s.name, &s.icon, 48, &s.sid),
                esc(&s.name),
                if s.mentions > 0 { format!(r#"<span class="rail-badge">{}</span>"#, if s.mentions > 99 { "99+".into() } else { s.mentions.to_string() }) } else { String::new() }
            )
        })
        .collect();
    host.set_inner_html(&format!("{html}{}", if list.is_empty() { "" } else { r#"<div class="rail-sep rail-sep-servers"></div>"# }));
    if let Some(a) = dom::qs_in(&host, ".rail-server.active") {
        let o = web_sys::ScrollIntoViewOptions::new();
        o.set_block(web_sys::ScrollLogicalPosition::Nearest);
        o.set_inline(web_sys::ScrollLogicalPosition::Nearest);
        a.scroll_into_view_with_scroll_into_view_options(&o);
    }
    sync_rail_overflow();
}

/// Sunucu şeridi taşınca kenarlar solar (css .is-overflow-*).
fn sync_rail_overflow() {
    let Some(host) = dom::by_id("rail-spaces") else { return };
    let max = host.scroll_width() - host.client_width();
    let left = host.scroll_left();
    for (cls, on) in [("is-overflow-start", max > 1 && left > 1), ("is-overflow-end", max > 1 && left < max - 1)] {
        if dom::has_class(&host, cls) != on {
            dom::toggle_class(&host, cls, on);
        }
    }
}

pub fn set_active_server(sid: Option<&str>) {
    let changed = v(|x| {
        let ch = x.active_sid.as_deref() != sid;
        x.active_sid = sid.map(str::to_string);
        ch
    });
    if changed {
        render_rail();
        render_side();
    }
}

pub fn render_side() {
    let (Some(name_el), Some(scroll)) = (dom::by_id("ss-name"), dom::by_id("ss-scroll")) else { return };
    let banner = dom::by_id("ss-banner");
    let (icon_el, hdr) = (dom::by_id("ss-icon"), dom::by_id("ss-header"));
    dom::set_text_id("ss-overline", &t("servers.overline"));
    let menu = t("servers.headerMenu");
    let set_label = |label: &str| {
        if let Some(h) = &hdr {
            h.set_title(&menu);
            dom::set_attr(h, "aria-label", label);
        }
    };
    let Some(sid) = active_sid().filter(|s| X::exists(s)) else {
        set_label(&menu);
        if let Some(i) = &icon_el {
            i.set_inner_html("");
        }
        dom::set_text(&name_el, "");
        scroll.set_inner_html("");
        return;
    };
    let rec = X::rec_of(&sid).unwrap_or_default();
    let me = me();
    let ready = X::with_state(&sid, |st| st.members.contains_key(&me)).unwrap_or(false);
    let sname = X::with_state(&sid, |st| st.name.clone()).or_else(|| rec["name"].as_str().map(str::to_string)).unwrap_or_default();
    dom::set_text(&name_el, &sname);
    set_label(&format!("{menu}: {sname}"));
    if let Some(i) = &icon_el {
        let icon = X::with_state(&sid, |st| st.icon.clone()).filter(|i| !i.is_empty()).or_else(|| rec["icon"].as_str().map(str::to_string)).unwrap_or_default();
        i.set_inner_html(&server_icon_html(&sname, &icon, 32, &sid));
    }
    if !ready {
        scroll.set_inner_html(&format!(r#"<div class="ss-empty">{}</div>"#, esc(&t("servers.syncing"))));
        render_banner(&sid, banner.as_ref());
        return;
    }
    let online = X::is_online(&sid);
    let manage = can(&sid, P::MANAGE_CHANNELS, None);
    let (vs, vc) = (view_sid(), view_ch());
    let my_vc = X::my_voice_channel();
    let html = X::with_state(&sid, |st| {
        let is_private = |c: &ss::Channel| c.overrides.get(ss::EVERYONE).is_some_and(|o| o.d & P::VIEW_CHANNEL != 0);
        let head = |label: String, kind: &str| {
            format!(
                r#"<div class="ss-section"><span>{}</span>{}</div>"#,
                esc(&label),
                if manage { format!(r#"<button type="button" class="ss-add" data-add-ch="{kind}" title="{}">{}</button>"#, esc(&t("servers.createChannel")), icon::PLUS) } else { String::new() }
            )
        };
        let gear = |id: &str| if manage { format!(r#"<button type="button" class="ss-ch-gear" data-ch-settings="{}" title="{}">{}</button>"#, esc(id), esc(&t("servers.editChannel")), icon::GEAR) } else { String::new() };
        let lock = |c: &ss::Channel| if is_private(c) { format!(r#"<i class="ss-lock">{}</i>"#, icon::LOCK) } else { String::new() };
        let text_rows: String = ss::visible_channels(st, &me, Some("text"))
            .iter()
            .map(|c| {
                let unread = rec["unread"][&c.id].as_u64().unwrap_or(0);
                let mentions = rec["mentions"][&c.id].as_u64().unwrap_or(0);
                format!(
                    r#"<div class="ss-ch {} {}" data-ch="{}" data-kind="text" role="button" tabindex="0"><span class="ss-ch-icon">{}{}</span><span class="ss-ch-name">{}</span>{}{}</div>"#,
                    if vs.as_deref() == Some(sid.as_str()) && vc.as_deref() == Some(c.id.as_str()) { "active" } else { "" },
                    if unread > 0 { "has-unread" } else { "" },
                    esc(&c.id),
                    icon::HASH,
                    lock(c),
                    esc(&c.name),
                    if mentions > 0 { format!(r#"<span class="ts-count-badge">{mentions}</span>"#) } else { String::new() },
                    gear(&c.id)
                )
            })
            .collect();
        let voice_rows: String = ss::visible_channels(st, &me, Some("voice"))
            .iter()
            .map(|c| {
                let people = X::voice_of(&sid, &c.id);
                let plist = if people.is_empty() {
                    String::new()
                } else {
                    let li: String = people
                        .iter()
                        .map(|p| {
                            format!(
                                r#"<li class="ss-vp" data-member="{}">{}<span class="ss-vp-name"{}>{}</span>{}<span class="ss-vp-icons">{}</span>{}</li>"#,
                                esc(&p.fid),
                                member_avatar(&sid, &p.fid, 24, false),
                                name_style(st, &p.fid),
                                esc(&X::member_name(&sid, &p.fid)),
                                if p.live { format!(r#"<span class="ss-live">{}</span>"#, esc(&t("servers.live"))) } else { String::new() },
                                if p.deaf { icon::DEAF } else if p.mute { icon::MIC_OFF } else { "" },
                                ui::since_html(p.since, "ss-vp-time")
                            )
                        })
                        .collect();
                    format!(r#"<ul class="ss-voice-people">{li}</ul>"#)
                };
                format!(
                    r#"<div class="ss-ch ss-voice {}" data-ch="{}" data-kind="voice" role="button" tabindex="0"><span class="ss-ch-icon">{}{}</span><span class="ss-ch-name">{}</span>{}</div>{plist}"#,
                    if my_vc.as_ref().is_some_and(|(s, ch)| *s == sid && *ch == c.id) { "is-connected" } else { "" },
                    esc(&c.id),
                    icon::VOICE,
                    lock(c),
                    esc(&c.name),
                    gear(&c.id)
                )
            })
            .collect();
        let empty = |k: &str| format!(r#"<div class="ss-empty-small">{}</div>"#, esc(&t(k)));
        format!(
            "{}{}{}{}",
            head(t("servers.textChannels"), "text"),
            if text_rows.is_empty() { empty("servers.noTextChannels") } else { text_rows },
            head(t("servers.voiceChannels"), "voice"),
            if voice_rows.is_empty() { empty("servers.noVoiceChannels") } else { voice_rows }
        )
    })
    .unwrap_or_default();
    dom::toggle_class(&scroll, "is-offline", !online);
    scroll.set_inner_html(&html);
    render_banner(&sid, banner.as_ref());
}

fn render_banner(sid: &str, banner: Option<&HtmlElement>) {
    let Some(banner) = banner else { return };
    let me = me();
    let offer_from = X::with_state(sid, |st| st.host_offers.contains(&me).then(|| st.owner.clone())).flatten();
    if let Some(owner) = offer_from {
        banner.set_class_name("ss-banner is-offer");
        banner.set_inner_html(&format!(
            r#"
        <strong>{}</strong>
        <span>{}</span>
        <div class="ss-banner-actions">
          <button type="button" class="btn-pri btn-sm" data-host-offer="accept">{}</button>
          <button type="button" class="btn-sec btn-sm" data-host-offer="decline">{}</button>
        </div>"#,
            esc(&t("servers.hostOfferTitle")),
            esc(&tv("servers.hostOfferBody", &[("name", &X::member_name(sid, &owner))])),
            esc(&t("servers.accept")),
            esc(&t("servers.decline"))
        ));
        return;
    }
    if X::exists(sid) && !X::is_online(sid) {
        banner.set_class_name("ss-banner is-offline is-compact");
        banner.set_title(&t("servers.offlineBody"));
        banner.set_inner_html(&format!(r#"<strong><i class="inv-dot"></i>{}</strong><span>{}</span>"#, esc(&t("servers.offlineTitle")), esc(&t("servers.readOnly"))));
        return;
    }
    banner.set_title("");
    banner.set_class_name("ss-banner hidden");
    banner.set_inner_html("");
}

pub fn show_error(e: &SubmitError) {
    let key = match e.reason.as_str() {
        "slow" => return,
        "offline" => "servers.errOffline",
        "perm" => "servers.errPerm",
        "timeout" => "servers.errTimeout",
        "clock" => "servers.errClock",
        "invite" => "servers.errInvite",
        "banned" => "servers.errBanned",
        "notfound" => "servers.errNotFound",
        "owner" => "servers.errOwner",
        "network" => "servers.errNetwork",
        _ => "servers.errGeneric",
    };
    toast::danger(&t(key));
}

/// Runs an action, toasting its error; true on success.
pub async fn run<T>(f: impl std::future::Future<Output = Result<T, SubmitError>>) -> bool {
    match f.await {
        Ok(_) => true,
        Err(e) => {
            show_error(&e);
            false
        }
    }
}

fn open_server_menu(anchor: Element) {
    let Some(sid) = active_sid() else { return };
    let me = me();
    let Some((is_owner, sname, my_name)) = X::with_state(&sid, |st| (st.owner == me, st.name.clone(), st.members.get(&me).map(|m| m.name.clone()).unwrap_or_default())) else { return };
    let mut items: Vec<(&str, String, &str)> = Vec::new();
    if can(&sid, P::CREATE_INVITE, None) {
        items.push(("invite", t("servers.invitePeople"), "is-accent"));
    }
    if can_manage_anything(&sid) {
        items.push(("settings", t("servers.settings"), ""));
    }
    if can(&sid, P::MANAGE_CHANNELS, None) {
        items.push(("channel", t("servers.createChannel"), ""));
    }
    items.push(("hosting", t("servers.hosting"), ""));
    items.push(("nick", t("servers.changeNick"), ""));
    items.push(("read", t("servers.markRead"), ""));
    if is_owner {
        items.push(("delete", t("servers.deleteServer"), "is-danger"));
    } else {
        items.push(("leave", t("servers.leave"), "is-danger"));
    }
    let html = format!(
        r#"<div class="ts-menu srv-menu">{}</div>"#,
        items.iter().map(|(k, l, c)| format!(r#"<button type="button" class="ts-menu-item {c}" data-srv-menu="{k}">{}</button>"#, esc(l))).collect::<String>()
    );
    let pop = ui::popover(&html, Anchor::El(anchor), "ts-menu-pop srv-menu-pop", "bottom", None);
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-srv-menu]") else { return };
        ui::close_popover();
        let (sid, sname, my_name) = (sid.clone(), sname.clone(), my_name.clone());
        let k = dom::data(&b, "srvMenu").unwrap_or_default();
        dom::spawn(async move {
            match k.as_str() {
                "invite" => crate::space::server_dialogs::open_invite(&sid, None),
                "settings" => crate::space::server_dialogs::open_settings(&sid, None),
                "channel" => crate::space::server_dialogs::open_create_channel(&sid, "text"),
                "hosting" => crate::space::server_dialogs::open_settings(&sid, Some("hosting")),
                "nick" => {
                    if let Some(name) = crate::modals::prompt(&t("servers.changeNick"), &t("servers.changeNickDesc"), &my_name, &my_name, 40).await {
                        let n = name.trim().to_string();
                        if !n.is_empty() && n != my_name {
                            run(X::act(&sid, "member.rename", serde_json::json!({ "name": n }))).await;
                        }
                    }
                }
                "read" => {
                    let chs: Vec<String> = X::with_state(&sid, |st| st.channels.keys().cloned().collect()).unwrap_or_default();
                    for ch in chs {
                        X::mark_read(&sid, &ch);
                    }
                    render_side();
                }
                "leave" => {
                    if crate::modals::confirm(&t("servers.leave"), &tv("servers.leaveConfirm", &[("name", &sname)])).await {
                        let _ = X::leave(&sid).await;
                        crate::shell::core::set_view("friends", None);
                    }
                }
                "delete" => {
                    if crate::modals::confirm(&t("servers.deleteServer"), &tv("servers.deleteConfirm", &[("name", &sname)])).await {
                        run(X::act(&sid, "srv.delete", serde_json::json!({}))).await;
                    }
                }
                _ => {}
            }
        });
    });
}

fn pick_channel(sid: &str) -> Option<String> {
    let me = me();
    let last = X::rec_of(sid).and_then(|r| r["lastCh"].as_str().map(str::to_string));
    X::with_state(sid, |st| {
        if !st.members.contains_key(&me) {
            return None;
        }
        let vis = ss::visible_channels(st, &me, Some("text"));
        if let Some(l) = last.filter(|l| vis.iter().any(|c| c.id == *l)) {
            return Some(l);
        }
        vis.first().map(|c| c.id.clone())
    })
    .flatten()
}

pub fn show(sid: &str) {
    show_ch(sid, None);
}

pub fn show_ch(sid: &str, ch: Option<&str>) {
    if !X::exists(sid) {
        return;
    }
    let changed_server = view_sid().as_deref() != Some(sid);
    let next = match ch {
        Some(c) => Some(c.to_string()),
        None if changed_server || view_ch().is_none() => pick_channel(sid),
        None => view_ch(),
    };
    let changed = next != view_ch() || changed_server;
    set_channel(Some(sid.to_string()), next.clone());
    set_active_server(Some(sid));
    render_header();
    render_composer();
    render_members();
    render_messages(true);
    render_typing();
    render_side();
    if let Some(ch) = next {
        let (s2, c2) = (sid.to_string(), ch.clone());
        dom::spawn(async move {
            X::open_channel(&s2, &c2).await;
            if view_sid().as_deref() == Some(s2.as_str()) {
                render_messages(false);
            }
        });
        if changed {
            dom::set_timeout(30, || {
                if let Some(i) = dom::input("srv-input").filter(|i| !i.disabled()) {
                    let _ = i.focus();
                }
            });
        }
    }
    render_rail();
}

pub fn viewing_channel(sid: &str) -> Option<String> {
    if crate::shell::core::current_view() != "server" || view_sid().as_deref() != Some(sid) || !dom::document().has_focus().unwrap_or(false) {
        return None;
    }
    view_ch()
}

fn render_header() {
    let (Some(sid), ch) = (view_sid(), view_ch()) else { return };
    let info = X::with_state(&sid, |st| (st.name.clone(), ch.as_ref().and_then(|c| st.channels.get(c)).map(|c| (c.name.clone(), c.topic.clone()))));
    let (sname, channel) = info.unwrap_or_default();
    dom::set_text_id("srvh-name", &channel.as_ref().map(|c| c.0.clone()).unwrap_or(sname));
    if let Some(tp) = dom::by_id("srvh-topic") {
        let topic = channel.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        dom::set_text(&tp, &topic);
        tp.set_title(&topic);
    }
    dom::class_id("srv-invite-btn", "hidden", !X::with_state(&sid, |_| ()).is_some() || !can(&sid, P::CREATE_INVITE, None));
    if let Some(h) = dom::qs(".srvh-hash") {
        dom::toggle_class(&h, "hidden", channel.is_none());
    }
}

fn text_html(text: &str) -> String {
    let html = esc(text);
    let my = state::my_name().to_lowercase();
    let mut out = String::new();
    let chars: Vec<char> = html.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let name: String = chars[i + 1..].iter().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-')).take(40).collect();
            if name.chars().count() >= 2 {
                let low = name.to_lowercase();
                let hit = (!my.is_empty() && low == my) || low == "everyone" || low == "herkes";
                out.push_str(&format!(r#"<span class="srv-mention {}">@{name}</span>"#, if hit { "is-me" } else { "" }));
                i += 1 + name.chars().count();
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `teamsync://invite/CODE` links → placeholder cards hydrated later.
pub fn invite_card_html(text: &str) -> String {
    let mut codes: Vec<String> = Vec::new();
    let low = text.to_lowercase();
    let mut from = 0;
    while let Some(i) = low[from..].find("teamsync://invite/") {
        let start = from + i + "teamsync://invite/".len();
        let code: String = text[start..].chars().take(10).collect::<String>().to_uppercase();
        if code.chars().count() == 10 && ss::valid_code(&code) && !codes.contains(&code) {
            codes.push(code);
        }
        from = start;
    }
    codes
        .iter()
        .take(3)
        .map(|c| {
            format!(
                r#"<div class="inv-card" data-invite="{}" data-i18n-ignore><div class="inv-card-label">{}</div><div class="inv-card-body"><span class="inv-card-icon"></span><span class="inv-card-copy"><strong>{}</strong><small></small></span><button type="button" class="btn-pri btn-sm inv-card-btn" disabled>{}</button></div></div>"#,
                esc(c),
                esc(&t("servers.inviteCardLabel")),
                esc(&t("servers.inviteLoading")),
                esc(&t("servers.joinShort"))
            )
        })
        .collect()
}

fn mentions_me_text(st: &ServerState, e: &Value) -> bool {
    let name = state::my_name();
    let author = e["author"].as_str().unwrap_or("");
    if name.is_empty() || author == me() {
        return false;
    }
    let text = e["body"]["text"].as_str().unwrap_or("").to_lowercase();
    if text.contains(&format!("@{}", name.to_lowercase())) {
        return true;
    }
    ss::has(ss::base_perms(st, author), P::MANAGE_SERVER) && (text.contains("@everyone") || text.contains("@herkes"))
}

pub fn render_messages(force_bottom: bool) {
    let (Some(sid), ch) = (view_sid(), view_ch()) else { return };
    let Some(host) = dom::by_id("srv-messages") else { return };
    let me = me();
    let rec = X::rec_of(&sid).unwrap_or_default();
    let ready = X::with_state(&sid, |st| st.members.contains_key(&me)).unwrap_or(false);
    let rname = rec["name"].as_str().unwrap_or("").to_string();
    if !ready {
        host.set_inner_html(&format!(
            r#"<div class="srv-empty"><div class="srv-empty-icon">{}</div><h2>{}</h2><p>{}</p></div>"#,
            server_icon_html(&rname, rec["icon"].as_str().unwrap_or(""), 80, &sid),
            esc(&rname),
            esc(&t("servers.syncingLong"))
        ));
        return;
    }
    let Some(ch) = ch else {
        let (n, i) = X::with_state(&sid, |st| (st.name.clone(), st.icon.clone())).unwrap_or_default();
        host.set_inner_html(&format!(
            r#"<div class="srv-empty"><div class="srv-empty-icon">{}</div><h2>{}</h2><p>{}</p></div>"#,
            server_icon_html(&n, &i, 80, &sid),
            esc(&n),
            esc(&t("servers.noChannelsVisible"))
        ));
        return;
    };
    let token = RENDER_TOKEN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    dom::spawn(async move {
        let window = WINDOW + v(|x| x.extra);
        let mut events = crate::space::store::channel_events(&sid, &ch, f64::INFINITY, f64::NEG_INFINITY, window + 1, true).await;
        let has_local = events.len() > window;
        if has_local {
            events.remove(0);
        }
        if RENDER_TOKEN.with(|t| t.get()) != token || view_sid().as_deref() != Some(sid.as_str()) || view_ch().as_deref() != Some(ch.as_str()) {
            return;
        }
        let near_bottom = host.scroll_height() - host.client_height() - host.scroll_top() < 80;
        let (prev_h, prev_top) = (host.scroll_height(), host.scroll_top());
        let mut deleted = HashSet::new();
        let mut edits: HashMap<String, Value> = HashMap::new();
        let mut reactions: HashMap<String, Vec<(String, HashSet<String>)>> = HashMap::new();
        let by_id: HashMap<String, Value> = events.iter().filter(|e| e["type"] == "msg").map(|e| (e["id"].as_str().unwrap_or("").to_string(), e.clone())).collect();
        for e in &events {
            let b = &e["body"];
            let target = b["target"].as_str().unwrap_or("").to_string();
            match e["type"].as_str() {
                Some("msg.del") => {
                    deleted.insert(target);
                }
                Some("msg.edit") => {
                    if by_id.get(&target).is_some_and(|t| t["author"] == e["author"]) && edits.get(&target).is_none_or(|x| x["ts"].as_f64() < e["ts"].as_f64()) {
                        edits.insert(target, e.clone());
                    }
                }
                Some("react") => {
                    let list = reactions.entry(target).or_default();
                    let em = b["e"].as_str().unwrap_or("").to_string();
                    let idx = list.iter().position(|(x, _)| *x == em).unwrap_or_else(|| {
                        list.push((em, HashSet::new()));
                        list.len() - 1
                    });
                    let a = e["author"].as_str().unwrap_or("").to_string();
                    if b["op"] == "remove" {
                        list[idx].1.remove(&a);
                    } else {
                        list[idx].1.insert(a);
                    }
                }
                _ => {}
            }
        }
        let html = X::with_state(&sid, |st| {
            let channel_name = st.channels.get(&ch).map(|c| c.name.clone()).unwrap_or_default();
            let more = X::history_more(&sid, &ch);
            let can_older = has_local || (!X::is_host(&sid) && X::is_online(&sid) && events.len() >= 20 && more != Some(false));
            let mut out = format!(
                r#"{}<div class="dmx-intro srv-intro"><span class="srv-intro-hash">{}</span><h2>{}</h2><p>{}</p></div>"#,
                if can_older { format!(r#"<div class="srv-older"><button type="button" class="btn-sec btn-sm" data-older>{}</button></div>"#, esc(&t("servers.loadOlder"))) } else { String::new() },
                icon::HASH,
                esc(&tv("servers.welcomeChannel", &[("name", &channel_name)])),
                esc(&tv("servers.channelStart", &[("name", &channel_name)]))
            );
            let manages = ss::has(ss::channel_perms(st, &me, &ch), P::MANAGE_MESSAGES);
            let cp = ss::channel_perms(st, &me, &ch);
            let (can_react, can_send) = (ss::has(cp, P::ADD_REACTIONS), ss::has(cp, P::SEND_MESSAGES));
            let editing = v(|x| x.editing.clone());
            let mut msgs: Vec<(Value, bool)> = events.iter().filter(|e| e["type"] == "msg").map(|e| (e.clone(), false)).collect();
            msgs.extend(X::pending_for(&sid, &ch).into_iter().filter(|p| !by_id.contains_key(p["id"].as_str().unwrap_or(""))).map(|p| (p, true)));
            let mut prev: Option<Value> = None;
            let mut last_day = String::new();
            let mut open = false;
            let close = |out: &mut String, open: &mut bool| {
                if *open {
                    out.push_str("</div></div>");
                    *open = false;
                }
            };
            for (e, pending) in &msgs {
                let id = e["id"].as_str().unwrap_or("").to_string();
                if deleted.contains(&id) {
                    continue;
                }
                let ts = e["ts"].as_f64().unwrap_or(0.0);
                let day = crate::shell::dm::day_label(ts);
                if day != last_day {
                    close(&mut out, &mut open);
                    let d = crate::js::call(js_sys::Date::new(&ts.into()).as_ref(), "toLocaleDateString", &[]).ok().and_then(|v| v.as_string()).unwrap_or_default();
                    out.push_str(&format!(r#"<div class="dmx-day"><span>{}</span></div>"#, esc(&d)));
                    last_day = day;
                    prev = None;
                }
                let author = e["author"].as_str().unwrap_or("").to_string();
                let reply_target = e["body"]["reply"].as_str().and_then(|r| by_id.get(r)).cloned();
                let cont = reply_target.is_none() && prev.as_ref().is_some_and(|p| p["author"] == author.as_str() && ts - p["ts"].as_f64().unwrap_or(0.0) < GROUP_GAP);
                if !cont {
                    close(&mut out, &mut open);
                    let reply_line = reply_target
                        .as_ref()
                        .map(|t| {
                            let tid = t["id"].as_str().unwrap_or("");
                            let ta = t["author"].as_str().unwrap_or("");
                            let ttext = if deleted.contains(tid) {
                                crate::i18n::t("servers.deletedMessage")
                            } else {
                                edits.get(tid).map(|x| x["body"]["text"].as_str().unwrap_or("").to_string()).unwrap_or_else(|| t["body"]["text"].as_str().unwrap_or("").to_string())
                            };
                            format!(
                                r#"<div class="srv-reply-ref" data-jump="{}"><span class="srv-reply-curve"></span>{}<strong{}>{}</strong><span>{}</span></div>"#,
                                esc(tid),
                                member_avatar(&sid, ta, 16, false),
                                name_style(st, ta),
                                esc(&X::member_name(&sid, ta)),
                                esc(&ttext.chars().take(120).collect::<String>())
                            )
                        })
                        .unwrap_or_default();
                    out.push_str(&format!(
                        r#"<div class="dmx-group {}" data-sender="{}">{reply_line}<button type="button" class="dmx-av" data-member="{}">{}</button><div class="dmx-main"><div class="dmx-head"><button type="button" class="dmx-name" data-member="{}"{}>{}</button><time>{}</time></div>"#,
                        if reply_target.is_some() { "has-reply" } else { "" },
                        if author == me { "me" } else { "them" },
                        esc(&author),
                        member_avatar(&sid, &author, 40, false),
                        esc(&author),
                        name_style(st, &author),
                        esc(&X::member_name(&sid, &author)),
                        esc(&format_time(ts, None))
                    ));
                    open = true;
                }
                let edit = edits.get(&id);
                let text = edit.map(|x| x["body"]["text"].as_str().unwrap_or("").to_string()).unwrap_or_else(|| e["body"]["text"].as_str().unwrap_or("").to_string());
                let mine = author == me;
                let tools = if *pending {
                    String::new()
                } else {
                    let mut tl = String::new();
                    if can_react {
                        tl.push_str(&format!(r#"<button type="button" class="msg-tool" data-sreact="{}" title="{}">{}</button>"#, esc(&id), esc(&t("emoji.addReaction")), icon::REACT));
                    }
                    if can_send {
                        tl.push_str(&format!(r#"<button type="button" class="msg-tool" data-sreply="{}" title="{}">{}</button>"#, esc(&id), esc(&t("servers.reply")), icon::REPLY));
                    }
                    if mine {
                        tl.push_str(&format!(r#"<button type="button" class="msg-tool" data-sedit="{}" title="{}">{}</button>"#, esc(&id), esc(&t("servers.edit")), icon::EDIT));
                    }
                    if mine || manages {
                        tl.push_str(&format!(r#"<button type="button" class="msg-tool is-danger" data-sdel="{}" title="{}">{}</button>"#, esc(&id), esc(&t("groups.deleteMessage")), icon::TRASH));
                    }
                    format!(r#"<div class="msg-tools">{tl}</div>"#)
                };
                let body = if editing.as_deref() == Some(id.as_str()) {
                    format!(r#"<div class="srv-edit"><input type="text" class="srv-edit-input" maxlength="4000" value="{}" /><small>{}</small></div>"#, esc(&text), esc(&t("servers.editHint")))
                } else {
                    format!(
                        "{}{}{}",
                        if crate::shell::emoji::is_jumbo(&text) { format!(r#"<span class="emoji-jumbo">{}</span>"#, esc(&text)) } else { text_html(&text) },
                        if edit.is_some() { format!(r#"<span class="srv-edited">{}</span>"#, esc(&t("servers.edited"))) } else { String::new() },
                        invite_card_html(&text)
                    )
                };
                let rx = reactions
                    .get(&id)
                    .map(|list| {
                        let chips: String = list
                            .iter()
                            .filter(|(_, s)| !s.is_empty())
                            .map(|(em, s)| format!(r#"<button type="button" class="rx {}" data-srx="{}" data-mid="{}"><span class="rx-e">{}</span><span class="rx-n">{}</span></button>"#, if s.contains(&me) { "rx-mine" } else { "" }, esc(em), esc(&id), esc(em), s.len()))
                            .collect();
                        if chips.is_empty() { String::new() } else { format!(r#"<div class="rx-row">{chips}</div>"#) }
                    })
                    .unwrap_or_default();
                out.push_str(&format!(
                    r#"<div class="dmx-msg {} {}" data-mid="{}">{}{tools}<div class="dmx-content">{body}{rx}</div></div>"#,
                    if *pending { "is-pending" } else { "" },
                    if mentions_me_text(st, e) { "is-mention" } else { "" },
                    esc(&id),
                    if cont { format!(r#"<time class="dmx-hover-time">{}</time>"#, esc(&format_time(ts, None))) } else { String::new() }
                ));
                prev = Some(e.clone());
            }
            close(&mut out, &mut open);
            out
        });
        let Some(html) = html else { return };
        // Düzenleme sürerken gelen mesaj yazılanı silmesin.
        let typed = dom::qs_in(&host, ".srv-edit-input").map(|i| {
            let mid = dom::closest_el(&i, ".dmx-msg").and_then(|m| dom::data(&m, "mid"));
            let focused = dom::active_element().is_some_and(|a| a.is_same_node(Some(&i)));
            let i: HtmlInputElement = i.unchecked_into();
            let sel = (i.selection_start().ok().flatten().unwrap_or(0), i.selection_end().ok().flatten().unwrap_or(0));
            (mid, i.value(), sel, focused)
        });
        host.set_inner_html(&html);
        if let Some(editing) = v(|x| x.editing.clone()) {
            if let Some(i) = dom::qs_in(&host, ".srv-edit-input").map(|i| i.unchecked_into::<HtmlInputElement>()) {
                match typed.filter(|d| d.0.as_deref() == Some(editing.as_str())) {
                    Some((_, text, sel, focused)) => {
                        i.set_value(&text);
                        if focused {
                            let _ = i.focus();
                            let _ = i.set_selection_range(sel.0, sel.1);
                        }
                    }
                    None => {
                        let _ = i.focus();
                        let n = i.value().encode_utf16().count() as u32;
                        let _ = i.set_selection_range(n, n);
                    }
                }
            }
        }
        if v(|x| std::mem::take(&mut x.hold)) {
            host.set_scroll_top(host.scroll_height() - prev_h + prev_top);
        } else if force_bottom || near_bottom {
            dom::scroll_to_bottom(&host);
        } else if host.scroll_height() != prev_h && prev_top < 40 {
            host.set_scroll_top(host.scroll_height() - prev_h + prev_top);
        }
        hydrate_all(&host);
    });
}

fn cooldown_left() -> f64 {
    let key = format!("{}|{}", view_sid().unwrap_or_default(), view_ch().unwrap_or_default());
    (v(|x| x.cooldown.get(&key).copied()).unwrap_or(0.0) - dom::now()).max(0.0)
}

fn slow_label(sec: u32) -> String {
    if sec < 60 {
        tv("servers.seconds", &[("n", &sec)])
    } else if sec < 3600 {
        tv("servers.minutes", &[("n", &((sec as f64 / 60.0).round() as u32))])
    } else {
        tv("servers.hours", &[("n", &((sec as f64 / 3600.0).round() as u32))])
    }
}

pub fn render_composer() {
    let (Some(input), Some(note)) = (dom::input("srv-input"), dom::by_id("srv-composer-note")) else { return };
    let sid = view_sid().unwrap_or_default();
    let ch = view_ch();
    let chinfo = X::with_state(&sid, |st| ch.as_ref().and_then(|c| st.channels.get(c)).map(|c| (c.name.clone(), c.slow)));
    let has_st = chinfo.is_some();
    let channel = chinfo.flatten();
    let mut disabled = false;
    let mut placeholder = channel.as_ref().map(|c| tv("servers.messageTo", &[("name", &c.0)])).unwrap_or_default();
    let mut note_html = String::new();
    if channel.is_none() {
        disabled = true;
        placeholder.clear();
    } else if !X::is_online(&sid) {
        disabled = true;
        placeholder = t("servers.offlineComposer");
    } else if !can(&sid, P::SEND_MESSAGES, ch.as_deref()) {
        disabled = true;
        placeholder = t("servers.noSendPerm");
    }
    let left = cooldown_left();
    if !disabled && left > 0.0 {
        disabled = true;
        placeholder = tv("servers.slowWait", &[("t", &ui::format_elapsed(left + 999.0))]);
    }
    if let Some((_, slow)) = channel.as_ref().filter(|c| c.1 > 0 && !disabled) {
        note_html = format!(r#"<span class="srv-slow-note">{} {}</span>"#, ui::icon("clock", 12), esc(&tv("servers.slowOn", &[("t", &slow_label(*slow))])));
    }
    let reply = v(|x| x.reply_to.clone());
    if let Some((_, author)) = &reply {
        note_html = format!(
            r#"<span class="srv-replying">{}</span><button type="button" class="srv-reply-cancel" data-reply-cancel title="{}">×</button>{note_html}"#,
            esc(&tv("servers.replyingTo", &[("name", &X::member_name(&sid, author))])),
            esc(&t("common.close"))
        );
    }
    input.set_disabled(disabled);
    input.set_placeholder(&placeholder);
    if let Some(area) = dom::qs(".srv-input-area") {
        dom::toggle_class(&area, "is-disabled", disabled);
    }
    note.set_inner_html(&note_html);
    dom::toggle_class(&note, "hidden", note_html.is_empty());
    dom::toggle_class(&note, "is-reply", reply.is_some());
    if left > 0.0 && !COOLDOWN_TIMER.with(|t| t.active()) {
        COOLDOWN_TIMER.with(|t| {
            t.set(1000, || {
                if cooldown_left() <= 0.0 {
                    COOLDOWN_TIMER.with(|t| t.clear());
                }
                render_composer();
            })
        });
    }
    if let Some(off) = dom::by_id("srv-offline") {
        let show = has_st && !X::is_online(&sid);
        dom::toggle_class(&off, "hidden", !show);
        off.set_inner_html(&if show { format!("<strong>{}</strong> {}", esc(&t("servers.offlineTitle")), esc(&t("servers.offlineBody"))) } else { String::new() });
    }
}

async fn send() {
    let (Some(input), Some(sid), Some(ch)) = (dom::input("srv-input"), view_sid(), view_ch()) else { return };
    if input.disabled() {
        return;
    }
    let text = input.value();
    if text.trim().is_empty() {
        return;
    }
    let reply = v(|x| x.reply_to.take()).map(|(id, _)| id);
    input.set_value("");
    crate::shell::typing::local_sent(&format!("srv:{sid}:{ch}"));
    let slow = X::with_state(&sid, |st| st.channels.get(&ch).map(|c| c.slow)).flatten().unwrap_or(0);
    let exempt = can(&sid, P::MANAGE_MESSAGES, Some(&ch)) || can(&sid, P::MANAGE_CHANNELS, None);
    let key = format!("{sid}|{ch}");
    if slow > 0 && !exempt {
        v(|x| x.cooldown.insert(key.clone(), dom::now() + slow as f64 * 1000.0));
    }
    render_composer();
    dom::set_timeout(30, || render_messages(true));
    let sent = X::send_message(&sid, &ch, &text, reply.as_deref()).await;
    let here = current_key().as_deref() == Some(key.as_str());
    if let Err(e) = sent {
        // Gönderilemeyen metin yazıldığı kanala döner, açık olan başka kanala değil.
        if here && input.value().is_empty() {
            input.set_value(&text);
        } else if !here {
            v(|x| {
                x.drafts.entry(key.clone()).or_insert_with(|| text.clone());
            });
        }
        if e.reason == "slow" && e.wait > 0.0 {
            v(|x| x.cooldown.insert(key, dom::now() + e.wait));
        } else {
            v(|x| x.cooldown.remove(&key));
        }
        show_error(&e);
        render_composer();
    }
    if here {
        render_messages(true);
    }
}

fn panel_open() -> bool {
    storage::get(PANEL_KEY).as_deref() != Some("0")
}

fn render_members() {
    dom::class_id("view-server", "panel-open", panel_open());
    dom::class_id("srv-members-toggle", "active", panel_open());
    let Some(panel) = dom::by_id("srv-members-panel") else { return };
    let Some(sid) = view_sid() else { return };
    let html = X::with_state(&sid, |st| {
        let mut buckets: Vec<(String, String, Vec<String>)> = ss::sorted_roles(st).into_iter().filter(|r| r.hoist && r.id != ss::EVERYONE).map(|r| (r.id.clone(), r.name.clone(), Vec::new())).collect();
        buckets.push(("online".into(), t("servers.onlineSection"), Vec::new()));
        buckets.push(("offline".into(), t("servers.offlineSection"), Vec::new()));
        for fid in st.members.keys() {
            let online = X::member_presence(&sid, fid).is_some_and(|p| p.online);
            let key = if !online {
                "offline".to_string()
            } else {
                ss::hoist_role(st, fid).map(|r| r.id.clone()).filter(|id| buckets.iter().any(|b| b.0 == *id)).unwrap_or_else(|| "online".into())
            };
            if let Some(b) = buckets.iter_mut().find(|b| b.0 == key) {
                b.2.push(fid.clone());
            }
        }
        let row = |fid: &str| {
            let online = X::member_presence(&sid, fid).is_some_and(|p| p.online);
            let act = if state::is_friend(fid) { crate::shell::status::presence_of(fid) } else { None };
            let sub = act
                .as_ref()
                .and_then(|a| a["act"]["n"].as_str().map(str::to_string))
                .map(|n| format!(r#"<span class="srv-member-sub">{}{}</span>"#, ui::GAMEPAD_SVG, esc(&n)))
                .unwrap_or_default();
            format!(
                r#"<li class="srv-member {}" data-member="{}">{}<span class="srv-member-copy"><span class="srv-member-line"><span class="srv-member-name"{}>{}</span>{}{}</span>{sub}</span></li>"#,
                if online { "" } else { "is-offline" },
                esc(fid),
                member_avatar(&sid, fid, 32, true),
                name_style(st, fid),
                esc(&X::member_name(&sid, fid)),
                if fid == st.owner { format!(r#"<span class="srv-badge" title="{}">{}</span>"#, esc(&t("servers.owner")), icon::CROWN) } else { String::new() },
                if st.hosts.iter().any(|h| h == fid) { format!(r#"<span class="srv-badge srv-host-badge" title="{}">{}</span>"#, esc(&t("servers.hostBadge")), icon::HOST) } else { String::new() }
            )
        };
        let sections: String = buckets
            .iter_mut()
            .filter(|b| !b.2.is_empty())
            .map(|b| {
                b.2.sort_by_key(|f| X::member_name(&sid, f).to_lowercase());
                format!(r#"<div class="srv-members-head">{} — {}</div><ul class="srv-member-list">{}</ul>"#, esc(&b.1), b.2.len(), b.2.iter().map(|f| row(f)).collect::<String>())
            })
            .collect();
        format!(r#"<div class="srv-members">{sections}</div>"#)
    });
    panel.set_inner_html(&html.unwrap_or_default());
}

pub fn open_member_card(sid: &str, fid: &str, anchor: Element) {
    let me = me();
    let Some(html) = X::with_state(sid, |st| {
        let m = st.members.get(fid).map(|m| (m.joined_at, true)).or_else(|| st.former.get(fid).map(|_| (0.0, false)))?;
        let is_me = fid == me;
        let is_friend = state::is_friend(fid);
        let roles = ss::member_roles(st, fid);
        let can_roles = ss::has(ss::base_perms(st, &me), P::MANAGE_ROLES) && (is_me || ss::outranks(st, &me, fid));
        let assignable: Vec<&ss::Role> =
            if can_roles { ss::sorted_roles(st).into_iter().filter(|r| r.id != ss::EVERYONE && ss::can_manage_role(st, &me, &r.id) && !roles.iter().any(|x| x.id == r.id)).collect() } else { Vec::new() };
        let mut actions: Vec<(&str, String, &str)> = Vec::new();
        let base = ss::base_perms(st, &me);
        if !is_me && is_friend {
            actions.push(("dm", t("servers.sendMessage"), ""));
        }
        if !is_me && !is_friend {
            actions.push(("friend", t("servers.addFriend"), ""));
        }
        if !is_me && m.1 && ss::has(base, P::KICK_MEMBERS) && ss::outranks(st, &me, fid) {
            actions.push(("kick", t("servers.kick"), "is-danger"));
        }
        if !is_me && ss::has(base, P::BAN_MEMBERS) && ss::outranks(st, &me, fid) {
            actions.push(("ban", t("servers.ban"), "is-danger"));
        }
        if !is_me && st.owner == me && m.1 && !st.hosts.iter().any(|h| h == fid) && !st.host_offers.iter().any(|h| h == fid) {
            actions.push(("host", t("servers.offerHost"), ""));
        }
        let color = ss::member_color(st, fid);
        let since = if m.1 {
            let d = crate::js::call(js_sys::Date::new(&m.0.into()).as_ref(), "toLocaleDateString", &[]).ok().and_then(|v| v.as_string()).unwrap_or_default();
            format!(r#"<div class="srv-card-since">{}</div>"#, esc(&tv("servers.memberSince", &[("date", &d)])))
        } else {
            String::new()
        };
        let role_chips: String = roles
            .iter()
            .map(|r| {
                format!(
                    r#"<span class="srv-role-chip"><i style="background:{}"></i>{}{}</span>"#,
                    esc(if r.color.is_empty() { "#99aab5" } else { &r.color }),
                    esc(&r.name),
                    if can_roles && ss::can_manage_role(st, &me, &r.id) { format!(r#"<button type="button" data-role-remove="{}" title="{}">×</button>"#, esc(&r.id), esc(&t("servers.removeRole"))) } else { String::new() }
                )
            })
            .collect();
        let add = if assignable.is_empty() {
            String::new()
        } else {
            format!(
                r#"<select class="srv-role-add"><option value="">＋ {}</option>{}</select>"#,
                esc(&t("servers.addRole")),
                assignable.iter().map(|r| format!(r#"<option value="{}">{}</option>"#, esc(&r.id), esc(&r.name))).collect::<String>()
            )
        };
        let acts = if actions.is_empty() {
            String::new()
        } else {
            format!(r#"<div class="srv-card-actions">{}</div>"#, actions.iter().map(|(k, l, c)| format!(r#"<button type="button" class="btn-sec btn-sm {c}" data-card-act="{k}">{}</button>"#, esc(l))).collect::<String>())
        };
        Some(format!(
            r#"
      <div class="srv-card">
        <div class="srv-card-banner" style="background:{}"></div>
        <div class="srv-card-av">{}</div>
        <div class="srv-card-body">
          <div class="srv-card-name">{}</div>
          <div class="srv-card-id">{}</div>
          {since}
          <div class="srv-card-label">{}</div>
          <div class="srv-card-roles">{role_chips}{}{add}</div>
          {acts}
        </div>
      </div>"#,
            esc(&if color.is_empty() { ui::color_from_string(fid) } else { color }),
            member_avatar(sid, fid, 80, true),
            esc(&X::member_name(sid, fid)),
            esc(fid),
            esc(&t("servers.roles")),
            if roles.is_empty() { format!(r#"<span class="srv-card-none">{}</span>"#, esc(&t("servers.noRoles"))) } else { String::new() },
        ))
    })
    .flatten() else {
        return;
    };
    let pop = ui::popover(&html, Anchor::El(anchor), "srv-card-pop", "left", None);
    let (s1, f1) = (sid.to_string(), fid.to_string());
    dom::on_el(&pop, "change", move |e| {
        let Some(sel) = dom::closest(&e, ".srv-role-add") else { return };
        let rid = dom::el_value(&sel);
        if rid.is_empty() {
            return;
        }
        ui::close_popover();
        let (s, f) = (s1.clone(), f1.clone());
        dom::spawn(async move {
            run(X::act(&s, "member.roles", serde_json::json!({ "fid": f, "add": [rid], "remove": [] }))).await;
        });
    });
    let (s2, f2) = (sid.to_string(), fid.to_string());
    dom::on_el(&pop, "click", move |e| {
        let (sid, fid) = (s2.clone(), f2.clone());
        if let Some(rm) = dom::closest(&e, "[data-role-remove]") {
            ui::close_popover();
            let rid = dom::data(&rm, "roleRemove").unwrap_or_default();
            dom::spawn(async move {
                run(X::act(&sid, "member.roles", serde_json::json!({ "fid": fid, "add": [], "remove": [rid] }))).await;
            });
            return;
        }
        let Some(b) = dom::closest(&e, "[data-card-act]") else { return };
        ui::close_popover();
        let k = dom::data(&b, "cardAct").unwrap_or_default();
        let name = X::member_name(&sid, &fid);
        dom::spawn(async move {
            match k.as_str() {
                "dm" => crate::dm::open_dm(&fid),
                "friend" => {
                    dom::set_value("friend-id-input", &fid);
                    dom::click_id("btn-add-friend");
                }
                "kick" => {
                    if crate::modals::confirm(&t("servers.kick"), &tv("servers.kickConfirm", &[("name", &name)])).await {
                        run(X::act(&sid, "member.kick", serde_json::json!({ "fid": fid }))).await;
                    }
                }
                "ban" => {
                    if let Some(reason) = crate::modals::prompt(&t("servers.ban"), &tv("servers.banConfirm", &[("name", &name)]), "", &t("servers.banReason"), 120).await {
                        run(X::act(&sid, "ban.add", serde_json::json!({ "fid": fid, "reason": reason }))).await;
                    }
                }
                "host" => {
                    if crate::modals::confirm_with(&t("servers.offerHost"), &tv("servers.offerHostConfirm", &[("name", &name)]), false, "").await && run(X::act(&sid, "host.offer", serde_json::json!({ "fid": fid }))).await {
                        toast::ok(&tv("servers.offerHostSent", &[("name", &name)]));
                    }
                }
                _ => {}
            }
        });
    });
}

fn hydrate_invite(card: HtmlElement) {
    let Some(code) = dom::data(&card, "invite") else { return };
    dom::set_attr(&card, "data-ready", "1");
    let key = format!("{code}|{}", js_sys::Math::random());
    HYDRATING.with(|h| h.borrow_mut().insert(key.clone()));
    dom::spawn(async move {
        let (copy, icn, btn) = (dom::qs_in(&card, ".inv-card-copy"), dom::qs_in(&card, ".inv-card-icon"), dom::qs_in(&card, ".inv-card-btn"));
        match X::peek_invite(&code).await {
            Ok(info) => {
                let sid = info["sid"].as_str().unwrap_or("").to_string();
                let me = me();
                let local = X::with_state(&sid, |st| (st.members.contains_key(&me), st.members.len(), st.members.keys().filter(|f| X::member_presence(&sid, f).is_some_and(|p| p.online)).count()));
                let joined = local.is_some_and(|l| l.0);
                let members = if joined { local.map(|l| l.1).unwrap_or(0) } else { info["members"].as_u64().unwrap_or(0) as usize };
                let online = if joined { local.map(|l| l.2).unwrap_or(0) } else { info["online"].as_u64().unwrap_or(0) as usize };
                let name = info["name"].as_str().unwrap_or("").to_string();
                if let Some(i) = icn {
                    i.set_inner_html(&server_icon_html(&name, info["icon"].as_str().unwrap_or(""), 48, &sid));
                }
                if let Some(c) = copy {
                    c.set_inner_html(&format!(
                        r#"<strong>{}</strong><small><i class="inv-dot is-online"></i>{} <i class="inv-dot"></i>{}</small>"#,
                        esc(&name),
                        esc(&tv("servers.onlineCount", &[("n", &online)])),
                        esc(&member_count_text(members))
                    ));
                }
                if let Some(b) = btn {
                    crate::js::set(b.as_ref(), "disabled", false);
                    dom::set_text(&b, &t(if joined { "servers.joined" } else { "servers.joinShort" }));
                    dom::toggle_class(&b, "is-joined", joined);
                    let b2 = b.clone();
                    dom::on_el(&b, "click", move |_| {
                        if joined {
                            crate::shell::core::set_view("server", Some(&sid));
                            return;
                        }
                        crate::js::set(b2.as_ref(), "disabled", true);
                        dom::set_text(&b2, &t("servers.joining"));
                        let (code, name, b3) = (code.clone(), name.clone(), b2.clone());
                        dom::spawn(async move {
                            match X::join_with_invite(&code).await {
                                Ok(sid) => {
                                    crate::shell::core::set_view("server", Some(&sid));
                                    toast::ok(&tv("servers.joinedToast", &[("name", &name)]));
                                }
                                Err(e) => {
                                    show_error(&e);
                                    crate::js::set(b3.as_ref(), "disabled", false);
                                    dom::set_text(&b3, &t("servers.joinShort"));
                                }
                            }
                        });
                    });
                }
            }
            Err(_) => {
                if let Some(i) = icn {
                    i.set_inner_html(r#"<span class="inv-card-dead">?</span>"#);
                }
                if let Some(c) = copy {
                    c.set_inner_html(&format!("<strong>{}</strong><small>{}</small>", esc(&t("servers.inviteInvalid")), esc(&t("servers.inviteInvalidDesc"))));
                }
                if let Some(b) = btn {
                    b.remove();
                }
            }
        }
        HYDRATING.with(|h| h.borrow_mut().remove(&key));
    });
}

fn hydrate_all(root: &Element) {
    for c in dom::qsa_in(root, ".inv-card[data-invite]:not([data-ready])") {
        hydrate_invite(c);
    }
}

fn render_typing() {
    let Some(line) = dom::by_id("srv-typing") else { return };
    let txt = match (view_sid(), view_ch()) {
        (Some(s), Some(c)) => crate::shell::typing::text(&format!("srv:{s}:{c}")),
        _ => String::new(),
    };
    line.set_inner_html(&crate::shell::typing::line_html(&txt));
}

async fn find_event(id: &str) -> Option<Value> {
    let (sid, ch) = (view_sid()?, view_ch()?);
    crate::space::store::get_event(id).await.filter(|e| e["gid"] == sid.as_str() && e["ch"] == ch.as_str())
}

fn detail(e: &web_sys::Event) -> JsValue {
    e.dyn_ref::<web_sys::CustomEvent>().map(|c| c.detail()).unwrap_or(JsValue::NULL)
}

pub fn bind() {
    if let Some(r) = dom::by_id("rail-spaces") {
        dom::on_el(&r, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-sid]") {
                crate::shell::core::set_view("server", dom::data(&b, "sid").as_deref());
            }
        });
        dom::on_el(&r, "contextmenu", |e| {
            let Some(b) = dom::closest(&e, "[data-sid]") else { return };
            e.prevent_default();
            let sid = dom::data(&b, "sid").unwrap_or_default();
            crate::shell::core::set_view("server", Some(&sid));
            // Görünüm değişince şerit yeniden çizilir: menü yeni düğmeye bağlanır.
            let fresh = dom::qs(&format!("#rail-spaces [data-sid=\"{}\"]", crate::util::css_escape(&sid)));
            open_server_menu(fresh.map_or_else(|| b.into(), Into::into));
        });
        // Dikey tekerlek şeridi yatay kaydırır (kaydırma çubuğu gizli).
        let r2 = r.clone();
        dom::on_el(&r, "wheel", move |e| {
            let Some(w) = e.dyn_ref::<web_sys::WheelEvent>() else { return };
            if r2.scroll_width() > r2.client_width() && w.delta_y().abs() > w.delta_x().abs() {
                r2.set_scroll_left(r2.scroll_left() + w.delta_y() as i32);
                e.prevent_default();
            }
        });
        dom::on_el(&r, "scroll", |_| sync_rail_overflow());
        dom::on_el(dom::window().as_ref(), "resize", |_| sync_rail_overflow());
    }
    dom::on_click("ss-header", |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) {
            open_server_menu(a);
        }
    });
    if let Some(b) = dom::by_id("ss-banner") {
        dom::on_el(&b, "click", |e| {
            let (Some(btn), Some(sid)) = (dom::closest(&e, "[data-host-offer]"), active_sid()) else { return };
            let accept = dom::data(&btn, "hostOffer").as_deref() == Some("accept");
            dom::spawn(async move {
                if accept {
                    if run(X::act(&sid, "host.accept", serde_json::json!({}))).await {
                        toast::ok(&t("servers.nowHost"));
                    }
                } else {
                    run(X::act(&sid, "host.decline", serde_json::json!({}))).await;
                }
            });
        });
    }
    if let Some(sc) = dom::by_id("ss-scroll") {
        dom::on_el(&sc, "click", |e| {
            let Some(sid) = active_sid() else { return };
            if let Some(a) = dom::closest(&e, "[data-add-ch]") {
                crate::space::server_dialogs::open_create_channel(&sid, &dom::data(&a, "addCh").unwrap_or_default());
                return;
            }
            if let Some(g) = dom::closest(&e, "[data-ch-settings]") {
                e.stop_propagation();
                crate::space::server_dialogs::open_channel_settings(&sid, &dom::data(&g, "chSettings").unwrap_or_default());
                return;
            }
            if let Some(p) = dom::closest(&e, ".ss-vp[data-member]") {
                open_member_card(&sid, &dom::data(&p, "member").unwrap_or_default(), p.into());
                return;
            }
            let Some(row) = dom::closest(&e, ".ss-ch[data-ch]") else { return };
            let ch = dom::data(&row, "ch").unwrap_or_default();
            if dom::data(&row, "kind").as_deref() == Some("voice") {
                if X::my_voice_channel().is_some_and(|(s, c)| s == sid && c == ch) {
                    crate::shell::core::set_view("call", None);
                } else {
                    dom::spawn(async move {
                        X::join_voice(&sid, &ch).await;
                        render_side();
                    });
                }
            } else if crate::shell::core::current_view() == "server" && view_sid().as_deref() == Some(sid.as_str()) {
                show_ch(&sid, Some(&ch));
            } else {
                crate::shell::core::set_view("server", Some(&sid));
                show_ch(&sid, Some(&ch));
            }
        });
        dom::on_el(&sc, "keydown", |e| {
            if dom::key_of(&e) == "Enter" {
                if let Some(c) = dom::closest(&e, ".ss-ch") {
                    c.click();
                }
            }
        });
    }
    let input = dom::input("srv-input");
    crate::shell::emoji::attach(input.clone());
    if let Some(i) = input.clone() {
        dom::on_el(&i, "keypress", |e| {
            if dom::key_of(&e) == "Enter" {
                dom::spawn(send());
            }
        });
        let i2 = i.clone();
        dom::on_el(&i, "input", move |_| {
            if let (Some(s), Some(c)) = (view_sid(), view_ch()) {
                if !i2.value().trim().is_empty() {
                    X::send_typing(&s, &c);
                }
            }
        });
        let i3 = i.clone();
        dom::on_el(&i, "keydown", move |e| {
            let k = dom::key_of(&e);
            if k == "Escape" && v(|x| x.reply_to.take()).is_some() {
                render_composer();
            }
            if k == "ArrowUp" && i3.value().is_empty() {
                if let Some(m) = dom::qsa("#srv-messages .dmx-group[data-sender=\"me\"] .dmx-msg:not(.is-pending)").pop() {
                    v(|x| x.editing = dom::data(&m, "mid"));
                    render_messages(false);
                    e.prevent_default();
                }
            }
        });
    }
    dom::on_click("srv-send", |_| dom::spawn(send()));
    dom::on_click("srv-emoji-btn", |e| {
        if dom::input("srv-input").is_some_and(|i| i.disabled()) {
            return;
        }
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) {
            crate::shell::emoji::open_picker(Anchor::El(a), "top", |emoji| {
                if let Some(i) = dom::input("srv-input") {
                    i.set_value(&format!("{}{emoji}", i.value()));
                    let _ = i.focus();
                }
            });
        }
    });
    if let Some(n) = dom::by_id("srv-composer-note") {
        dom::on_el(&n, "click", |e| {
            if dom::closest(&e, "[data-reply-cancel]").is_some() {
                v(|x| x.reply_to = None);
                render_composer();
            }
        });
    }
    dom::on_click("srv-members-toggle", |_| {
        storage::set(PANEL_KEY, if panel_open() { "0" } else { "1" });
        render_members();
    });
    dom::on_click("srv-invite-btn", |_| {
        if let Some(s) = view_sid() {
            crate::space::server_dialogs::open_invite(&s, view_ch().as_deref());
        }
    });
    if let Some(p) = dom::by_id("srv-members-panel") {
        dom::on_el(&p, "click", |e| {
            if let (Some(r), Some(s)) = (dom::closest(&e, "[data-member]"), view_sid()) {
                open_member_card(&s, &dom::data(&r, "member").unwrap_or_default(), r.into());
            }
        });
    }
    if let Some(msgs) = dom::by_id("srv-messages") {
        let m2 = msgs.clone();
        dom::on_el(&msgs, "click", move |e| {
            let (Some(sid), Some(ch)) = (view_sid(), view_ch()) else { return };
            if let Some(chip) = dom::closest(&e, "[data-srx]") {
                let (mid, em, mine) = (dom::data(&chip, "mid").unwrap_or_default(), dom::data(&chip, "srx").unwrap_or_default(), dom::has_class(&chip, "rx-mine"));
                dom::spawn(async move {
                    run(X::react(&sid, &ch, &mid, &em, mine)).await;
                });
                return;
            }
            if let Some(b) = dom::closest(&e, "[data-sreact]") {
                let mid = dom::data(&b, "sreact").unwrap_or_default();
                crate::shell::emoji::open_picker(Anchor::El(b.into()), "left", move |emoji| {
                    let (s, c, m) = (sid.clone(), ch.clone(), mid.clone());
                    dom::spawn(async move {
                        run(X::react(&s, &c, &m, &emoji, false)).await;
                    });
                });
                return;
            }
            if let Some(b) = dom::closest(&e, "[data-sreply]") {
                let id = dom::data(&b, "sreply").unwrap_or_default();
                dom::spawn(async move {
                    if let Some(ev) = find_event(&id).await {
                        v(|x| x.reply_to = Some((id, ev["author"].as_str().unwrap_or("").to_string())));
                        render_composer();
                        dom::focus_id("srv-input");
                    }
                });
                return;
            }
            if let Some(b) = dom::closest(&e, "[data-sedit]") {
                v(|x| x.editing = dom::data(&b, "sedit"));
                render_messages(false);
                return;
            }
            if let Some(d) = dom::closest(&e, "[data-sdel]") {
                let target = dom::data(&d, "sdel").unwrap_or_default();
                let shift = dom::as_mouse(&e).is_some_and(|m| m.shift_key());
                dom::spawn(async move {
                    if shift || crate::modals::confirm(&t("groups.deleteMessage"), &t("servers.deleteMessageConfirm")).await {
                        run(X::delete_message(&sid, &ch, &target)).await;
                    }
                });
                return;
            }
            if let Some(j) = dom::closest(&e, "[data-jump]") {
                let id = dom::data(&j, "jump").unwrap_or_default();
                if let Some(target) = dom::qs_in(&m2, &format!(".dmx-msg[data-mid=\"{}\"]", crate::util::css_escape(&id))) {
                    let o = web_sys::ScrollIntoViewOptions::new();
                    o.set_block(web_sys::ScrollLogicalPosition::Center);
                    target.scroll_into_view_with_scroll_into_view_options(&o);
                    dom::add_class(&target, "is-flash");
                    dom::set_timeout(1200, move || dom::remove_class(&target, "is-flash"));
                }
                return;
            }
            if let Some(o) = dom::closest(&e, "[data-older]") {
                crate::js::set(o.as_ref(), "disabled", true);
                dom::spawn(async move {
                    // Önce bu cihazdaki daha eskiler, sonra barındırıcıdakiler.
                    let window = WINDOW + v(|x| x.extra);
                    let local = crate::space::store::channel_events(&sid, &ch, f64::INFINITY, f64::NEG_INFINITY, window + 1, true).await.len() > window;
                    if !local {
                        X::load_older(&sid, &ch).await;
                    }
                    if view_sid().as_deref() == Some(sid.as_str()) && view_ch().as_deref() == Some(ch.as_str()) {
                        v(|x| {
                            x.extra += WINDOW;
                            x.hold = true;
                        });
                        render_messages(false);
                    }
                });
                return;
            }
            if let Some(w) = dom::closest(&e, "[data-member]") {
                open_member_card(&sid, &dom::data(&w, "member").unwrap_or_default(), w.into());
            }
        });
        dom::on_el(&msgs, "keydown", |e| {
            let Some(input) = dom::closest(&e, ".srv-edit-input") else { return };
            match dom::key_of(&e).as_str() {
                "Escape" => {
                    v(|x| x.editing = None);
                    render_messages(false);
                }
                "Enter" => {
                    let mid = v(|x| x.editing.take()).unwrap_or_default();
                    let text = dom::el_value(&input).trim().to_string();
                    if !text.is_empty() {
                        if let (Some(s), Some(c)) = (view_sid(), view_ch()) {
                            dom::spawn(async move {
                                run(X::edit_message(&s, &c, &mid, &text)).await;
                            });
                        }
                    }
                    render_messages(false);
                }
                _ => {}
            }
        });
    }
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:servers", |_| {
        render_rail();
        render_side();
        crate::shell::friends::render_badges();
    });
    dom::on_el(doc.as_ref(), "ts:server", |e| {
        let d = detail(&e);
        let sid = crate::js::get_str(&d, "sid");
        let flag = |k: &str| crate::js::get_bool(&d, k).unwrap_or(false);
        if flag("removed") {
            if view_sid() == sid {
                set_channel(None, None);
                if crate::shell::core::current_view() == "server" {
                    crate::shell::core::set_view("friends", None);
                }
            }
            if active_sid() == sid {
                set_active_server(None);
            }
            render_rail();
            return;
        }
        if sid == active_sid() {
            render_side();
        }
        render_rail();
        if sid != view_sid() || crate::shell::core::current_view() != "server" {
            return;
        }
        let Some(vs) = view_sid() else { return };
        if flag("ctl") || flag("online") || flag("rekey") || flag("synced") {
            let ok = view_ch().is_some_and(|c| can(&vs, P::VIEW_CHANNEL, Some(&c)) && X::with_state(&vs, |st| st.channels.contains_key(&c)).unwrap_or(false));
            if !ok {
                let next = pick_channel(&vs);
                set_channel(Some(vs.clone()), next);
            }
            render_header();
            render_composer();
            render_members();
            render_messages(false);
            if let Some(c) = view_ch() {
                dom::spawn(async move { X::open_channel(&vs, &c).await });
            }
        } else {
            let chs: Vec<String> = crate::js::get_arr(&d, "chs").iter().filter_map(|c| c.as_string()).collect();
            if let Some(c) = view_ch().filter(|c| chs.contains(c)) {
                if viewing_channel(&vs).is_some() {
                    X::mark_read(&vs, &c);
                }
                let me = me();
                let mine = crate::js::get_arr(&d, "added").iter().any(|r| crate::js::get_str(&r, "author").as_deref() == Some(me.as_str()) && crate::js::get_str(&r, "ch").as_deref() == Some(c.as_str()));
                render_messages(mine);
            }
        }
    });
    dom::on_el(doc.as_ref(), "ts:server-presence", |e| {
        let sid = crate::js::get_str(&detail(&e), "sid");
        if sid.is_some() && sid == view_sid() {
            render_members();
            render_composer();
        }
        if sid.is_some() && sid == active_sid() {
            render_side();
        }
        render_rail();
    });
    dom::on_el(doc.as_ref(), "ts:server-voice", |e| {
        if crate::js::get_str(&detail(&e), "sid") == active_sid() {
            render_side();
        }
    });
    dom::on_el(doc.as_ref(), "ts:server-history", |e| {
        let d = detail(&e);
        if crate::js::get_str(&d, "sid") == view_sid() && crate::js::get_str(&d, "ch") == view_ch() {
            render_messages(false);
        }
    });
    dom::on_el(doc.as_ref(), "ts:server-host-offer", |e| {
        let sid = crate::js::get_str(&detail(&e), "sid");
        if let Some(s) = sid.filter(|s| Some(s.clone()) != active_sid()) {
            if let Some(name) = X::with_state(&s, |st| st.name.clone()) {
                toast::info(&tv("servers.hostOfferToast", &[("name", &name)]));
            }
        }
    });
    dom::on_el(doc.as_ref(), "ts:view", |_| {
        if crate::shell::core::current_view() != "server" {
            render_side();
        }
    });
    dom::on_el(dom::window().as_ref(), "focus", |_| {
        if let Some(s) = view_sid() {
            if let Some(c) = viewing_channel(&s) {
                X::mark_read(&s, &c);
            }
        }
    });
    crate::shell::typing::on_render("srv:", render_typing);
    // Invite cards appear in DMs, groups and servers: hydrate wherever added.
    let cb = Closure::<dyn FnMut(js_sys::Array)>::new(|muts: js_sys::Array| {
        for m in muts.iter() {
            let Ok(m) = m.dyn_into::<web_sys::MutationRecord>() else { continue };
            let nodes = m.added_nodes();
            for i in 0..nodes.length() {
                let Some(n) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else { continue };
                if n.matches(".inv-card[data-invite]:not([data-ready])").unwrap_or(false) {
                    hydrate_invite(n.unchecked_into());
                } else {
                    hydrate_all(&n);
                }
            }
        }
    });
    if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
        let init = web_sys::MutationObserverInit::new();
        init.set_child_list(true);
        init.set_subtree(true);
        let _ = mo.observe_with_options(&dom::body(), &init);
    }
    cb.forget();
    dom::set_interval(5000, || {
        if view_sid().is_some() && crate::shell::core::current_view() == "server" {
            render_composer();
        }
    });
    dom::set_interval(10_000, || {
        if active_sid().is_some() && dom::body().get_attribute("data-home").as_deref() == Some("server") {
            render_side();
        }
    });
}
