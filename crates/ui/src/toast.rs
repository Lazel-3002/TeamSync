//! In-app toasts (`showToast`). A repeated identical toast stacks a counter
//! instead of opening another one.

use crate::dom;
use std::cell::RefCell;
use std::rc::Rc;
use web_sys::HtmlElement;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Info,
    Ok,
    Warn,
    Danger,
}

impl Kind {
    pub fn class(self) -> &'static str {
        match self {
            Kind::Info => "info",
            Kind::Ok => "ok",
            Kind::Warn => "warn",
            Kind::Danger => "danger",
        }
    }
    pub fn parse(s: &str) -> Kind {
        match s {
            "ok" | "success" => Kind::Ok,
            "warn" | "warning" => Kind::Warn,
            "danger" | "error" => Kind::Danger,
            _ => Kind::Info,
        }
    }
}

struct Entry {
    msg: String,
    kind: Kind,
    el: HtmlElement,
    count: u32,
    hide: dom::Timer,
    remove: dom::Timer,
}

thread_local! {
    static LAST: RefCell<Option<Rc<RefCell<Entry>>>> = const { RefCell::new(None) };
}

fn schedule_hide(entry: &Rc<RefCell<Entry>>) {
    let e2 = entry.clone();
    entry.borrow().hide.set(3000, move || {
        let el = e2.borrow().el.clone();
        dom::remove_class(&el, "show");
        let el2 = el.clone();
        e2.borrow().remove.set(300, move || el2.remove());
    });
}

pub fn show(msg: &str, kind: Kind) {
    let Some(container) = dom::by_id("toast-container") else { return };
    let body = dom::body();
    let repeat = LAST.with(|l| {
        l.borrow().as_ref().filter(|e| {
            let e = e.borrow();
            e.msg == msg && e.kind == kind && body.contains(Some(&e.el))
        }).cloned()
    });
    if let Some(entry) = repeat {
        {
            let mut e = entry.borrow_mut();
            e.count += 1;
            dom::set_text(&e.el, &format!("{msg} ({})", e.count));
            dom::remove_class(&e.el, "show");
            let _ = e.el.offset_width();
            dom::add_class(&e.el, "show");
            e.hide.clear();
            e.remove.clear();
        }
        schedule_hide(&entry);
        return;
    }
    let el = dom::create("div");
    el.set_class_name(&format!("toast toast-{}", kind.class()));
    dom::set_text(&el, msg);
    let _ = container.append_child(&el);
    let el2 = el.clone();
    dom::set_timeout(10, move || dom::add_class(&el2, "show"));
    let entry = Rc::new(RefCell::new(Entry { msg: msg.to_string(), kind, el, count: 1, hide: dom::Timer::new(), remove: dom::Timer::new() }));
    schedule_hide(&entry);
    LAST.with(|l| *l.borrow_mut() = Some(entry));
}

pub fn info(msg: &str) {
    show(msg, Kind::Info);
}
pub fn ok(msg: &str) {
    show(msg, Kind::Ok);
}
pub fn warn(msg: &str) {
    show(msg, Kind::Warn);
}
pub fn danger(msg: &str) {
    show(msg, Kind::Danger);
}

/// Desktop notification through the native window, unless "Do not disturb".
pub fn notify(title: &str, body: &str) {
    if crate::shell::status::is_dnd() {
        return;
    }
    crate::bridge::notify(title, body);
}
