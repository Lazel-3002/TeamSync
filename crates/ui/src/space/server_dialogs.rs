//! Server windows: create, join by invite, invite (expiry + use limit),
//! create channel / channel settings (slow mode + channel permissions), server
//! settings (overview, roles, members, invites, bans, hosting) and Discover
//! (port of js/ui/server-dialogs.js).

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Avatar};
use crate::space::server_view::{self as UI, run, show_error};
use crate::space::servers as X;
use crate::{dom, state, toast};
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use teamsync_core::server_state::{self as ss, p as P, Invite, Override, ServerState};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

const DAY: f64 = 86_400_000.0;
const EXPIRY: [(f64, &str); 5] = [(DAY, "servers.exp1d"), (3.0 * DAY, "servers.exp3d"), (7.0 * DAY, "servers.exp7d"), (30.0 * DAY, "servers.exp30d"), (0.0, "servers.expNever")];
const MAX_USES: [u32; 7] = [0, 1, 5, 10, 25, 50, 100];
const PERM_ORDER: [(&str, u32); 12] = [
    ("VIEW_CHANNEL", P::VIEW_CHANNEL),
    ("SEND_MESSAGES", P::SEND_MESSAGES),
    ("ADD_REACTIONS", P::ADD_REACTIONS),
    ("CONNECT", P::CONNECT),
    ("CREATE_INVITE", P::CREATE_INVITE),
    ("MANAGE_MESSAGES", P::MANAGE_MESSAGES),
    ("MANAGE_CHANNELS", P::MANAGE_CHANNELS),
    ("MANAGE_ROLES", P::MANAGE_ROLES),
    ("KICK_MEMBERS", P::KICK_MEMBERS),
    ("BAN_MEMBERS", P::BAN_MEMBERS),
    ("MANAGE_SERVER", P::MANAGE_SERVER),
    ("ADMINISTRATOR", P::ADMINISTRATOR),
];
const ROLE_COLORS: [&str; 10] = ["#1abc9c", "#2ecc71", "#3498db", "#9b59b6", "#e91e63", "#f1c40f", "#e67e22", "#e74c3c", "#95a5a6", "#607d8b"];
const CAMERA_SVG: &str = r#"<svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"/><circle cx="12" cy="13" r="4"/></svg>"#;

fn me() -> String {
    state::friend_id()
}

fn can(sid: &str, bit: u32, ch: Option<&str>) -> bool {
    let me = me();
    X::with_state(sid, |st| ss::has(if let Some(c) = ch { ss::channel_perms(st, &me, c) } else { ss::base_perms(st, &me) }, bit)).unwrap_or(false)
}

fn set_disabled(el: &Element, v: bool) {
    let _ = el.toggle_attribute_with_force("disabled", v);
}

