//! Drag-to-resize chat panels (port of js/dm-resize.js). Heights live in
//! CSS variables on <html> and persist per panel.

use crate::{dom, storage};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::PointerEvent;

pub struct Panel {
    pub kind: &'static str,
    variable: &'static str,
    storage_key: &'static str,
    selector: &'static str,
    min: f64,
    reserve: f64,
    dynamic_reserve: bool,
    fallback: f64,
}

const PANELS: &[Panel] = &[
    Panel { kind: "roomChat", variable: "--room-chat-height", storage_key: "teamsync_room_chat_height", selector: ".chat", min: 160.0, reserve: 320.0, dynamic_reserve: true, fallback: 280.0 },
    Panel { kind: "server", variable: "--dm-server-height", storage_key: "teamsync_server_dm_height", selector: ".mcard.server-dm-card", min: 320.0, reserve: 90.0, dynamic_reserve: false, fallback: 500.0 },
    Panel { kind: "menu", variable: "--dm-menu-height", storage_key: "teamsync_menu_dm_height", selector: "#step-action", min: 260.0, reserve: 190.0, dynamic_reserve: false, fallback: 440.0 },
];

fn panel(kind: &str) -> Option<&'static Panel> {
    PANELS.iter().find(|p| p.kind == kind)
}

fn measured_reserve(p: &Panel) -> f64 {
    let Some(target) = dom::qs(p.selector) else { return p.reserve };
    let Some(parent) = target.parent_element() else { return p.reserve };
    let kids = parent.children();
    let used: f64 = (0..kids.length()).filter_map(|i| kids.item(i)).filter(|c| !c.is_same_node(Some(&target))).map(|c| dom::rect(&c).height()).sum();
    if kids.length() <= 1 {
        return p.reserve;
    }
    if used > 0.0 {
        used + 12.0
    } else {
        p.reserve
    }
}

fn clamp(p: &Panel, h: f64) -> f64 {
    let reserve = if p.dynamic_reserve { measured_reserve(p) } else { p.reserve };
    let limit = (dom::inner_size().1 - reserve).max(p.min);
    h.max(p.min).min(limit).round()
}

fn stored(p: &Panel) -> f64 {
    storage::get(p.storage_key).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| *v > 0.0).map(|v| v.trunc()).unwrap_or(p.fallback)
}

fn apply(p: &Panel, h: f64) {
    let _ = dom::html().style().set_property(p.variable, &format!("{}px", clamp(p, h)));
}

fn apply_stored() {
    for p in PANELS {
        apply(p, stored(p));
    }
}

pub fn set(kind: &str, h: f64) -> Option<f64> {
    let p = panel(kind)?;
    apply(p, h);
    let c = clamp(p, h);
    storage::set(p.storage_key, &c.to_string());
    Some(c)
}

pub fn current(kind: &str) -> Option<f64> {
    panel(kind).map(|p| clamp(p, stored(p)))
}

struct Drag {
    listeners: Vec<dom::Listener>,
}

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

fn bind_handle(handle: web_sys::HtmlElement) {
    let Some(p) = dom::data(&handle, "dmResize").and_then(|k| panel(&k)) else { return };
    let h2 = handle.clone();
    dom::on_el(&handle, "pointerdown", move |e| {
        let Some(ev) = e.dyn_ref::<PointerEvent>() else { return };
        if ev.button() != 0 {
            return;
        }
        let Some(target) = dom::qs(p.selector) else { return };
        e.prevent_default();
        let start_y = ev.client_y() as f64;
        let start_h = dom::rect(&target).height();
        let height = std::rc::Rc::new(std::cell::Cell::new(start_h));
        let pid = ev.pointer_id();
        let _ = h2.set_pointer_capture(pid);
        dom::add_class(&h2, "dragging");
        dom::add_class(&dom::body(), "dm-resizing");
        let hm = height.clone();
        let mv = dom::Listener::new(dom::window().as_ref(), "pointermove", false, move |me| {
            if let Some(m) = me.dyn_ref::<PointerEvent>() {
                let h = clamp(p, start_h + (start_y - m.client_y() as f64));
                hm.set(h);
                apply(p, h);
            }
        });
        let stop = {
            let (handle, height) = (h2.clone(), height.clone());
            move |_: web_sys::Event| {
                dom::remove_class(&handle, "dragging");
                dom::remove_class(&dom::body(), "dm-resizing");
                let _ = handle.release_pointer_capture(pid);
                storage::set(p.storage_key, &height.get().to_string());
                // Drop listeners after this event finishes dispatching.
                dom::set_timeout(0, || {
                    if let Some(d) = DRAG.with(|d| d.borrow_mut().take()) {
                        for l in d.listeners {
                            l.remove();
                        }
                    }
                });
            }
        };
        let up = dom::Listener::new(dom::window().as_ref(), "pointerup", false, stop.clone());
        let cancel = dom::Listener::new(dom::window().as_ref(), "pointercancel", false, stop);
        DRAG.with(|d| *d.borrow_mut() = Some(Drag { listeners: vec![mv, up, cancel] }));
    });
    dom::on_el(&handle, "dblclick", move |_| {
        apply(p, p.fallback);
        storage::set(p.storage_key, &p.fallback.to_string());
    });
}

pub fn init() {
    apply_stored();
    for h in dom::qsa("[data-dm-resize]") {
        bind_handle(h);
    }
    dom::on_el(dom::window().as_ref(), "resize", |_| apply_stored());
}
