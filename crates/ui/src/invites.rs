//! Incoming room invites: a bottom-right card (one at a time, 15 s).

use crate::dom;
use crate::i18n::t;
use crate::state;
use crate::util::escape_html;
use std::cell::RefCell;

pub struct Invite {
    pub id: String,
    pub name: String,
    pub room_id: String,
    pub password: String,
}

thread_local! {
    static ACTIVE: RefCell<Option<(web_sys::HtmlElement, i32)>> = const { RefCell::new(None) };
}

fn dismiss(el: &web_sys::HtmlElement) {
    let mine = ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|(e, _)| e.is_same_node(Some(el))));
    if mine {
        if let Some((_, t)) = ACTIVE.with(|a| a.borrow_mut().take()) {
            dom::clear_timeout(t);
        }
    }
    dom::remove_class(el, "show");
    let el = el.clone();
    dom::set_timeout(300, move || el.remove());
}

pub fn show_server_invite_notification(inv: Invite) {
    let Some(container) = dom::by_id("toast-container") else { return };
    if let Some((el, t)) = ACTIVE.with(|a| a.borrow_mut().take()) {
        dom::clear_timeout(t);
        el.remove();
    }
    let toast = dom::create("div");
    toast.set_class_name("toast toast-info invite-toast");
    let name = if inv.name.is_empty() { t("invite.someone") } else { inv.name.clone() };
    toast.set_inner_html(&format!(
        r#"<div class="invite-toast-text">{}</div>
<div class="invite-toast-actions"><button class="btn-sec btn-sm invite-toast-deny">Reddet</button><button class="btn-pri btn-sm invite-toast-accept">{}</button></div>"#,
        escape_html(&t("invite.text")).replace("{name}", &format!("<b>{}</b>", escape_html(&name))),
        escape_html(&t("common.join"))
    ));
    let _ = container.append_child(&toast);
    let t2 = toast.clone();
    dom::set_timeout(10, move || dom::add_class(&t2, "show"));
    if let Some(acc) = dom::qs_in(&toast, ".invite-toast-accept") {
        let t3 = toast.clone();
        let (room, pw) = (inv.room_id.clone(), inv.password.clone());
        dom::on_el(&acc, "click", move |_| {
            dismiss(&t3);
            accept(&room, &pw);
        });
    }
    if let Some(deny) = dom::qs_in(&toast, ".invite-toast-deny") {
        let t3 = toast.clone();
        dom::on_el(&deny, "click", move |_| dismiss(&t3));
    }
    let t4 = toast.clone();
    let tid = dom::set_timeout(15000, move || dismiss(&t4));
    ACTIVE.with(|a| *a.borrow_mut() = Some((toast, tid)));
}

/// Accepting: leave the current room, fill the join form and join.
pub fn accept(room_id: &str, password: &str) {
    if state::with(|s| !s.room.is_empty()) {
        crate::room::disconnect_app();
    }
    dom::hide_id("step-action");
    if let Some(c) = dom::qs(".login-card") {
        dom::remove_class(&c, "expanded");
    }
    dom::set_value("join-id", room_id);
    dom::set_value("join-password", password);
    // Başka bir katılma hâlâ bekliyorsa düğme kilitlidir: tıklama boşa gider,
    // kabul edilen arama açılmazdı.
    if dom::by_id_as::<web_sys::HtmlButtonElement>("btn-join").is_some_and(|b| b.disabled()) {
        crate::room::cancel_pending_join();
    }
    dom::click_id("btn-join");
}