fn close_btn() -> String {
    format!(r#"<button type="button" class="srv-modal-x" data-close aria-label="{}">×</button>"#, esc(&t("common.close")))
}

fn date_str(ms: f64) -> String {
    crate::js::call(js_sys::Date::new(&ms.into()).as_ref(), "toLocaleDateString", &[]).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

fn low(s: &str) -> String {
    s.chars().map(|c| match c {
        'I' => 'ı',
        'İ' => 'i',
        _ => c.to_lowercase().next().unwrap_or(c),
    })
    .collect()
}

// ---------- generic window ----------

type Closer = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

#[derive(Clone)]
pub struct Modal {
    pub el: HtmlElement,
    pub overlay: HtmlElement,
    closer: Closer,
}

impl Modal {
    pub fn close(&self) {
        let f = self.closer.borrow_mut().take();
        if let Some(f) = f {
            f();
        }
    }
    pub fn q(&self, sel: &str) -> Option<HtmlElement> {
        dom::qs_in(&self.el, sel)
    }
    pub fn input(&self, sel: &str) -> Option<HtmlInputElement> {
        self.q(sel).map(|e| e.unchecked_into())
    }
    pub fn is_open(&self) -> bool {
        self.overlay.is_connected()
    }
}

fn is_target(e: &web_sys::Event, el: &Element) -> bool {
    e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()).is_some_and(|n| n.is_same_node(Some(el)))
}

pub fn modal(inner: &str, cls: &str, on_close: Option<Box<dyn FnOnce()>>) -> Modal {
    let overlay = dom::create_with("div", &format!("srv-modal-overlay {cls}"), &format!(r#"<div class="srv-modal" role="dialog" aria-modal="true">{inner}</div>"#));
    dom::set_attr(&overlay, "data-i18n-ignore", "");
    let _ = dom::body().append_child(&overlay);
    let el = dom::qs_in(&overlay, ".srv-modal").unwrap_or_else(|| overlay.clone());
    let closer: Closer = Rc::new(RefCell::new(None));
    let m = Modal { el, overlay: overlay.clone(), closer: closer.clone() };
    let m_key = m.clone();
    let ov = overlay.clone();
    let listener = dom::Listener::new(dom::document().as_ref(), "keydown", true, move |e| {
        if dom::key_of(&e) != "Escape" || dom::qs(".ts-popover, .emoji-ac:not(.hidden)").is_some() {
            return;
        }
        if !dom::qsa(".srv-modal-overlay").last().is_some_and(|l| l.is_same_node(Some(&ov))) {
            return;
        }
        e.stop_propagation();
        m_key.close();
    });
    let ov2 = overlay.clone();
    *closer.borrow_mut() = Some(Box::new(move || {
        if !ov2.is_connected() {
            return;
        }
        ov2.remove();
        dom::set_timeout(0, move || listener.remove());
        if let Some(f) = on_close {
            f();
        }
    }));
    let m_down = m.clone();
    dom::on_el(&overlay, "mousedown", move |e| {
        if is_target(&e, &m_down.overlay) {
            m_down.close();
        }
    });
    let m_click = m.clone();
    dom::on_el(&overlay, "click", move |e| {
        if dom::closest(&e, "[data-close]").is_some() {
            m_click.close();
        }
    });
    m
}

// ---------- icon ----------

/// Center-crops the image to a small webp/jpeg data URL (the server icon is
/// copied to everyone through the control event: ≤ ~38 KB).
pub async fn file_to_icon(file: web_sys::File) -> Result<String, &'static str> {
    if !file.type_().starts_with("image/") {
        return Err("type");
    }
    if file.size() > 10.0 * 1024.0 * 1024.0 {
        return Err("size");
    }
    let url = crate::util::object_url(&file);
    let img = web_sys::HtmlImageElement::new().map_err(|_| "type")?;
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    for (ev, ok) in [("load", true), ("error", false)] {
        let tx = tx.clone();
        dom::on_el(&img, ev, move |_| {
            if let Some(f) = tx.borrow_mut().take() {
                f(ok)
            }
        });
    }
    img.set_src(&url);
    let loaded = rx.await.unwrap_or(false);
    let out = (|| {
        if !loaded {
            return Err("type");
        }
        let (w, h) = (img.natural_width() as f64, img.natural_height() as f64);
        let s = w.min(h);
        for (size, q) in [(128u32, 0.85), (112, 0.75), (96, 0.7), (80, 0.6), (64, 0.55)] {
            let c: web_sys::HtmlCanvasElement = dom::create("canvas").unchecked_into();
            c.set_width(size);
            c.set_height(size);
            let Some(ctx) = c.get_context("2d").ok().flatten().and_then(|x| x.dyn_into::<web_sys::CanvasRenderingContext2d>().ok()) else { return Err("type") };
            let _ = ctx.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(&img, (w - s) / 2.0, (h - s) / 2.0, s, s, 0.0, 0.0, size as f64, size as f64);
            let mut out = c.to_data_url_with_type_and_encoder_options("image/webp", &q.into()).unwrap_or_default();
            if !out.starts_with("data:image/webp") {
                out = c.to_data_url_with_type_and_encoder_options("image/jpeg", &q.into()).unwrap_or_default();
            }
            if !out.is_empty() && out.len() <= 38_000 {
                return Ok(out);
            }
        }
        Err("size")
    })();
    crate::util::revoke_url(&url);
    out
}

fn icon_picker(current: &str, on_change: Rc<dyn Fn(String)>) -> HtmlElement {
    let wrap = dom::create_with("div", "srv-icon-pick", "");
    let value = Rc::new(RefCell::new(current.to_string()));
    let render: Rc<dyn Fn()> = {
        let (wrap, value) = (wrap.clone(), value.clone());
        Rc::new(move || {
            let v = value.borrow().clone();
            wrap.set_inner_html(&format!(
                r#"
        <label class="srv-icon-drop {}">
          {}
          <input type="file" accept="image/png,image/jpeg,image/webp,image/gif" hidden />
        </label>
        {}"#,
                if v.is_empty() { "" } else { "has-icon" },
                if v.is_empty() { format!(r#"<span class="srv-icon-drop-empty">{CAMERA_SVG}<small>{}</small></span>"#, esc(&t("servers.upload"))) } else { format!(r#"<img src="{}" alt="" />"#, esc(&v)) },
                if v.is_empty() { String::new() } else { format!(r#"<button type="button" class="srv-link-btn" data-icon-clear>{}</button>"#, esc(&t("servers.removeIcon"))) }
            ));
        })
    };
    {
        let (value, render, on_change) = (value.clone(), render.clone(), on_change.clone());
        dom::on_el(&wrap, "change", move |e| {
            let Some(input) = dom::closest(&e, "input[type=file]").map(|i| i.unchecked_into::<HtmlInputElement>()) else { return };
            let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
            let (value, render, on_change) = (value.clone(), render.clone(), on_change.clone());
            dom::spawn(async move {
                match file_to_icon(file).await {
                    Ok(v) => {
                        *value.borrow_mut() = v.clone();
                        render();
                        on_change(v);
                    }
                    Err(_) => toast::danger(&t("servers.iconError")),
                }
            });
        });
    }
    {
        let (value, render) = (value.clone(), render.clone());
        dom::on_el(&wrap, "click", move |e| {
            if dom::closest(&e, "[data-icon-clear]").is_some() {
                value.borrow_mut().clear();
                render();
                on_change(String::new());
            }
        });
    }
    render();
    wrap
}

// ---------- create server ----------

pub fn open_create() {
    let icon = Rc::new(RefCell::new(String::new()));
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-modal-head">
        <h2>{}</h2>
        <p>{}</p>
      </div>
      <div class="srv-modal-body">
        <div class="srv-create-icon"></div>
        <label class="srv-field"><span>{}</span><input type="text" class="srv-create-name" maxlength="60" /></label>
        <p class="srv-note">{}</p>
      </div>
      <div class="srv-modal-foot">
        <button type="button" class="btn-sec" data-close>{}</button>
        <button type="button" class="btn-pri srv-create-go">{}</button>
      </div>"#,
            close_btn(),
            esc(&t("servers.createTitle")),
            esc(&t("servers.createLead")),
            esc(&t("servers.serverName")),
            esc(&t("servers.hostedNote")),
            esc(&t("common.cancel")),
            esc(&t("servers.createBtn"))
        ),
        "srv-create-modal",
        None,
    );
    let (Some(name_input), Some(go)) = (m.input(".srv-create-name"), m.q(".srv-create-go")) else { return };
    name_input.set_value(&tv("servers.defaultName", &[("name", &state::my_name())]).chars().take(60).collect::<String>());
    if let Some(h) = m.q(".srv-create-icon") {
        let icon2 = icon.clone();
        let _ = h.append_child(&icon_picker("", Rc::new(move |v| *icon2.borrow_mut() = v)));
    }
    let submit: Rc<dyn Fn()> = {
        let (m, name_input, go) = (m.clone(), name_input.clone(), go.clone());
        Rc::new(move || {
            let name = name_input.value().trim().to_string();
            if name.is_empty() {
                let _ = name_input.focus();
                return;
            }
            set_disabled(&go, true);
            dom::set_text(&go, &t("servers.creating"));
            let (m, go, icon) = (m.clone(), go.clone(), icon.borrow().clone());
            dom::spawn(async move {
                match X::create_server(&name, &icon).await {
                    Ok(sid) => {
                        m.close();
                        crate::shell::core::set_view("server", Some(&sid));
                        dom::set_timeout(250, move || open_invite(&sid, None));
                    }
                    Err(e) => {
                        show_error(&e);
                        set_disabled(&go, false);
                        dom::set_text(&go, &t("servers.createBtn"));
                    }
                }
            });
        })
    };
    let s1 = submit.clone();
    dom::on_el(&go, "click", move |_| s1());
    dom::on_el(&name_input, "keydown", move |e| {
        if dom::key_of(&e) == "Enter" {
            submit();
        }
    });
    dom::set_timeout(30, move || {
        let _ = name_input.focus();
        name_input.select();
    });
}

// ---------- join with invite ----------

pub fn open_join(prefill: Option<&str>) {
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-modal-head">
        <h2>{}</h2>
        <p>{}</p>
      </div>
      <div class="srv-modal-body">
        <label class="srv-field"><span>{}</span><input type="text" class="srv-join-input" placeholder="teamsync://invite/ABCDE23456" autocomplete="off" /></label>
        <div class="srv-join-examples">{}<code>teamsync://invite/ABCDE23456</code><code>ABCDE-23456</code></div>
        <div class="srv-join-preview"></div>
      </div>
      <div class="srv-modal-foot">
        <button type="button" class="btn-sec" data-close>{}</button>
        <button type="button" class="btn-pri srv-join-go" disabled>{}</button>
      </div>"#,
            close_btn(),
            esc(&t("servers.joinTitle")),
            esc(&t("servers.joinLead")),
            esc(&t("servers.inviteLink")),
            esc(&t("servers.joinExamples")),
            esc(&t("common.cancel")),
            esc(&t("servers.joinBtn"))
        ),
        "srv-join-modal",
        None,
    );
    let (Some(input), Some(preview), Some(go)) = (m.input(".srv-join-input"), m.q(".srv-join-preview"), m.q(".srv-join-go")) else { return };
    let code: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let token = Rc::new(Cell::new(0u32));
    let check: Rc<dyn Fn()> = {
        let (input, preview, go, code) = (input.clone(), preview.clone(), go.clone(), code.clone());
        Rc::new(move || {
            let c = X::parse_invite(&input.value());
            if c == *code.borrow() {
                return;
            }
            *code.borrow_mut() = c.clone();
            set_disabled(&go, true);
            let Some(c) = c else {
                preview.set_inner_html(&if input.value().trim().is_empty() { String::new() } else { format!(r#"<div class="srv-join-err">{}</div>"#, esc(&t("servers.inviteBadFormat"))) });
                return;
            };
            token.set(token.get() + 1);
            let my = token.get();
            preview.set_inner_html(&format!(r#"<div class="srv-join-wait">{}</div>"#, esc(&t("servers.inviteLooking"))));
            let (preview, go, token) = (preview.clone(), go.clone(), token.clone());
            dom::spawn(async move {
                let res = X::peek_invite(&c).await;
                if my != token.get() {
                    return;
                }
                match res {
                    Ok(info) => {
                        let s = |k: &str| info[k].as_str().unwrap_or("").to_string();
                        let desc = s("desc");
                        preview.set_inner_html(&format!(
                            r#"
          <div class="srv-join-card">
            <span class="srv-join-icon">{}</span>
            <span><strong>{}</strong><small><i class="inv-dot is-online"></i>{} <i class="inv-dot"></i>{}</small>{}</span>
          </div>"#,
                            UI::server_icon_html(&s("name"), &s("icon"), 56, &s("sid")),
                            esc(&s("name")),
                            esc(&tv("servers.onlineCount", &[("n", &info["online"].as_u64().unwrap_or(0))])),
                            esc(&UI::member_count_text(info["members"].as_u64().unwrap_or(0) as usize)),
                            if desc.is_empty() { String::new() } else { format!("<em>{}</em>", esc(&desc)) }
                        ));
                        set_disabled(&go, false);
                    }
                    Err(e) => {
                        preview.set_inner_html(&format!(r#"<div class="srv-join-err">{}</div>"#, esc(&t(if e.reason == "invite" { "servers.errInvite" } else { "servers.inviteNotFound" }))));
                    }
                }
            });
        })
    };
    let c1 = check.clone();
    dom::on_el(&input, "input", move |_| c1());
    let submit: Rc<dyn Fn()> = {
        let (m, go, code) = (m.clone(), go.clone(), code.clone());
        Rc::new(move || {
            let Some(c) = code.borrow().clone() else { return };
            if go.has_attribute("disabled") {
                return;
            }
            set_disabled(&go, true);
            dom::set_text(&go, &t("servers.joining"));
            let (m, go) = (m.clone(), go.clone());
            dom::spawn(async move {
                match X::join_with_invite(&c).await {
                    Ok(sid) => {
                        m.close();
                        crate::shell::core::set_view("server", Some(&sid));
                    }
                    Err(e) => {
                        show_error(&e);
                        set_disabled(&go, false);
                        dom::set_text(&go, &t("servers.joinBtn"));
                    }
                }
            });
        })
    };
    let s1 = submit.clone();
    dom::on_el(&go, "click", move |_| s1());
    dom::on_el(&input, "keydown", move |e| {
        if dom::key_of(&e) == "Enter" {
            submit();
        }
    });
    if let Some(p) = prefill {
        input.set_value(p);
        check();
    }
    dom::set_timeout(30, move || {
        let _ = input.focus();
    });
}

// ---------- invite ----------

fn reusable_invite(st: &ServerState) -> Option<Invite> {
    let now = dom::now();
    let me = me();
    let mut list: Vec<&Invite> = ss::live_invites(st, now).into_iter().filter(|i| i.by == me && !i.public && i.max == 0 && i.exp > 0.0 && i.exp - now > 3.0 * DAY).collect();
    list.sort_by(|a, b| b.exp.total_cmp(&a.exp));
    list.first().map(|i| (*i).clone())
}

fn expiry_text(inv: &Invite) -> String {
    if inv.exp <= 0.0 {
        return t("servers.inviteNeverExpires");
    }
    let left = inv.exp - dom::now();
    if left < DAY {
        tv("servers.inviteExpiresHours", &[("n", &((left / 3_600_000.0).round().max(1.0) as u32))])
    } else {
        tv("servers.inviteExpiresDays", &[("n", &((left / DAY).round().max(1.0) as u32))])
    }
}

pub fn open_invite(sid: &str, ch: Option<&str>) {
    let Some((sname, ch_name)) = X::with_state(sid, |st| (st.name.clone(), ch.and_then(|c| st.channels.get(c)).map(|c| c.name.clone()).unwrap_or_default())) else { return };
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-modal-head srv-modal-head-left">
        <h2>{}</h2>
        {}
      </div>
      <div class="srv-modal-body">
        <input type="text" class="srv-invite-search" placeholder="{}" />
        <ul class="srv-invite-friends"></ul>
        <div class="srv-field-label">{}</div>
        <div class="srv-invite-link"><input type="text" readonly value="{}" /><button type="button" class="btn-pri btn-sm" data-copy disabled>{}</button></div>
        <div class="srv-invite-meta"><span class="srv-invite-exp"></span> <button type="button" class="srv-link-btn" data-edit-inv>{}</button></div>
        <div class="srv-invite-edit hidden">
          <label class="srv-field"><span>{}</span><select class="srv-inv-exp">{}</select></label>
          <label class="srv-field"><span>{}</span><select class="srv-inv-max">{}</select></label>
          <button type="button" class="btn-pri btn-sm" data-new-inv>{}</button>
        </div>
      </div>"#,
            close_btn(),
            esc(&tv("servers.inviteTitle", &[("name", &sname)])),
            if ch_name.is_empty() { String::new() } else { format!(r#"<p class="srv-invite-ch"># {}</p>"#, esc(&ch_name)) },
            esc(&t("servers.searchFriends")),
            esc(&t("servers.orSendLink")),
            esc(&t("servers.creatingInvite")),
            esc(&t("servers.copy")),
            esc(&t("servers.editInvite")),
            esc(&t("servers.expireAfter")),
            EXPIRY.iter().map(|(ms, k)| format!(r#"<option value="{ms}" {}>{}</option>"#, if *ms == 7.0 * DAY { "selected" } else { "" }, esc(&t(k)))).collect::<String>(),
            esc(&t("servers.maxUses")),
            MAX_USES
                .iter()
                .map(|n| format!(r#"<option value="{n}">{}</option>"#, esc(&if *n > 0 { tv("servers.usesN", &[("n", n)]) } else { t("servers.usesUnlimited") })))
                .collect::<String>(),
            esc(&t("servers.generateLink"))
        ),
        "srv-invite-modal",
        None,
    );
    let sid = sid.to_string();
    let (Some(link_input), Some(copy_btn)) = (m.input(".srv-invite-link input"), m.q("[data-copy]")) else { return };
    let invite: Rc<RefCell<Option<Invite>>> = Rc::new(RefCell::new(X::with_state(&sid, reusable_invite).flatten()));
    let invited: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
    let render_friends: Rc<dyn Fn()> = {
        let (m, sid, invite, invited) = (m.clone(), sid.clone(), invite.clone(), invited.clone());
        Rc::new(move || {
            let q = low(&m.input(".srv-invite-search").map(|i| i.value()).unwrap_or_default());
            let members: HashSet<String> = X::with_state(&sid, |st| st.members.keys().cloned().collect()).unwrap_or_default();
            let mut friends: Vec<(String, state::Friend)> = state::with(|s| {
                s.friends
                    .iter()
                    .filter(|(fid, f)| !f.name.is_empty() && !f.temporary && !members.contains(*fid))
                    .filter(|(fid, f)| q.is_empty() || low(&f.name).contains(&q) || fid.to_lowercase().contains(&q))
                    .map(|(fid, f)| (fid.clone(), f.clone()))
                    .collect()
            });
            friends.sort_by(|a, b| b.1.online.cmp(&a.1.online).then_with(|| low(&a.1.name).cmp(&low(&b.1.name))));
            let has_invite = invite.borrow().is_some();
            let inv = invited.borrow();
            let html = if friends.is_empty() {
                format!(r#"<li class="srv-invite-empty">{}</li>"#, esc(&t("servers.noFriendsToInvite")))
            } else {
                friends
                    .iter()
                    .map(|(fid, f)| {
                        let done = inv.contains(fid);
                        let status = crate::shell::status::status_of(fid);
                        format!(
                            r#"
        <li class="srv-invite-row">
          {}
          <span class="srv-invite-name">{}</span>
          <button type="button" class="btn-sec btn-sm {}" data-invite-fid="{}" {}>{}</button>
        </li>"#,
                            ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&status), ..Default::default() }),
                            esc(&f.name),
                            if done { "is-done" } else { "" },
                            esc(fid),
                            if !has_invite || done { "disabled" } else { "" },
                            esc(&t(if done { "servers.invited" } else { "servers.inviteBtn" }))
                        )
                    })
                    .collect()
            };
            if let Some(ul) = m.q(".srv-invite-friends") {
                ul.set_inner_html(&html);
            }
        })
    };
    let set_invite: Rc<dyn Fn(Option<Invite>)> = {
        let (m, invite, link_input, copy_btn, render_friends) = (m.clone(), invite.clone(), link_input.clone(), copy_btn.clone(), render_friends.clone());
        Rc::new(move |inv: Option<Invite>| {
            link_input.set_value(&inv.as_ref().map(|i| X::invite_link(&i.code)).unwrap_or_default());
            set_disabled(&copy_btn, inv.is_none());
            if let Some(exp) = m.q(".srv-invite-exp") {
                let txt = inv
                    .as_ref()
                    .map(|i| format!("{}{}", expiry_text(i), if i.max > 0 { format!(" · {}", tv("servers.usesLeft", &[("n", &(i.max.saturating_sub(i.uses)))])) } else { String::new() }))
                    .unwrap_or_default();
                dom::set_text(&exp, &txt);
            }
            *invite.borrow_mut() = inv;
            render_friends();
        })
    };
    let make: Rc<dyn Fn(f64, u32)> = {
        let (sid, link_input, copy_btn, set_invite) = (sid.clone(), link_input.clone(), copy_btn.clone(), set_invite.clone());
        Rc::new(move |exp_ms: f64, max: u32| {
            link_input.set_value(&t("servers.creatingInvite"));
            set_disabled(&copy_btn, true);
            let (sid, link_input, set_invite) = (sid.clone(), link_input.clone(), set_invite.clone());
            dom::spawn(async move {
                let res = X::create_invite(&sid, exp_ms, max, false).await;
                if let Err(e) = &res {
                    show_error(e);
                }
                let fresh = res.ok().and_then(|code| X::with_state(&sid, |st| st.invites.get(&code).cloned()).flatten());
                match fresh {
                    Some(inv) => set_invite(Some(inv)),
                    None => link_input.set_value(&t(if X::is_online(&sid) { "servers.errGeneric" } else { "servers.errOffline" })),
                }
            });
        })
    };
    if let Some(search) = m.q(".srv-invite-search") {
        let rf = render_friends.clone();
        dom::on_el(&search, "input", move |_| rf());
    }
    {
        let (m2, invite, invited, render_friends, copy_btn, make) = (m.clone(), invite.clone(), invited.clone(), render_friends.clone(), copy_btn.clone(), make.clone());
        dom::on_el(&m.el, "click", move |e| {
            let code = invite.borrow().as_ref().map(|i| i.code.clone());
            if let (Some(b), Some(code)) = (dom::closest(&e, "[data-invite-fid]"), code.clone()) {
                let fid = dom::data(&b, "inviteFid").unwrap_or_default();
                invited.borrow_mut().insert(fid.clone());
                render_friends();
                let (invited, render_friends) = (invited.clone(), render_friends.clone());
                dom::spawn(async move {
                    if !crate::dm::send_dm_text_to(&fid, &X::invite_link(&code)).await {
                        invited.borrow_mut().remove(&fid);
                        render_friends();
                        toast::danger(&t("servers.errNetwork"));
                    }
                });
                return;
            }
            if dom::closest(&e, "[data-copy]").is_some() {
                if let Some(code) = code {
                    ui::copy_text(&X::invite_link(&code));
                    dom::set_text(&copy_btn, &t("servers.copied"));
                    let cb = copy_btn.clone();
                    dom::set_timeout(1500, move || dom::set_text(&cb, &t("servers.copy")));
                }
                return;
            }
            if dom::closest(&e, "[data-edit-inv]").is_some() {
                if let Some(ed) = m2.q(".srv-invite-edit") {
                    let hidden = dom::has_class(&ed, "hidden");
                    dom::toggle_class(&ed, "hidden", !hidden);
                }
                return;
            }
            if dom::closest(&e, "[data-new-inv]").is_some() {
                if let Some(ed) = m2.q(".srv-invite-edit") {
                    dom::add_class(&ed, "hidden");
                }
                let exp = m2.q(".srv-inv-exp").map(|s| dom::el_value(&s)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(7.0 * DAY);
                let max = m2.q(".srv-inv-max").map(|s| dom::el_value(&s)).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
                make(exp, max);
            }
        });
    }
    let current = invite.borrow().clone();
    if !can(&sid, P::CREATE_INVITE, None) {
        link_input.set_value(&t("servers.errPerm"));
        render_friends();
    } else if current.is_some() {
        set_invite(current);
    } else {
        render_friends();
        make(7.0 * DAY, 0);
    }
}

// ---------- create channel ----------

pub fn open_create_channel(sid: &str, kind: &str) {
    let Some(roles) = X::with_state(sid, |st| ss::sorted_roles(st).into_iter().filter(|r| r.id != ss::EVERYONE).map(|r| (r.id.clone(), r.name.clone(), r.color.clone())).collect::<Vec<_>>()) else { return };
    let can_private = can(sid, P::MANAGE_ROLES, None);
    let voice = kind == "voice";
    let private_html = if can_private {
        format!(
            r#"
          <label class="srv-switch-row"><span><strong class="srv-inline-ico">{}<span>{}</span></strong><small>{}</small></span><input type="checkbox" class="srv-ch-private" /></label>
          <div class="srv-private-roles hidden">{}</div>"#,
            ui::icon("lock", 14),
            esc(&t("servers.privateChannel")),
            esc(&t("servers.privateChannelDesc")),
            if roles.is_empty() {
                format!(r#"<small class="srv-note">{}</small>"#, esc(&t("servers.privateNoRoles")))
            } else {
                roles.iter().map(|(id, name, color)| format!(r#"<label class="srv-check"><input type="checkbox" value="{}" /><i style="background:{}"></i>{}</label>"#, esc(id), esc(if color.is_empty() { "#99aab5" } else { color }), esc(name))).collect()
            }
        )
    } else {
        String::new()
    };
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-modal-head srv-modal-head-left"><h2>{}</h2></div>
      <div class="srv-modal-body">
        <div class="srv-field-label">{}</div>
        <label class="srv-kind"><input type="radio" name="srv-kind" value="text" {} /><span class="srv-kind-icon">#</span><span><strong>{}</strong><small>{}</small></span></label>
        <label class="srv-kind"><input type="radio" name="srv-kind" value="voice" {} /><span class="srv-kind-icon">{}</span><span><strong>{}</strong><small>{}</small></span></label>
        <label class="srv-field"><span>{}</span><input type="text" class="srv-ch-name" maxlength="40" placeholder="{}" /></label>
        {private_html}
      </div>
      <div class="srv-modal-foot">
        <button type="button" class="btn-sec" data-close>{}</button>
        <button type="button" class="btn-pri srv-ch-go">{}</button>
      </div>"#,
            close_btn(),
            esc(&t("servers.createChannel")),
            esc(&t("servers.channelType")),
            if voice { "" } else { "checked" },
            esc(&t("servers.kindText")),
            esc(&t("servers.kindTextDesc")),
            if voice { "checked" } else { "" },
            ui::icon("volume", 18),
            esc(&t("servers.kindVoice")),
            esc(&t("servers.kindVoiceDesc")),
            esc(&t("servers.channelName")),
            esc(&t("servers.newChannelPh")),
            esc(&t("common.cancel")),
            esc(&t("servers.createChannelBtn"))
        ),
        "",
        None,
    );
    let (Some(name), Some(go)) = (m.input(".srv-ch-name"), m.q(".srv-ch-go")) else { return };
    if let Some(cb) = m.input(".srv-ch-private") {
        let m2 = m.clone();
        let cb2 = cb.clone();
        dom::on_el(&cb, "change", move |_| {
            if let Some(r) = m2.q(".srv-private-roles") {
                dom::toggle_class(&r, "hidden", !cb2.checked());
            }
        });
    }
    let sid = sid.to_string();
    let submit: Rc<dyn Fn()> = {
        let (m, name, go) = (m.clone(), name.clone(), go.clone());
        Rc::new(move || {
            let k = m.q("input[name=srv-kind]:checked").map(|i| dom::el_value(&i)).unwrap_or_else(|| "text".into());
            let raw = if name.value().is_empty() { t(if k == "voice" { "servers.defaultVoice" } else { "servers.newChannelPh" }) } else { name.value() };
            let n = ss::channel_name(&Value::String(raw), &k);
            if n.is_empty() {
                let _ = name.focus();
                return;
            }
            let overrides = m.input(".srv-ch-private").filter(|c| c.checked()).map(|_| {
                let mut o = Map::new();
                o.insert(ss::EVERYONE.into(), json!({ "a": 0, "d": P::VIEW_CHANNEL }));
                o.insert(format!("u:{}", me()), json!({ "a": P::VIEW_CHANNEL, "d": 0 }));
                for cb in dom::qsa_in(&m.el, ".srv-private-roles input:checked") {
                    o.insert(dom::el_value(&cb), json!({ "a": P::VIEW_CHANNEL, "d": 0 }));
                }
                Value::Object(o)
            });
            set_disabled(&go, true);
            let (sid, m, go) = (sid.clone(), m.clone(), go.clone());
            dom::spawn(async move {
                if run(X::create_channel(&sid, &n, &k, "", overrides)).await {
                    m.close();
                } else {
                    set_disabled(&go, false);
                }
            });
        })
    };
    let s1 = submit.clone();
    dom::on_el(&go, "click", move |_| s1());
    dom::on_el(&name, "keydown", move |e| {
        if dom::key_of(&e) == "Enter" {
            submit();
        }
    });
    dom::set_timeout(30, move || {
        let _ = name.focus();
    });
}

// ---------- channel settings ----------

fn slow_label(s: u32) -> String {
    if s == 0 {
        t("servers.slowOff")
    } else if s < 60 {
        tv("servers.seconds", &[("n", &s)])
    } else if s < 3600 {
        tv("servers.minutes", &[("n", &(s / 60))])
    } else {
        tv("servers.hours", &[("n", &(s / 3600))])
    }
}

fn perm_bit(name: &str) -> u32 {
    PERM_ORDER.iter().find(|(n, _)| *n == name).map(|(_, b)| *b).unwrap_or(0)
}

pub fn open_channel_settings(sid: &str, ch_id: &str) {
    let Some(ch0) = X::with_state(sid, |st| st.channels.get(ch_id).cloned()).flatten() else { return };
    let can_perms = can(sid, P::MANAGE_ROLES, None);
    let draft: Rc<RefCell<IndexMap<String, Override>>> = Rc::new(RefCell::new(ch0.overrides.clone()));
    let cols: &'static [&'static str] = if ch0.kind == "voice" { &["VIEW_CHANNEL", "CONNECT"] } else { &["VIEW_CHANNEL", "SEND_MESSAGES", "ADD_REACTIONS", "MANAGE_MESSAGES"] };
    let text_fields = if ch0.kind == "text" {
        format!(
            r#"
          <label class="srv-field"><span>{}</span><textarea class="srv-cs-topic" maxlength="300" rows="2">{}</textarea></label>
          <label class="srv-field"><span>{}</span><select class="srv-cs-slow">{}</select><small>{}</small></label>"#,
            esc(&t("servers.channelTopic")),
            esc(&ch0.topic),
            esc(&t("servers.slowMode")),
            ss::SLOW_STEPS.iter().map(|s| format!(r#"<option value="{s}" {}>{}</option>"#, if *s == ch0.slow { "selected" } else { "" }, esc(&slow_label(*s)))).collect::<String>(),
            esc(&t("servers.slowModeDesc"))
        )
    } else {
        String::new()
    };
    let perms_html = if can_perms {
        format!(
            r#"<div class="srv-field-label">{}</div><p class="srv-note">{}</p><div class="srv-perm-grid"></div>
          <div class="srv-perm-add"><select class="srv-perm-add-sel"></select></div>"#,
            esc(&t("servers.channelPerms")),
            esc(&t("servers.channelPermsDesc"))
        )
    } else {
        String::new()
    };
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-modal-head srv-modal-head-left"><h2 class="srv-inline-ico">{}<span>{}</span></h2><p>{}</p></div>
      <div class="srv-modal-body">
        <label class="srv-field"><span>{}</span><input type="text" class="srv-cs-name" maxlength="40" value="{}" /></label>
        {text_fields}
        {perms_html}
        <div class="srv-cs-move">
          <button type="button" class="btn-sec btn-sm" data-move="up">{} {}</button>
          <button type="button" class="btn-sec btn-sm" data-move="down">{} {}</button>
          <button type="button" class="btn-sec btn-sm is-danger" data-delete-ch>{}</button>
        </div>
      </div>
      <div class="srv-modal-foot">
        <button type="button" class="btn-sec" data-close>{}</button>
        <button type="button" class="btn-pri srv-cs-save">{}</button>
      </div>"#,
            close_btn(),
            ui::icon(if ch0.kind == "voice" { "volume" } else { "hash" }, 20),
            esc(&ch0.name),
            esc(&t("servers.channelSettings")),
            esc(&t("servers.channelName")),
            esc(&ch0.name),
            ui::icon("arrowUp", 14),
            esc(&t("servers.moveUp")),
            ui::icon("arrowDown", 14),
            esc(&t("servers.moveDown")),
            esc(&t("servers.deleteChannel")),
            esc(&t("common.cancel")),
            esc(&t("servers.save"))
        ),
        "srv-chset-modal",
        None,
    );
    let sid = sid.to_string();
    let ch_id = ch_id.to_string();
    let render_grid: Rc<dyn Fn()> = {
        let (m, sid, draft) = (m.clone(), sid.clone(), draft.clone());
        Rc::new(move || {
            let Some(grid) = m.q(".srv-perm-grid") else { return };
            dom::set_style(&grid, "--cols", &cols.len().to_string());
            let d = draft.borrow();
            let Some((rows, options)) = X::with_state(&sid, |st| {
                let mut keys: Vec<String> = vec![ss::EVERYONE.to_string()];
                keys.extend(ss::sorted_roles(st).into_iter().filter(|r| r.id != ss::EVERYONE && d.contains_key(&r.id)).map(|r| r.id.clone()));
                keys.extend(d.keys().filter(|k| k.starts_with("u:")).cloned());
                let label_of = |key: &str| -> (String, String) {
                    if key == ss::EVERYONE {
                        return ("@everyone".into(), String::new());
                    }
                    if let Some(f) = key.strip_prefix("u:") {
                        return (X::member_name(&sid, f), String::new());
                    }
                    st.roles.get(key).map(|r| (r.name.clone(), r.color.clone())).unwrap_or_else(|| (key.to_string(), String::new()))
                };
                let head = format!(
                    r#"<div class="srv-perm-row srv-perm-headrow"><span></span>{}<span></span></div>"#,
                    cols.iter().map(|c| format!(r#"<span class="srv-perm-colhead">{}</span>"#, esc(&t(&format!("servers.permShort.{c}"))))).collect::<String>()
                );
                let rows: String = keys
                    .iter()
                    .map(|k| {
                        let (name, color) = label_of(k);
                        let o = d.get(k).copied().unwrap_or_default();
                        let cells: String = cols
                            .iter()
                            .map(|c| {
                                let bit = perm_bit(c);
                                let v = if o.a & bit != 0 { 1 } else if o.d & bit != 0 { -1 } else { 0 };
                                format!(
                                    r#"<button type="button" class="srv-tri {}" data-perm="{c}" title="{}">{}</button>"#,
                                    match v {
                                        1 => "is-allow",
                                        -1 => "is-deny",
                                        _ => "",
                                    },
                                    esc(&t(match v {
                                        1 => "servers.allow",
                                        -1 => "servers.deny",
                                        _ => "servers.inherit",
                                    })),
                                    match v {
                                        1 => ui::icon_stroke("check", 14, 2.5),
                                        -1 => ui::icon_stroke("x", 14, 2.5),
                                        _ => "/".into(),
                                    }
                                )
                            })
                            .collect();
                        format!(
                            r#"<div class="srv-perm-row" data-key="{}">
            <span class="srv-perm-who"{}>{}</span>
            {cells}
            {}
          </div>"#,
                            esc(k),
                            if color.is_empty() { String::new() } else { format!(r#" style="color:{}""#, esc(&color)) },
                            esc(&name),
                            if k != ss::EVERYONE { format!(r#"<button type="button" class="srv-perm-rm" data-rm-key title="{}">×</button>"#, esc(&t("servers.remove"))) } else { "<span></span>".into() }
                        )
                    })
                    .collect();
                let addable: String = ss::sorted_roles(st).into_iter().filter(|r| r.id != ss::EVERYONE && !d.contains_key(&r.id)).map(|r| format!(r#"<option value="{}">{}</option>"#, esc(&r.id), esc(&r.name))).collect();
                let people: String = st
                    .members
                    .values()
                    .filter(|mm| !d.contains_key(&format!("u:{}", mm.fid)))
                    .take(100)
                    .map(|p| format!(r#"<option value="u:{}">{}</option>"#, esc(&p.fid), esc(&X::member_name(&sid, &p.fid))))
                    .collect();
                (format!("{head}{rows}"), format!(r#"<option value="">{}</option>{addable}{people}"#, esc(&t("servers.addRoleOrMember"))))
            }) else {
                return;
            };
            grid.set_inner_html(&rows);
            if let Some(sel) = m.q(".srv-perm-add-sel") {
                sel.set_inner_html(&options);
            }
        })
    };
    {
        let (m2, sid, ch_id, draft, render_grid, ch_name) = (m.clone(), sid.clone(), ch_id.clone(), draft.clone(), render_grid.clone(), ch0.name.clone());
        dom::on_el(&m.el, "click", move |e| {
            if let Some(tri) = dom::closest(&e, ".srv-tri") {
                let key = dom::closest_el(&tri, "[data-key]").and_then(|r| dom::data(&r, "key")).unwrap_or_default();
                let bit = perm_bit(&dom::data(&tri, "perm").unwrap_or_default());
                {
                    let mut d = draft.borrow_mut();
                    let o = d.entry(key).or_default();
                    let cur = if o.a & bit != 0 { 1 } else if o.d & bit != 0 { -1 } else { 0 };
                    o.a &= !bit;
                    o.d &= !bit;
                    match cur {
                        0 => o.a |= bit,
                        1 => o.d |= bit,
                        _ => {}
                    }
                }
                render_grid();
                return;
            }
            if let Some(rm) = dom::closest(&e, "[data-rm-key]") {
                if let Some(k) = dom::closest_el(&rm, "[data-key]").and_then(|r| dom::data(&r, "key")) {
                    draft.borrow_mut().shift_remove(&k);
                }
                render_grid();
                return;
            }
            if let Some(mv) = dom::closest(&e, "[data-move]") {
                let (sid, id, dir) = (sid.clone(), ch_id.clone(), dom::data(&mv, "move").unwrap_or_default());
                dom::spawn(async move {
                    run(X::act(&sid, "ch.move", json!({ "id": id, "dir": dir }))).await;
                });
                return;
            }
            if dom::closest(&e, "[data-delete-ch]").is_some() {
                let (sid, id, m3, name) = (sid.clone(), ch_id.clone(), m2.clone(), ch_name.clone());
                dom::spawn(async move {
                    if crate::modals::confirm(&t("servers.deleteChannel"), &tv("servers.deleteChannelConfirm", &[("name", &name)])).await && run(X::act(&sid, "ch.delete", json!({ "id": id }))).await {
                        m3.close();
                    }
                });
            }
        });
    }
    if let Some(sel) = m.q(".srv-perm-add-sel") {
        let (draft, render_grid, s2) = (draft.clone(), render_grid.clone(), sel.clone());
        dom::on_el(&sel, "change", move |_| {
            let v = dom::el_value(&s2);
            if !v.is_empty() {
                draft.borrow_mut().insert(v, Override::default());
                render_grid();
            }
        });
    }
    if let Some(save) = m.q(".srv-cs-save") {
        let (m2, sid, ch_id, draft) = (m.clone(), sid.clone(), ch_id.clone(), draft.clone());
        dom::on_el(&save, "click", move |_| {
            let Some(ch) = X::with_state(&sid, |st| st.channels.get(&ch_id).cloned()).flatten() else {
                m2.close();
                return;
            };
            let mut patch = Map::new();
            let n = ss::channel_name(&Value::String(m2.input(".srv-cs-name").map(|i| i.value()).unwrap_or_default()), &ch.kind);
            if !n.is_empty() && n != ch.name {
                patch.insert("name".into(), n.into());
            }
            if let Some(topic) = m2.q(".srv-cs-topic") {
                let v = dom::el_value(&topic).trim().to_string();
                if v != ch.topic {
                    patch.insert("topic".into(), v.into());
                }
            }
            if let Some(slow) = m2.q(".srv-cs-slow").and_then(|s| dom::el_value(&s).parse::<u32>().ok()) {
                if slow != ch.slow {
                    patch.insert("slow".into(), slow.into());
                }
            }
            if can_perms {
                let clean: IndexMap<String, Override> = draft.borrow().iter().filter(|(_, o)| o.a != 0 || o.d != 0).map(|(k, o)| (k.clone(), *o)).collect();
                if clean != ch.overrides {
                    patch.insert("overrides".into(), serde_json::to_value(&clean).unwrap_or_default());
                }
            }
            if patch.is_empty() {
                m2.close();
                return;
            }
            patch.insert("id".into(), ch_id.clone().into());
            let (sid, m3) = (sid.clone(), m2.clone());
            dom::spawn(async move {
                if run(X::act(&sid, "ch.update", Value::Object(patch))).await {
                    m3.close();
                    toast::ok(&t("servers.saved"));
                }
            });
        });
    }
    render_grid();
}

// ---------- server settings ----------

#[derive(Clone)]
struct OvDraft {
    name: String,
    desc: String,
    icon: String,
    public: bool,
    dirty: bool,
}

#[derive(Clone)]
struct RoleDraft {
    id: String,
    name: String,
    color: String,
    hoist: bool,
    perms: u32,
    dirty: bool,
}

struct Settings {
    sid: String,
    overlay: HtmlElement,
    current: Option<String>,
    role_sel: Option<String>,
    role_draft: Option<RoleDraft>,
    ov_draft: Option<OvDraft>,
    member_query: String,
    listeners: Vec<dom::Listener>,
}

type SRef = Rc<RefCell<Settings>>;

fn settings_tabs(sid: &str) -> Vec<(&'static str, String, &'static str)> {
    let mut list = Vec::new();
    let c = |b| can(sid, b, None);
    if c(P::MANAGE_SERVER) {
        list.push(("overview", t("servers.tabOverview"), ""));
    }
    if c(P::MANAGE_ROLES) {
        list.push(("roles", t("servers.tabRoles"), ""));
    }
    if c(P::KICK_MEMBERS) || c(P::BAN_MEMBERS) || c(P::MANAGE_ROLES) {
        list.push(("members", t("servers.tabMembers"), ""));
    }
    if c(P::CREATE_INVITE) || c(P::MANAGE_SERVER) {
        list.push(("invites", t("servers.tabInvites"), ""));
    }
    if c(P::BAN_MEMBERS) {
        list.push(("bans", t("servers.tabBans"), ""));
    }
    list.push(("hosting", t("servers.tabHosting"), ""));
    if X::with_state(sid, |st| st.owner == me()).unwrap_or(false) {
        list.push(("delete", t("servers.deleteServer"), "is-danger"));
    }
    list
}

fn settings_close(s: &SRef) {
    let (overlay, listeners) = {
        let mut b = s.borrow_mut();
        (b.overlay.clone(), std::mem::take(&mut b.listeners))
    };
    overlay.remove();
    dom::set_timeout(0, move || {
        for l in listeners {
            l.remove();
        }
    });
}

fn overview_html(s: &mut Settings, st: &ServerState) -> String {
    let d = s
        .ov_draft
        .get_or_insert_with(|| OvDraft { name: st.name.clone(), desc: st.desc.clone(), icon: st.icon.clone(), public: st.public, dirty: false })
        .clone();
    format!(
        r#"
        <h2>{}</h2>
        <div class="srv-ov">
          <div class="srv-ov-icon"></div>
          <div class="srv-ov-fields">
            <label class="srv-field"><span>{}</span><input type="text" class="srv-ov-name" maxlength="60" value="{}" /></label>
            <label class="srv-field"><span>{}</span><textarea class="srv-ov-desc" maxlength="300" rows="3" placeholder="{}">{}</textarea></label>
          </div>
        </div>
        <label class="srv-switch-row"><span><strong>{}</strong><small>{}</small></span><input type="checkbox" class="srv-ov-public" {} /></label>
        <div class="srv-save-bar {}"><span>{}</span><button type="button" class="srv-link-btn" data-ov-reset>{}</button><button type="button" class="btn-pri btn-sm" data-ov-save>{}</button></div>"#,
        esc(&t("servers.tabOverview")),
        esc(&t("servers.serverName")),
        esc(&d.name),
        esc(&t("servers.description")),
        esc(&t("servers.descriptionPh")),
        esc(&d.desc),
        esc(&t("servers.publicTitle")),
        esc(&t("servers.publicDesc")),
        if d.public { "checked" } else { "" },
        if d.dirty { "" } else { "hidden" },
        esc(&t("servers.unsaved")),
        esc(&t("servers.reset")),
        esc(&t("servers.save"))
    )
}

fn roles_html(s: &mut Settings, st: &ServerState) -> String {
    let me = me();
    let roles = ss::sorted_roles(st);
    if s.role_sel.as_ref().is_none_or(|r| !st.roles.contains_key(r)) {
        s.role_sel = roles.first().map(|r| r.id.clone());
    }
    let role = s.role_sel.as_ref().and_then(|r| st.roles.get(r));
    if let Some(role) = role {
        if s.role_draft.as_ref().is_none_or(|d| d.id != role.id) {
            s.role_draft = Some(RoleDraft { id: role.id.clone(), name: role.name.clone(), color: role.color.clone(), hoist: role.hoist, perms: role.perms, dirty: false });
        }
    }
    let editable = role.is_some_and(|r| ss::can_manage_role(st, &me, &r.id));
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for mm in st.members.values() {
        for r in &mm.roles {
            *counts.entry(r.as_str()).or_default() += 1;
        }
    }
    let draft = s.role_draft.clone();
    let perm_rows: String = PERM_ORDER
        .iter()
        .map(|(name, bit)| {
            let on = draft.as_ref().is_some_and(|d| d.perms & bit != 0);
            let grantable = ss::perms_grantable(st, &me, *bit);
            let locked = !editable || !grantable;
            format!(
                r#"<label class="srv-switch-row srv-perm-switch {}"><span><strong>{}</strong><small>{}</small></span><input type="checkbox" data-perm-bit="{bit}" {} {} /></label>"#,
                if locked { "is-locked" } else { "" },
                esc(&t(&format!("servers.perm.{name}"))),
                esc(&t(&format!("servers.permDesc.{name}"))),
                if on { "checked" } else { "" },
                if locked { "disabled" } else { "" }
            )
        })
        .collect();
    let list: String = roles
        .iter()
        .map(|r| {
            format!(
                r#"<button type="button" class="srv-role-item {}" data-role-sel="{}"><i style="background:{}"></i><span>{}</span><small>{}</small></button>"#,
                if Some(&r.id) == s.role_sel.as_ref() { "active" } else { "" },
                esc(&r.id),
                esc(if r.color.is_empty() { "#99aab5" } else { &r.color }),
                esc(&r.name),
                if r.id == ss::EVERYONE { String::new() } else { counts.get(r.id.as_str()).copied().unwrap_or(0).to_string() }
            )
        })
        .collect();
    let dis = if editable { "" } else { "disabled" };
    let edit = match (role, &draft) {
        (Some(role), Some(d)) => {
            let fields = if role.id != ss::EVERYONE {
                format!(
                    r#"
                <label class="srv-field"><span>{}</span><input type="text" class="srv-role-name" maxlength="32" value="{}" {dis} /></label>
                <div class="srv-field-label">{}</div>
                <div class="srv-colors">{}<input type="color" class="srv-color-custom" value="{}" {dis} /></div>
                <label class="srv-switch-row"><span><strong>{}</strong><small>{}</small></span><input type="checkbox" class="srv-role-hoist" {} {dis} /></label>"#,
                    esc(&t("servers.roleName")),
                    esc(&d.name),
                    esc(&t("servers.roleColor")),
                    std::iter::once("")
                        .chain(ROLE_COLORS)
                        .map(|c| format!(
                            r#"<button type="button" class="srv-color {}" data-color="{c}" style="background:{}" {dis} title="{}"></button>"#,
                            if d.color == c { "active" } else { "" },
                            if c.is_empty() { "#99aab5" } else { c },
                            if c.is_empty() { esc(&t("servers.defaultColor")) } else { c.to_string() }
                        ))
                        .collect::<String>(),
                    esc(if d.color.is_empty() { "#99aab5" } else { &d.color }),
                    esc(&t("servers.roleHoist")),
                    esc(&t("servers.roleHoistDesc")),
                    if d.hoist { "checked" } else { "" }
                )
            } else {
                format!(r#"<p class="srv-note">{}</p>"#, esc(&t("servers.everyoneDesc")))
            };
            let actions = if role.id != ss::EVERYONE && editable {
                format!(
                    r#"
                <div class="srv-role-actions">
                  <button type="button" class="btn-sec btn-sm" data-role-move="up">{} {}</button>
                  <button type="button" class="btn-sec btn-sm" data-role-move="down">{} {}</button>
                  <button type="button" class="btn-sec btn-sm is-danger" data-role-delete>{}</button>
                </div>"#,
                    ui::icon("arrowUp", 14),
                    esc(&t("servers.moveUp")),
                    ui::icon("arrowDown", 14),
                    esc(&t("servers.moveDown")),
                    esc(&t("servers.deleteRole"))
                )
            } else {
                String::new()
            };
            format!(
                r#"{}{fields}<div class="srv-field-label">{}</div>{perm_rows}{actions}"#,
                if editable { String::new() } else { format!(r#"<p class="srv-warn">{}</p>"#, esc(&t("servers.roleLocked"))) },
                esc(&t("servers.permissions"))
            )
        }
        _ => String::new(),
    };
    format!(
        r#"
        <h2>{}</h2>
        <p class="srv-note">{}</p>
        <div class="srv-roles">
          <div class="srv-roles-list">
            <button type="button" class="btn-pri btn-sm srv-role-new" data-role-new>{}</button>
            {list}
          </div>
          <div class="srv-role-edit">{edit}</div>
        </div>
        <div class="srv-save-bar {}"><span>{}</span><button type="button" class="srv-link-btn" data-role-reset>{}</button><button type="button" class="btn-pri btn-sm" data-role-save>{}</button></div>"#,
        esc(&t("servers.tabRoles")),
        esc(&t("servers.rolesLead")),
        esc(&t("servers.createRole")),
        if draft.as_ref().is_some_and(|d| d.dirty) { "" } else { "hidden" },
        esc(&t("servers.unsaved")),
        esc(&t("servers.reset")),
        esc(&t("servers.save"))
    )
}

fn members_html(s: &Settings, st: &ServerState) -> String {
    let sid = &s.sid;
    let me = me();
    let q = low(&s.member_query);
    let mut members: Vec<&ss::Member> = st.members.values().filter(|mm| q.is_empty() || low(&X::member_name(sid, &mm.fid)).contains(&q) || mm.fid.to_lowercase().contains(&q)).collect();
    members.sort_by(|a, b| a.joined_at.total_cmp(&b.joined_at));
    let (can_kick, can_ban) = (can(sid, P::KICK_MEMBERS, None), can(sid, P::BAN_MEMBERS, None));
    let rows: String = members
        .iter()
        .map(|mm| {
            let mut acts = String::new();
            if mm.fid != me && ss::outranks(st, &me, &mm.fid) {
                if can_kick {
                    acts.push_str(&format!(r#"<button type="button" class="btn-sec btn-sm is-danger" data-m-kick="{}">{}</button>"#, esc(&mm.fid), esc(&t("servers.kick"))));
                }
                if can_ban {
                    acts.push_str(&format!(r#"<button type="button" class="btn-sec btn-sm is-danger" data-m-ban="{}">{}</button>"#, esc(&mm.fid), esc(&t("servers.ban"))));
                }
            }
            let name = X::member_name(sid, &mm.fid);
            let av = X::member_presence(sid, &mm.fid).map(|p| p.av);
            let color = ss::member_color(st, &mm.fid);
            format!(
                r#"<li class="srv-set-member" data-fid="{}">
            {}
            <span class="srv-set-member-copy"><strong{}>{}{}</strong><small>{} · {}</small>
              <span class="srv-card-roles">{}</span></span>
            <span class="srv-set-member-acts"><button type="button" class="btn-sec btn-sm" data-m-card="{}">{}</button>{acts}</span>
          </li>"#,
                esc(&mm.fid),
                ui::avatar_html(&Avatar { src: av.as_deref().filter(|a| !a.is_empty()), name: &name, seed: Some(&mm.fid), size: 36, ..Default::default() }),
                if color.is_empty() { String::new() } else { format!(r#" style="color:{}""#, esc(&color)) },
                esc(&name),
                if mm.fid == st.owner { format!(r#" <span class="srv-owner-ico" title="{}">{}</span>"#, esc(&t("servers.owner")), ui::icon("crown", 13)) } else { String::new() },
                esc(&mm.fid),
                esc(&tv("servers.memberSince", &[("date", &date_str(mm.joined_at))])),
                ss::member_roles(st, &mm.fid)
                    .iter()
                    .map(|r| format!(r#"<span class="srv-role-chip"><i style="background:{}"></i>{}</span>"#, esc(if r.color.is_empty() { "#99aab5" } else { &r.color }), esc(&r.name)))
                    .collect::<String>(),
                esc(&mm.fid),
                esc(&t("servers.manage"))
            )
        })
        .collect();
    format!(
        r#"
        <h2>{} <small>{}</small></h2>
        <input type="text" class="srv-member-search" placeholder="{}" value="{}" />
        <ul class="srv-set-members">{rows}</ul>"#,
        esc(&t("servers.tabMembers")),
        st.members.len(),
        esc(&t("servers.searchMembers")),
        esc(&s.member_query)
    )
}

fn invites_html(sid: &str, st: &ServerState) -> String {
    let me = me();
    let manage = can(sid, P::MANAGE_SERVER, None);
    let mut live = ss::live_invites(st, dom::now());
    live.sort_by(|a, b| b.at.total_cmp(&a.at));
    let rows: String = if live.is_empty() {
        format!(r#"<tr><td colspan="5" class="srv-table-empty">{}</td></tr>"#, esc(&t("servers.noInvites")))
    } else {
        live.iter()
            .map(|inv| {
                let mine = inv.by == me;
                let visible = mine || manage;
                format!(
                    r#"<tr>
              <td>{}</td>
              <td><code>{}</code>{}</td>
              <td>{}{}</td>
              <td>{}</td>
              <td>{}{}</td>
            </tr>"#,
                    esc(&X::member_name(sid, &inv.by)),
                    if visible { esc(&inv.code) } else { "••••••••••".into() },
                    if inv.public { format!(r#" <span class="srv-pill">{}</span>"#, esc(&t("servers.publicPill"))) } else { String::new() },
                    inv.uses,
                    if inv.max > 0 { format!(" / {}", inv.max) } else { String::new() },
                    esc(&expiry_text(inv)),
                    if visible { format!(r#"<button type="button" class="srv-link-btn" data-inv-copy="{}">{}</button>"#, esc(&inv.code), esc(&t("servers.copy"))) } else { String::new() },
                    if mine || manage { format!(r#" <button type="button" class="srv-link-btn is-danger" data-inv-revoke="{}">{}</button>"#, esc(&inv.code), esc(&t("servers.revoke"))) } else { String::new() }
                )
            })
            .collect()
    };
    format!(
        r#"
        <h2>{}</h2>
        <p class="srv-note">{}</p>
        {}
        <table class="srv-table">
          <thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th></th></tr></thead>
          <tbody>{rows}</tbody>
        </table>"#,
        esc(&t("servers.tabInvites")),
        esc(&t("servers.invitesLead")),
        if can(sid, P::CREATE_INVITE, None) { format!(r#"<button type="button" class="btn-pri btn-sm" data-inv-new>{}</button>"#, esc(&t("servers.createInvite"))) } else { String::new() },
        esc(&t("servers.inviter")),
        esc(&t("servers.inviteCode")),
        esc(&t("servers.uses")),
        esc(&t("servers.expires"))
    )
}

fn bans_html(sid: &str, st: &ServerState) -> String {
    let mut bans: Vec<&ss::Ban> = st.bans.values().collect();
    bans.sort_by(|a, b| b.at.total_cmp(&a.at));
    let rows: String = if bans.is_empty() {
        format!(r#"<li class="srv-table-empty">{}</li>"#, esc(&t("servers.noBans")))
    } else {
        bans.iter()
            .map(|b| {
                let name = if b.name.is_empty() { &b.fid } else { &b.name };
                format!(
                    r#"
          <li class="srv-set-member">
            {}
            <span class="srv-set-member-copy"><strong>{}</strong><small>{} · {} · {}</small>{}</span>
            <span class="srv-set-member-acts"><button type="button" class="btn-sec btn-sm" data-unban="{}">{}</button></span>
          </li>"#,
                    ui::avatar_html(&Avatar { name, seed: Some(&b.fid), size: 36, ..Default::default() }),
                    esc(name),
                    esc(&b.fid),
                    esc(&date_str(b.at)),
                    esc(&tv("servers.bannedBy", &[("name", &X::member_name(sid, &b.by))])),
                    if b.reason.is_empty() { String::new() } else { format!("<em>{}</em>", esc(&b.reason)) },
                    esc(&b.fid),
                    esc(&t("servers.unban"))
                )
            })
            .collect()
    };
    format!(r#"<h2>{} <small>{}</small></h2><ul class="srv-set-members">{rows}</ul>"#, esc(&t("servers.tabBans")), bans.len())
}

fn hosting_html(sid: &str, st: &ServerState) -> String {
    let me = me();
    let online: HashSet<String> = X::online_hosts_of(sid).into_iter().collect();
    let is_owner = st.owner == me;
    let (count, ctl_len) = X::storage_stats(sid);
    let approx_mb = (count as f64 * 700.0 + ctl_len as f64 * 900.0) / 1_048_576.0;
    let hosts: String = st
        .hosts
        .iter()
        .map(|h| {
            let name = X::member_name(sid, h);
            let av = X::member_presence(sid, h).map(|p| p.av);
            let up = online.contains(h);
            format!(
                r#"
          <li class="srv-set-member">
            {}
            <span class="srv-set-member-copy"><strong>{}</strong><small>{} · {}</small></span>
            <span class="srv-set-member-acts">{}{}</span>
          </li>"#,
                ui::avatar_html(&Avatar { src: av.as_deref().filter(|a| !a.is_empty()), name: &name, seed: Some(h), size: 36, status: Some(if up { "online" } else { "offline" }), ..Default::default() }),
                esc(&name),
                esc(&t(if *h == st.owner { "servers.ownerHost" } else { "servers.coHost" })),
                esc(&t(if up { "servers.onlineNow" } else { "servers.offlineNow" })),
                if is_owner && *h != st.owner { format!(r#"<button type="button" class="btn-sec btn-sm is-danger" data-host-revoke="{}">{}</button>"#, esc(h), esc(&t("servers.removeHost"))) } else { String::new() },
                if *h == me && !is_owner { format!(r#"<button type="button" class="btn-sec btn-sm is-danger" data-host-resign>{}</button>"#, esc(&t("servers.resignHost"))) } else { String::new() }
            )
        })
        .collect();
    let offers: String = st
        .host_offers
        .iter()
        .map(|h| {
            let name = X::member_name(sid, h);
            format!(
                r#"
          <li class="srv-set-member is-pending">
            {}
            <span class="srv-set-member-copy"><strong>{}</strong><small>{}</small></span>
            <span class="srv-set-member-acts">{}{}</span>
          </li>"#,
                ui::avatar_html(&Avatar { name: &name, seed: Some(h), size: 36, ..Default::default() }),
                esc(&name),
                esc(&t("servers.offerPending")),
                if is_owner { format!(r#"<button type="button" class="btn-sec btn-sm" data-host-revoke="{}">{}</button>"#, esc(h), esc(&t("servers.cancelOffer"))) } else { String::new() },
                if *h == me { format!(r#"<button type="button" class="btn-pri btn-sm" data-host-accept>{}</button>"#, esc(&t("servers.accept"))) } else { String::new() }
            )
        })
        .collect();
    let offer_form = if is_owner && st.hosts.len() + st.host_offers.len() < ss::MAX_HOSTS {
        let cands: String = st
            .members
            .values()
            .filter(|mm| !st.hosts.contains(&mm.fid) && !st.host_offers.contains(&mm.fid))
            .map(|mm| format!(r#"<option value="{}">{}</option>"#, esc(&mm.fid), esc(&X::member_name(sid, &mm.fid))))
            .collect();
        format!(
            r#"
          <div class="srv-host-offer">
            <select class="srv-host-cand"><option value="">{}</option>{cands}</select>
            <button type="button" class="btn-pri btn-sm" data-host-offer-send>{}</button>
          </div>"#,
            esc(&t("servers.pickMember")),
            esc(&t("servers.offerHost"))
        )
    } else {
        String::new()
    };
    let storage = if X::is_host(sid) { tv("servers.storageHost", &[("n", &count), ("mb", &format!("{approx_mb:.1}"))]) } else { tv("servers.storageMember", &[("n", &count)]) };
    format!(
        r#"
        <h2>{}</h2>
        <p class="srv-note">{}</p>
        <div class="srv-host-status {}">
          <strong>{}</strong>
          <small>{}</small>
        </div>
        <div class="srv-field-label">{}</div>
        <ul class="srv-set-members">{hosts}{offers}</ul>
        {offer_form}
        <div class="srv-field-label">{}</div>
        <p class="srv-note">{}</p>"#,
        esc(&t("servers.tabHosting")),
        esc(&t("servers.hostingLead")),
        if online.is_empty() { "is-down" } else { "is-up" },
        esc(&if online.is_empty() { t("servers.hostingDown") } else { tv("servers.hostingUp", &[("n", &online.len())]) }),
        esc(&tv("servers.hostingMax", &[("n", &ss::MAX_HOSTS)])),
        esc(&t("servers.hosts")),
        esc(&t("servers.thisComputer")),
        esc(&storage)
    )
}

fn delete_html(st: &ServerState) -> String {
    format!(
        r#"
        <h2>{}</h2>
        <p class="srv-warn">{}</p>
        <label class="srv-field"><span>{}</span><input type="text" class="srv-del-confirm" placeholder="{}" /></label>
        <button type="button" class="btn-pri btn-danger" data-delete-go disabled>{}</button>"#,
        esc(&t("servers.deleteServer")),
        esc(&tv("servers.deleteLead", &[("name", &st.name)])),
        esc(&t("servers.typeName")),
        esc(&st.name),
        esc(&t("servers.deleteServer"))
    )
}

fn settings_render(s: &SRef, from_event: bool) {
    let sid = s.borrow().sid.clone();
    if !X::exists(&sid) || X::with_state(&sid, |_| ()).is_none() {
        settings_close(s);
        return;
    }
    let list = settings_tabs(&sid);
    let html = {
        let mut b = s.borrow_mut();
        if b.current.as_ref().is_none_or(|c| !list.iter().any(|(k, _, _)| k == c)) {
            b.current = list.first().map(|(k, _, _)| k.to_string());
        }
        let cur = b.current.clone().unwrap_or_default();
        if from_event && ((cur == "overview" && b.ov_draft.as_ref().is_some_and(|d| d.dirty)) || (cur == "roles" && b.role_draft.as_ref().is_some_and(|d| d.dirty))) {
            return;
        }
        let b = &mut *b;
        X::with_state(&sid, |st| {
            let content = match cur.as_str() {
                "overview" => overview_html(b, st),
                "roles" => roles_html(b, st),
                "members" => members_html(b, st),
                "invites" => invites_html(&sid, st),
                "bans" => bans_html(&sid, st),
                "hosting" => hosting_html(&sid, st),
                "delete" => delete_html(st),
                _ => String::new(),
            };
            format!(
                r#"
        <nav class="srv-set-nav">
          <div class="srv-set-nav-inner">
            <div class="srv-set-nav-title">{}</div>
            {}
          </div>
        </nav>
        <main class="srv-set-main"><div class="srv-set-content">{content}</div></main>
        <button type="button" class="srv-set-close" data-set-close><span>×</span><small>ESC</small></button>"#,
                esc(&st.name),
                list.iter().map(|(k, label, cls)| format!(r#"<button type="button" class="srv-set-tab {} {cls}" data-tab="{k}">{}</button>"#, if *k == cur { "active" } else { "" }, esc(label))).collect::<String>()
            )
        })
        .unwrap_or_default()
    };
    let (overlay, cur, icon) = {
        let b = s.borrow();
        (b.overlay.clone(), b.current.clone().unwrap_or_default(), b.ov_draft.as_ref().map(|d| d.icon.clone()).unwrap_or_default())
    };
    overlay.set_inner_html(&html);
    if cur == "overview" {
        if let Some(host) = dom::qs_in(&overlay, ".srv-ov-icon") {
            let s2 = s.clone();
            let _ = host.append_child(&icon_picker(
                &icon,
                Rc::new(move |v| {
                    if let Some(d) = s2.borrow_mut().ov_draft.as_mut() {
                        d.icon = v;
                    }
                    mark_dirty(&s2, true);
                }),
            ));
        }
    }
}

fn mark_dirty(s: &SRef, overview: bool) {
    let overlay = {
        let mut b = s.borrow_mut();
        if overview {
            if let Some(d) = b.ov_draft.as_mut() {
                d.dirty = true;
            }
        } else if let Some(d) = b.role_draft.as_mut() {
            d.dirty = true;
        }
        b.overlay.clone()
    };
    if let Some(bar) = dom::qs_in(&overlay, ".srv-save-bar") {
        dom::remove_class(&bar, "hidden");
    }
}

fn input_checked(el: &Element) -> bool {
    el.dyn_ref::<HtmlInputElement>().is_some_and(|i| i.checked())
}

pub fn open_settings(sid: &str, tab: Option<&str>) {
    if X::with_state(sid, |_| ()).is_none() {
        return;
    }
    let overlay = dom::create_with("div", "srv-settings", "");
    dom::set_attr(&overlay, "data-i18n-ignore", "");
    let _ = dom::body().append_child(&overlay);
    let s: SRef = Rc::new(RefCell::new(Settings {
        sid: sid.to_string(),
        overlay: overlay.clone(),
        current: tab.map(str::to_string),
        role_sel: None,
        role_draft: None,
        ov_draft: None,
        member_query: String::new(),
        listeners: Vec::new(),
    }));
    let doc = dom::document();
    let s_key = s.clone();
    let key_l = dom::Listener::new(doc.as_ref(), "keydown", true, move |e| {
        if dom::key_of(&e) != "Escape" || dom::qs(".ts-popover, .srv-modal-overlay").is_some() {
            return;
        }
        e.stop_propagation();
        settings_close(&s_key);
    });
    let s_srv = s.clone();
    let sid_srv = sid.to_string();
    let srv_l = dom::Listener::new(doc.as_ref(), "ts:server", false, move |e| {
        let d = e.dyn_ref::<web_sys::CustomEvent>().map(|c| c.detail()).unwrap_or(wasm_bindgen::JsValue::NULL);
        if crate::js::get_str(&d, "sid").as_deref() != Some(sid_srv.as_str()) {
            return;
        }
        let flag = |k: &str| crate::js::get_bool(&d, k).unwrap_or(false);
        if flag("removed") || X::with_state(&sid_srv, |_| ()).is_none() {
            settings_close(&s_srv);
            return;
        }
        if flag("ctl") || flag("online") {
            settings_render(&s_srv, true);
        }
    });
    s.borrow_mut().listeners = vec![key_l, srv_l];

    let s_in = s.clone();
    dom::on_el(&overlay, "input", move |e| {
        let Some(tg) = dom::event_target_el(&e) else { return };
        let val = dom::el_value(&tg);
        let is = |sel: &str| tg.matches(sel).unwrap_or(false);
        if is(".srv-ov-name") || is(".srv-ov-desc") {
            if let Some(d) = s_in.borrow_mut().ov_draft.as_mut() {
                if is(".srv-ov-name") {
                    d.name = val;
                } else {
                    d.desc = val;
                }
            }
            mark_dirty(&s_in, true);
        } else if is(".srv-role-name") {
            if let Some(d) = s_in.borrow_mut().role_draft.as_mut() {
                d.name = val;
            }
            mark_dirty(&s_in, false);
        } else if is(".srv-color-custom") {
            if let Some(d) = s_in.borrow_mut().role_draft.as_mut() {
                d.color = val;
            }
            mark_dirty(&s_in, false);
            for b in dom::qsa(".srv-settings .srv-color") {
                dom::remove_class(&b, "active");
            }
        } else if is(".srv-member-search") {
            let pos = tg.dyn_ref::<HtmlInputElement>().and_then(|i| i.selection_start().ok().flatten()).unwrap_or(0);
            s_in.borrow_mut().member_query = val;
            settings_render(&s_in, false);
            let ov = s_in.borrow().overlay.clone();
            if let Some(again) = dom::qs_in(&ov, ".srv-member-search").map(|i| i.unchecked_into::<HtmlInputElement>()) {
                let _ = again.focus();
                let _ = again.set_selection_range(pos, pos);
            }
        } else if is(".srv-del-confirm") {
            let name = X::with_state(&s_in.borrow().sid, |st| st.name.clone()).unwrap_or_default();
            if let Some(go) = dom::qs_in(&s_in.borrow().overlay, "[data-delete-go]") {
                set_disabled(&go, val.trim() != name);
            }
        }
    });

    let s_ch = s.clone();
    dom::on_el(&overlay, "change", move |e| {
        let Some(tg) = dom::event_target_el(&e) else { return };
        let is = |sel: &str| tg.matches(sel).unwrap_or(false);
        let checked = input_checked(&tg);
        if is(".srv-ov-public") {
            if let Some(d) = s_ch.borrow_mut().ov_draft.as_mut() {
                d.public = checked;
            }
            mark_dirty(&s_ch, true);
        } else if is(".srv-role-hoist") {
            if let Some(d) = s_ch.borrow_mut().role_draft.as_mut() {
                d.hoist = checked;
            }
            mark_dirty(&s_ch, false);
        } else if is("[data-perm-bit]") {
            let bit = dom::data(&tg, "permBit").and_then(|b| b.parse::<u32>().ok()).unwrap_or(0);
            if let Some(d) = s_ch.borrow_mut().role_draft.as_mut() {
                if checked {
                    d.perms |= bit;
                } else {
                    d.perms &= !bit;
                }
            }
            mark_dirty(&s_ch, false);
        }
    });

    let s_cl = s.clone();
    dom::on_el(&overlay, "click", move |e| {
        let s = s_cl.clone();
        let sid = s.borrow().sid.clone();
        if X::with_state(&sid, |_| ()).is_none() {
            return;
        }
        if dom::closest(&e, "[data-set-close]").is_some() {
            settings_close(&s);
            return;
        }
        let ov = s.borrow().overlay.clone();
        if let Some(tab) = dom::closest(&e, "[data-tab]") {
            let next = dom::data(&tab, "tab");
            dom::spawn(async move {
                let dirty = {
                    let b = s.borrow();
                    b.ov_draft.as_ref().is_some_and(|d| d.dirty) || b.role_draft.as_ref().is_some_and(|d| d.dirty)
                };
                if dirty && !crate::modals::confirm(&t("servers.unsavedTitle"), &t("servers.unsavedBody")).await {
                    return;
                }
                {
                    let mut b = s.borrow_mut();
                    b.current = next;
                    b.ov_draft = None;
                    b.role_draft = None;
                }
                settings_render(&s, false);
            });
            return;
        }
        // overview
        if dom::closest(&e, "[data-ov-reset]").is_some() {
            s.borrow_mut().ov_draft = None;
            settings_render(&s, false);
            return;
        }
        if dom::closest(&e, "[data-ov-save]").is_some() {
            let Some(d) = s.borrow().ov_draft.clone() else { return };
            let Some((name, desc, icon, public)) = X::with_state(&sid, |st| (st.name.clone(), st.desc.clone(), st.icon.clone(), st.public)) else { return };
            let mut patch = Map::new();
            let n = d.name.trim();
            if !n.is_empty() && n != name {
                patch.insert("name".into(), n.into());
            }
            if d.desc.trim() != desc {
                patch.insert("desc".into(), d.desc.trim().into());
            }
            if d.icon != icon {
                patch.insert("icon".into(), d.icon.clone().into());
            }
            dom::spawn(async move {
                let mut ok = true;
                if !patch.is_empty() {
                    ok = run(X::act(&sid, "srv.update", Value::Object(patch))).await;
                }
                if ok && d.public != public {
                    ok = run(X::set_public(&sid, d.public)).await;
                }
                if ok {
                    s.borrow_mut().ov_draft = None;
                    settings_render(&s, false);
                    toast::ok(&t("servers.saved"));
                }
            });
            return;
        }
        // roles
        if let Some(sel) = dom::closest(&e, "[data-role-sel]") {
            let rid = dom::data(&sel, "roleSel");
            dom::spawn(async move {
                let dirty = s.borrow().role_draft.as_ref().is_some_and(|d| d.dirty);
                if dirty && !crate::modals::confirm(&t("servers.unsavedTitle"), &t("servers.unsavedBody")).await {
                    return;
                }
                {
                    let mut b = s.borrow_mut();
                    b.role_sel = rid;
                    b.role_draft = None;
                }
                settings_render(&s, false);
            });
            return;
        }
        if dom::closest(&e, "[data-role-new]").is_some() {
            let perms = X::with_state(&sid, |st| ss::DEFAULT_EVERYONE & ss::base_perms(st, &me())).unwrap_or(0);
            dom::spawn(async move {
                if run(X::create_role(&sid, &t("servers.newRole"), "", perms, false)).await {
                    let fresh = X::with_state(&sid, |st| ss::sorted_roles(st).into_iter().find(|r| r.pos == 1).map(|r| r.id.clone())).flatten();
                    {
                        let mut b = s.borrow_mut();
                        if fresh.is_some() {
                            b.role_sel = fresh;
                        }
                        b.role_draft = None;
                    }
                    settings_render(&s, false);
                }
            });
            return;
        }
        if let Some(color) = dom::closest(&e, "[data-color]") {
            let has_draft = s.borrow().role_draft.is_some();
            if has_draft {
                if let Some(d) = s.borrow_mut().role_draft.as_mut() {
                    d.color = dom::data(&color, "color").unwrap_or_default();
                }
                for b in dom::qsa_in(&ov, ".srv-color") {
                    dom::toggle_class(&b, "active", b.is_same_node(Some(&color)));
                }
                mark_dirty(&s, false);
                return;
            }
        }
        if dom::closest(&e, "[data-role-reset]").is_some() {
            s.borrow_mut().role_draft = None;
            settings_render(&s, false);
            return;
        }
        if dom::closest(&e, "[data-role-save]").is_some() {
            let Some(d) = s.borrow().role_draft.clone() else { return };
            let Some(role) = X::with_state(&sid, |st| st.roles.get(&d.id).cloned()).flatten() else { return };
            let mut patch = Map::new();
            if role.id != ss::EVERYONE {
                let n = d.name.trim();
                if !n.is_empty() && n != role.name {
                    patch.insert("name".into(), n.into());
                }
                if d.color != role.color {
                    patch.insert("color".into(), d.color.clone().into());
                }
                if d.hoist != role.hoist {
                    patch.insert("hoist".into(), d.hoist.into());
                }
            }
            if d.perms != role.perms {
                patch.insert("perms".into(), d.perms.into());
            }
            dom::spawn(async move {
                if !patch.is_empty() {
                    patch.insert("id".into(), role.id.clone().into());
                    if !run(X::act(&sid, "role.update", Value::Object(patch))).await {
                        return;
                    }
                    toast::ok(&t("servers.saved"));
                }
                s.borrow_mut().role_draft = None;
                settings_render(&s, false);
            });
            return;
        }
        if let Some(mv) = dom::closest(&e, "[data-role-move]") {
            let (rid, dir) = (s.borrow().role_sel.clone().unwrap_or_default(), dom::data(&mv, "roleMove").unwrap_or_default());
            dom::spawn(async move {
                run(X::act(&sid, "role.move", json!({ "id": rid, "dir": dir }))).await;
            });
            return;
        }
        if dom::closest(&e, "[data-role-delete]").is_some() {
            let rid = s.borrow().role_sel.clone().unwrap_or_default();
            let Some(name) = X::with_state(&sid, |st| st.roles.get(&rid).map(|r| r.name.clone())).flatten() else { return };
            dom::spawn(async move {
                if crate::modals::confirm(&t("servers.deleteRole"), &tv("servers.deleteRoleConfirm", &[("name", &name)])).await && run(X::act(&sid, "role.delete", json!({ "id": rid }))).await {
                    {
                        let mut b = s.borrow_mut();
                        b.role_sel = None;
                        b.role_draft = None;
                    }
                    settings_render(&s, false);
                }
            });
            return;
        }
        // members
        if let Some(card) = dom::closest(&e, "[data-m-card]") {
            UI::open_member_card(&sid, &dom::data(&card, "mCard").unwrap_or_default(), card.into());
            return;
        }
        if let Some(k) = dom::closest(&e, "[data-m-kick]") {
            let fid = dom::data(&k, "mKick").unwrap_or_default();
            let name = X::member_name(&sid, &fid);
            dom::spawn(async move {
                if crate::modals::confirm(&t("servers.kick"), &tv("servers.kickConfirm", &[("name", &name)])).await {
                    run(X::act(&sid, "member.kick", json!({ "fid": fid }))).await;
                }
            });
            return;
        }
        if let Some(b) = dom::closest(&e, "[data-m-ban]") {
            let fid = dom::data(&b, "mBan").unwrap_or_default();
            let name = X::member_name(&sid, &fid);
            dom::spawn(async move {
                if let Some(reason) = crate::modals::prompt(&t("servers.ban"), &tv("servers.banConfirm", &[("name", &name)]), "", &t("servers.banReason"), 120).await {
                    run(X::act(&sid, "ban.add", json!({ "fid": fid, "reason": reason }))).await;
                }
            });
            return;
        }
        // invites
        if dom::closest(&e, "[data-inv-new]").is_some() {
            open_invite(&sid, None);
            return;
        }
        if let Some(c) = dom::closest(&e, "[data-inv-copy]") {
            ui::copy_text(&X::invite_link(&dom::data(&c, "invCopy").unwrap_or_default()));
            return;
        }
        if let Some(r) = dom::closest(&e, "[data-inv-revoke]") {
            let code = dom::data(&r, "invRevoke").unwrap_or_default();
            dom::spawn(async move {
                run(X::act(&sid, "invite.revoke", json!({ "code": code }))).await;
            });
            return;
        }
        // bans
        if let Some(u) = dom::closest(&e, "[data-unban]") {
            let fid = dom::data(&u, "unban").unwrap_or_default();
            dom::spawn(async move {
                run(X::act(&sid, "ban.remove", json!({ "fid": fid }))).await;
            });
            return;
        }
        // hosting
        if let Some(h) = dom::closest(&e, "[data-host-revoke]") {
            let fid = dom::data(&h, "hostRevoke").unwrap_or_default();
            dom::spawn(async move {
                run(X::act(&sid, "host.revoke", json!({ "fid": fid }))).await;
            });
            return;
        }
        if dom::closest(&e, "[data-host-resign]").is_some() {
            dom::spawn(async move {
                if crate::modals::confirm(&t("servers.resignHost"), &t("servers.resignConfirm")).await {
                    run(X::act(&sid, "host.resign", json!({}))).await;
                }
            });
            return;
        }
        if dom::closest(&e, "[data-host-accept]").is_some() {
            dom::spawn(async move {
                run(X::act(&sid, "host.accept", json!({}))).await;
            });
            return;
        }
        if dom::closest(&e, "[data-host-offer-send]").is_some() {
            let fid = dom::qs_in(&ov, ".srv-host-cand").map(|c| dom::el_value(&c)).unwrap_or_default();
            if !fid.is_empty() {
                dom::spawn(async move {
                    if run(X::act(&sid, "host.offer", json!({ "fid": fid }))).await {
                        toast::ok(&tv("servers.offerHostSent", &[("name", &X::member_name(&sid, &fid))]));
                    }
                });
            }
            return;
        }
        // delete
        if dom::closest(&e, "[data-delete-go]").is_some() {
            dom::spawn(async move {
                if run(X::act(&sid, "srv.delete", json!({}))).await {
                    settings_close(&s);
                }
            });
        }
    });
    settings_render(&s, false);
}

// ---------- Discover ----------

pub fn open_discover() {
    let m = modal(
        &format!(
            r#"{}
      <div class="srv-discover-hero">
        <h2>{}</h2>
        <p>{}</p>
        <input type="text" class="srv-discover-search" placeholder="{}" />
      </div>
      <div class="srv-discover-list"></div>
      <div class="srv-discover-foot"><button type="button" class="srv-link-btn" data-refresh>{}</button> · <button type="button" class="srv-link-btn" data-join-code>{}</button></div>"#,
            close_btn(),
            esc(&t("servers.discoverTitle")),
            esc(&t("servers.discoverLead")),
            esc(&t("servers.discoverSearch")),
            esc(&t("servers.refresh")),
            esc(&t("servers.haveInvite"))
        ),
        "srv-discover-modal",
        None,
    );
    let results: Rc<RefCell<Vec<Value>>> = Rc::new(RefCell::new(Vec::new()));
    let render: Rc<dyn Fn()> = {
        let (m, results) = (m.clone(), results.clone());
        Rc::new(move || {
            let q = low(&m.input(".srv-discover-search").map(|i| i.value()).unwrap_or_default());
            let all = results.borrow();
            let s = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_string();
            let list: Vec<&Value> = all.iter().filter(|r| q.is_empty() || low(&s(r, "name")).contains(&q) || low(&s(r, "desc")).contains(&q)).collect();
            let mine: HashSet<String> = X::list().into_iter().map(|e| e.name).collect();
            let html = if list.is_empty() {
                format!(r#"<div class="srv-discover-empty">{}</div>"#, esc(&t(if all.is_empty() { "servers.discoverEmpty" } else { "servers.discoverNoMatch" })))
            } else {
                list.iter()
                    .map(|r| {
                        let (name, desc) = (s(r, "name"), s(r, "desc"));
                        format!(
                            r#"
        <div class="srv-discover-card">
          <span class="srv-discover-icon">{}</span>
          <span class="srv-discover-copy"><strong>{}</strong>{}<small><i class="inv-dot is-online"></i>{} <i class="inv-dot"></i>{}</small></span>
          <button type="button" class="btn-pri btn-sm" data-dcode="{}">{}</button>
        </div>"#,
                            UI::server_icon_html(&name, &s(r, "icon"), 56, &s(r, "code")),
                            esc(&name),
                            if desc.is_empty() { String::new() } else { format!("<em>{}</em>", esc(&desc)) },
                            esc(&tv("servers.onlineCount", &[("n", &r["online"].as_u64().unwrap_or(0))])),
                            esc(&UI::member_count_text(r["members"].as_u64().unwrap_or(0) as usize)),
                            esc(&s(r, "code")),
                            esc(&t(if mine.contains(&name) { "servers.open" } else { "servers.joinShort" }))
                        )
                    })
                    .collect()
            };
            if let Some(l) = m.q(".srv-discover-list") {
                l.set_inner_html(&html);
            }
        })
    };
    let load: Rc<dyn Fn()> = {
        let (m, results, render) = (m.clone(), results.clone(), render.clone());
        Rc::new(move || {
            if let Some(l) = m.q(".srv-discover-list") {
                l.set_inner_html(&format!(r#"<div class="srv-discover-wait"><span class="srv-spinner"></span>{}</div>"#, esc(&t("servers.discoverLoading"))));
            }
            let (m, results, render) = (m.clone(), results.clone(), render.clone());
            dom::spawn(async move {
                *results.borrow_mut() = X::discover().await.unwrap_or_default();
                if m.is_open() {
                    render();
                }
            });
        })
    };
    if let Some(search) = m.q(".srv-discover-search") {
        let r = render.clone();
        dom::on_el(&search, "input", move |_| r());
    }
    {
        let (m2, load) = (m.clone(), load.clone());
        dom::on_el(&m.el, "click", move |e| {
            if dom::closest(&e, "[data-refresh]").is_some() {
                load();
                return;
            }
            if dom::closest(&e, "[data-join-code]").is_some() {
                m2.close();
                open_join(None);
                return;
            }
            let Some(b) = dom::closest(&e, "[data-dcode]") else { return };
            set_disabled(&b, true);
            dom::set_text(&b, &t("servers.joining"));
            let (code, m3) = (dom::data(&b, "dcode").unwrap_or_default(), m2.clone());
            dom::spawn(async move {
                match X::join_with_invite(&code).await {
                    Ok(sid) => {
                        m3.close();
                        crate::shell::core::set_view("server", Some(&sid));
                    }
                    Err(e) => {
                        show_error(&e);
                        set_disabled(&b, false);
                        dom::set_text(&b, &t("servers.joinShort"));
                    }
                }
            });
        });
    }
    load();
    dom::set_timeout(30, move || {
        if let Some(i) = m.input(".srv-discover-search") {
            let _ = i.focus();
        }
    });
}

// ---------- teamsync://invite/... links (app/src/deeplink.rs) ----------

thread_local! {
    static PENDING_LINK: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn handle_link(link: Option<String>) {
    let Some(link) = link.filter(|l| X::parse_invite(l).is_some()) else { return };
    if crate::shell::core::is_active() {
        open_join(Some(&link));
    } else {
        PENDING_LINK.with(|p| *p.borrow_mut() = Some(link));
    }
}

/// Opens a deep link that arrived before sign-in.
pub fn flush_pending_link() {
    if let Some(link) = PENDING_LINK.with(|p| p.borrow_mut().take()) {
        dom::set_timeout(600, move || open_join(Some(&link)));
    }
}

pub fn init() {
    crate::bridge::listen("deep-link", |v| handle_link(v.as_string()));
    dom::spawn(async {
        handle_link(crate::bridge::take_deep_link().await);
    });
}
