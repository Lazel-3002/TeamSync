//! The three helper windows (tray menu, notification toast, remote-control
//! cursor overlay). Ported from the inline scripts of the old
//! electron/*.html pages.

use crate::bridge;
use crate::dom::{self, by_id, set_text};
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;

pub fn tray() {
    dom::on_click("btn-show", |_| bridge::send("tray_action_show", json!({})));
    dom::on_click("btn-quit", |_| bridge::send("tray_action_quit", json!({})));
    fn apply(v: &Value) {
        if let Some(s) = v["show"].as_str() {
            dom::set_text_id("tray-label-show", s);
        }
        if let Some(s) = v["quit"].as_str() {
            dom::set_text_id("tray-label-quit", s);
        }
    }
    dom::spawn(async {
        if let Ok(v) = bridge::invoke::<Value>("tray_get_strings", json!({})).await {
            apply(&v);
        }
    });
    bridge::listen("tray-set-strings", |p| {
        if let Some(v) = crate::js::from_js::<Value>(p) {
            apply(&v);
        }
    });
}

thread_local! {
    static LAST_NOTIF: RefCell<Option<(String, String, u32)>> = const { RefCell::new(None) };
    static NOTIF_TIMER: dom::Timer = const { dom::Timer::new() };
}

pub fn notification() {
    bridge::listen("show-notification", |p| {
        let Some(v) = crate::js::from_js::<Value>(p) else { return };
        let title = v["title"].as_str().unwrap_or("").to_string();
        let body = v["body"].as_str().unwrap_or("").to_string();
        let (Some(container), Some(title_el), Some(body_el)) = (by_id("notification-container"), by_id("notif-title"), by_id("notif-body")) else {
            return;
        };
        let hide_later = |container: web_sys::HtmlElement| {
            NOTIF_TIMER.with(|t| t.set(3000, move || dom::remove_class(&container, "show")));
        };
        // The same notification arriving again while visible stacks a counter.
        let repeat = LAST_NOTIF.with(|l| {
            let mut l = l.borrow_mut();
            match l.as_mut() {
                Some((t, b, count)) if *t == title && *b == body && dom::has_class(&container, "show") => {
                    *count += 1;
                    Some(*count)
                }
                _ => {
                    *l = Some((title.clone(), body.clone(), 1));
                    None
                }
            }
        });
        if let Some(count) = repeat {
            set_text(&title_el, &format!("{title} ({count})"));
            hide_later(container);
            return;
        }
        set_text(&title_el, &title);
        set_text(&body_el, &body);
        dom::remove_class(&container, "show");
        let _ = container.offset_width(); // restart the CSS transition
        dom::add_class(&container, "show");
        hide_later(container);
    });
}

fn update_profile(el: &web_sys::HtmlElement, profile: &Value) {
    let img = dom::qs_in(el, "img").and_then(|i| i.dyn_into::<web_sys::HtmlImageElement>().ok());
    let initial = profile["initial"].as_str().unwrap_or("");
    if initial.is_empty() {
        dom::set_display(el, "none");
        dom::remove_class(el, "has-image");
        if let Some(i) = img {
            let _ = i.remove_attribute("src");
        }
        return;
    }
    dom::set_display(el, "block");
    if let Some(span) = dom::qs_in(el, "span") {
        set_text(&span, initial);
    }
    let avatar = profile["avatar"].as_str().unwrap_or("");
    if let Some(i) = img {
        if avatar.is_empty() {
            let _ = i.remove_attribute("src");
            dom::remove_class(el, "has-image");
        } else {
            i.set_src(avatar);
            dom::add_class(el, "has-image");
        }
    }
}

pub fn cursor_overlay() {
    for img in dom::qsa(".profile img") {
        let parent = img.parent_element();
        dom::on_el(&img, "error", move |_| {
            if let Some(p) = &parent {
                dom::remove_class(p, "has-image");
            }
        });
    }
    bridge::listen("cursor-overlay-update", |p| {
        let Some(data) = crate::js::from_js::<Value>(p) else { return };
        let (Some(cursor), Some(label), Some(cprof), Some(active)) =
            (by_id("cursor"), by_id("label"), by_id("cursor-profile"), by_id("active-profile"))
        else {
            return;
        };
        if !data["visible"].as_bool().unwrap_or(false) {
            dom::remove_class(&cursor, "visible");
            dom::remove_class(&active, "visible");
            return;
        }
        let text = data["label"].as_str().unwrap_or("");
        set_text(&label, text);
        dom::set_display(&label, if text.is_empty() { "none" } else { "block" });
        dom::toggle_class(&cursor, "has-profile", !data["profile"].is_null());
        update_profile(&cprof, &data["profile"]);
        let x = data["x"].as_f64().unwrap_or(0.0);
        let y = data["y"].as_f64().unwrap_or(0.0);
        dom::set_style(&cursor, "transform", &format!("translate3d({}px, {}px, 0)", x - 3.0, y - 3.0));
        dom::add_class(&cursor, "visible");
        update_profile(&active, &data["activeProfile"]);
        if data["activeProfile"].is_object() {
            let ax = data["activeProfile"]["x"].as_f64().unwrap_or(0.0);
            let ay = data["activeProfile"]["y"].as_f64().unwrap_or(0.0);
            dom::set_style(&active, "transform", &format!("translate3d({}px, {}px, 0)", ax + 19.0, ay + 19.0));
            dom::add_class(&active, "visible");
        } else {
            dom::remove_class(&active, "visible");
        }
    });
}
