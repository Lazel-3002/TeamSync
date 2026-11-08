//! Chat image lightbox: zoom around the cursor, pan, rotate, copy, keyboard
//! navigation within the same message list (port of renderer.js L13886-14250).
//! A document-level delegated click opens it (chat lists are re-rendered).

use crate::i18n::t;
use crate::{dom, js, toast};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

const IMG_SELECTOR: &str = "img.chat-img, .dm-msg img";
const LIST_SELECTOR: &str = "#msgs, #dm-messages, #server-dm-messages";
const MIN_SCALE: f64 = 0.05;
const MAX_SCALE: f64 = 24.0;
const WHEEL_STEP: f64 = 1.0015;
const BTN_STEP: f64 = 1.25;

#[derive(Default)]
struct Lb {
    open: bool,
    items: Vec<HtmlImageElement>,
    index: i64,
    scale: f64,
    fit_scale: f64,
    rot: f64,
    tx: f64,
    ty: f64,
    nat_w: f64,
    nat_h: f64,
    dragging: bool,
    moved: bool,
    pointer_id: Option<i32>,
    drag_x: f64,
    drag_y: f64,
    drag_tx: f64,
    drag_ty: f64,
    last_focus: Option<HtmlElement>,
    key_listener: Option<dom::Listener>,
}

thread_local! {
    static LB: RefCell<Lb> = RefCell::new(Lb { scale: 1.0, fit_scale: 1.0, index: -1, ..Default::default() });
    static WIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn root() -> Option<HtmlElement> {
    dom::by_id("img-lightbox")
}
fn stage() -> Option<HtmlElement> {
    dom::by_id("ilb-stage")
}
fn img() -> Option<HtmlImageElement> {
    dom::by_id_as("ilb-img")
}

fn stage_size() -> (f64, f64, f64, f64) {
    let (iw, ih) = dom::inner_size();
    match stage() {
        Some(s) => {
            let r = dom::rect(&s);
            let w = if r.width() > 0.0 { r.width() } else { iw };
            let h = if r.height() > 0.0 { r.height() } else { ih };
            (w, h, r.left() + r.width() / 2.0, r.top() + r.height() / 2.0)
        }
        None => (iw, ih, iw / 2.0, ih / 2.0),
    }
}

fn rotated_size(l: &Lb) -> (f64, f64) {
    if (l.rot.abs() % 180.0) == 90.0 {
        (l.nat_h, l.nat_w)
    } else {
        (l.nat_w, l.nat_h)
    }
}

fn compute_fit_scale(l: &Lb) -> f64 {
    let (sw, sh, _, _) = stage_size();
    let (rw, rh) = rotated_size(l);
    if rw == 0.0 || rh == 0.0 {
        return 1.0;
    }
    // Leave room for the bars and side arrows; never upscale small images.
    let pad_x = (sw * 0.22).min(120.0);
    let pad_y = (sh * 0.28).min(150.0);
    let aw = (sw - pad_x).max(80.0);
    let ah = (sh - pad_y).max(80.0);
    (aw / rw).min(ah / rh).min(1.0).max(MIN_SCALE)
}

fn clamp_pan(l: &mut Lb) {
    let (sw, sh, _, _) = stage_size();
    let (rw, rh) = rotated_size(l);
    let lx = ((rw * l.scale) / 2.0 - sw / 2.0).max(0.0);
    let ly = ((rh * l.scale) / 2.0 - sh / 2.0).max(0.0);
    l.tx = if lx == 0.0 { 0.0 } else { l.tx.clamp(-lx, lx) };
    l.ty = if ly == 0.0 { 0.0 } else { l.ty.clamp(-ly, ly) };
}

fn apply() {
    let Some(im) = img() else { return };
    let (scale, fit, tf) = LB.with(|l| {
        let mut l = l.borrow_mut();
        clamp_pan(&mut l);
        (l.scale, l.fit_scale, format!("translate({}px, {}px) rotate({}deg) scale({})", l.tx, l.ty, l.rot, l.scale))
    });
    dom::set_style(&im, "transform", &tf);
    dom::toggle_class(&im, "ilb-pannable", scale > fit + 0.001);
    dom::set_text_id("ilb-zoom-pct", &format!("{}%", (scale * 100.0).round()));
    // The label states the CURRENT mode: "Actual size", "Fit", or nothing.
    let label = if (scale - 1.0).abs() < 0.005 {
        t("viewer.actualSize")
    } else if (scale - fit).abs() < 0.005 {
        t("viewer.fit")
    } else {
        String::new()
    };
    dom::set_text_id("ilb-fit-state", &label);
}

fn set_anim(on: bool) {
    if let Some(im) = img() {
        dom::toggle_class(&im, "ilb-anim", on);
    }
}

fn fit(animate: bool) {
    LB.with(|l| {
        let mut l = l.borrow_mut();
        l.fit_scale = compute_fit_scale(&l);
        l.scale = l.fit_scale;
        l.tx = 0.0;
        l.ty = 0.0;
    });
    set_anim(animate);
    apply();
}

/// Zooms keeping the anchor screen point fixed (stage centre by default).
fn zoom_to(next: f64, anchor: Option<(f64, f64)>, animate: bool) {
    let (_, _, cx, cy) = stage_size();
    let changed = LB.with(|l| {
        let mut l = l.borrow_mut();
        let c = next.clamp(MIN_SCALE, MAX_SCALE);
        if (c - l.scale).abs() < 1e-6 {
            return false;
        }
        let (ax, ay) = anchor.unwrap_or((cx, cy));
        let k = c / l.scale;
        l.tx = (ax - cx) - k * ((ax - cx) - l.tx);
        l.ty = (ay - cy) - k * ((ay - cy) - l.ty);
        l.scale = c;
        true
    });
    if changed {
        set_anim(animate);
        apply();
    }
}

/// 100 % ↔ fit; small images (fit == 100 %) go to 200 % so it is visible.
fn toggle_actual_size(anchor: Option<(f64, f64)>) {
    let (scale, fit_s) = LB.with(|l| (l.borrow().scale, l.borrow().fit_scale));
    if (scale - fit_s).abs() >= 0.005 {
        fit(true);
        return;
    }
    zoom_to(if (fit_s - 1.0).abs() < 0.005 { 2.0 } else { 1.0 }, anchor, true);
}

fn rotate(deg: f64) {
    LB.with(|l| {
        let mut l = l.borrow_mut();
        l.rot = (((l.rot + deg) % 360.0) + 360.0) % 360.0;
    });
    fit(true);
}

/// Reuses the chat's own download link (it carries the right file name).
fn source_info(el: &HtmlImageElement) -> (String, String) {
    let anchor = dom::closest_el(el, ".img-wrap").and_then(|w| dom::qs_in(&w, "a.dl-btn[download]"));
    let name = anchor
        .as_ref()
        .and_then(|a| dom::attr(a, "download"))
        .filter(|s| !s.is_empty())
        .or_else(|| dom::attr(el, "alt").filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "gorsel.png".into());
    let href = anchor.as_ref().and_then(|a| dom::attr(a, "href")).filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let c = el.current_src();
        if c.is_empty() { el.src() } else { c }
    });
    (name, href)
}

fn show(index: i64, animate: bool) {
    let Some(im) = img() else { return };
    let item = LB.with(|l| {
        let mut l = l.borrow_mut();
        if l.items.is_empty() {
            return None;
        }
        l.index = index.clamp(0, l.items.len() as i64 - 1);
        l.rot = 0.0;
        l.nat_w = 0.0;
        l.nat_h = 0.0;
        Some((l.items[l.index as usize].clone(), l.index, l.items.len()))
    });
    let Some((src, idx, n)) = item else { return };
    let (name, href) = source_info(&src);
    dom::remove_class(&im, "ilb-anim");
    dom::set_style(&im, "transform", "translate(0px, 0px) rotate(0deg) scale(1)");
    im.set_alt(&name);
    im.set_src(&href);
    dom::set_text_id("ilb-name", &name);
    dom::set_text_id("ilb-counter", &if n > 1 { format!("{} / {n}", idx + 1) } else { String::new() });
    if let Some(dl) = dom::by_id_as::<HtmlAnchorElement>("ilb-download") {
        dl.set_href(&href);
        dom::set_attr(&dl, "download", &name);
    }
    dom::class_id("ilb-prev", "hidden", n <= 1);
    dom::class_id("ilb-next", "hidden", n <= 1);
    // A cached image may not fire 'load'.
    if im.complete() && im.natural_width() > 0 {
        LB.with(|l| {
            let mut l = l.borrow_mut();
            l.nat_w = im.natural_width() as f64;
            l.nat_h = im.natural_height() as f64;
        });
        fit(animate);
    }
}

fn step(dir: i64) {
    let (n, i) = LB.with(|l| (l.borrow().items.len() as i64, l.borrow().index));
    if n < 2 {
        return;
    }
    show((i + dir + n) % n, false);
}

/// Canvas → PNG → clipboard (CSP forbids fetch(blob:/data:)).
async fn copy_image() {
    let r: Result<(), JsValue> = async {
        let im = img().ok_or("no image")?;
        if im.natural_width() == 0 {
            return Err("image not ready".into());
        }
        let canvas: HtmlCanvasElement = dom::create("canvas").unchecked_into();
        canvas.set_width(im.natural_width());
        canvas.set_height(im.natural_height());
        let ctx: CanvasRenderingContext2d = canvas.get_context("2d")?.ok_or("no ctx")?.dyn_into()?;
        ctx.draw_image_with_html_image_element(&im, 0.0, 0.0)?;
        let (tx, rx) = crate::modals::futures_oneshot::<Option<Blob>>();
        let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |b: JsValue| {
            if let Some(f) = tx.borrow_mut().take() {
                f(b.dyn_into::<Blob>().ok());
            }
        });
        canvas.to_blob_with_type(cb.as_ref().unchecked_ref(), "image/png")?;
        cb.forget();
        let blob = rx.await.flatten().ok_or("toBlob failed")?;
        let ctor: js_sys::Function = js::get(&js::global(), "ClipboardItem").dyn_into()?;
        let item = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&crate::jsobj! { "image/png" => blob }))?;
        let clip = js::get(&dom::window().navigator().into(), "clipboard");
        js::call_async(&clip, "write", &[js_sys::Array::of1(&item).into()]).await?;
        Ok(())
    }
    .await;
    match r {
        Ok(()) => toast::ok(&t("viewer.copied")),
        Err(e) => {
            crate::warn!("lightbox copy failed: {}", js::js_err(e));
            toast::danger(&t("viewer.copyFailed"));
        }
    }
}

fn on_key(e: Event) {
    if !LB.with(|l| l.borrow().open) {
        return;
    }
    let Some(k) = dom::as_kb(&e) else { return };
    let scale = LB.with(|l| l.borrow().scale);
    match k.key().as_str() {
        "Escape" => close(),
        "ArrowLeft" => step(-1),
        "ArrowRight" => step(1),
        "+" | "=" => zoom_to(scale * BTN_STEP, None, true),
        "-" | "_" => zoom_to(scale / BTN_STEP, None, true),
        "0" => fit(true),
        "1" => zoom_to(1.0, None, true),
        "r" | "R" => rotate(if k.shift_key() { -90.0 } else { 90.0 }),
        _ => return,
    }
    // App shortcuts (M/D/S/R, Esc focus exit, remote key relay) must not see these.
    e.prevent_default();
    e.stop_propagation();
}

fn ensure() -> bool {
    let (Some(root), Some(stage), Some(im)) = (root(), stage(), img()) else { return false };
    if WIRED.with(|w| w.replace(true)) {
        return true;
    }
    let (r2, s2) = (root.clone(), stage.clone());
    dom::on_el(&root, "click", move |e| {
        if LB.with(|l| std::mem::replace(&mut l.borrow_mut().moved, false)) {
            return;
        }
        if dom::event_target_el(&e).is_some_and(|t| r2.is_same_node(Some(&t)) || s2.is_same_node(Some(&t))) {
            close();
        }
    });
    dom::on_el(&im, "click", |e| e.stop_propagation());
    dom::on_el(&im, "dblclick", |e| {
        e.prevent_default();
        let m = dom::as_mouse(&e).map(|m| (m.client_x() as f64, m.client_y() as f64));
        toggle_actual_size(m);
    });
    let i2 = im.clone();
    dom::on_el(&stage, "dblclick", move |e| {
        if dom::event_target_el(&e).is_some_and(|t| i2.is_same_node(Some(&t))) {
            return;
        }
        e.prevent_default();
        let m = dom::as_mouse(&e).map(|m| (m.client_x() as f64, m.client_y() as f64));
        toggle_actual_size(m);
    });
    dom::on_passive(stage.as_ref(), "wheel", false, |e: Event| {
        e.prevent_default();
        e.stop_propagation();
        let Some(w) = e.dyn_ref::<WheelEvent>() else { return };
        let mut d = w.delta_y();
        match w.delta_mode() {
            1 => d *= 16.0,
            2 => d *= 400.0,
            _ => {}
        }
        let scale = LB.with(|l| l.borrow().scale);
        zoom_to(scale * WHEEL_STEP.powf(-d), Some((w.client_x() as f64, w.client_y() as f64)), false);
    });
    let i3 = im.clone();
    dom::on_el(&im, "pointerdown", move |e| {
        let Some(p) = e.dyn_ref::<PointerEvent>() else { return };
        if p.button() != 0 {
            return;
        }
        e.prevent_default();
        LB.with(|l| {
            let mut l = l.borrow_mut();
            l.dragging = true;
            l.moved = false;
            l.pointer_id = Some(p.pointer_id());
            l.drag_x = p.client_x() as f64;
            l.drag_y = p.client_y() as f64;
            l.drag_tx = l.tx;
            l.drag_ty = l.ty;
        });
        dom::remove_class(&i3, "ilb-anim");
        dom::add_class(&i3, "ilb-grabbing");
        let _ = i3.set_pointer_capture(p.pointer_id());
    });
    dom::on_el(&im, "pointermove", |e| {
        let Some(p) = e.dyn_ref::<PointerEvent>() else { return };
        let moved = LB.with(|l| {
            let mut l = l.borrow_mut();
            if !l.dragging || l.pointer_id != Some(p.pointer_id()) {
                return false;
            }
            let dx = p.client_x() as f64 - l.drag_x;
            let dy = p.client_y() as f64 - l.drag_y;
            if dx.abs() > 3.0 || dy.abs() > 3.0 {
                l.moved = true;
            }
            l.tx = l.drag_tx + dx;
            l.ty = l.drag_ty + dy;
            true
        });
        if moved {
            apply();
        }
    });
    for ev in ["pointerup", "pointercancel"] {
        let i4 = im.clone();
        dom::on_el(&im, ev, move |e| {
            let Some(p) = e.dyn_ref::<PointerEvent>() else { return };
            let ended = LB.with(|l| {
                let mut l = l.borrow_mut();
                if !l.dragging || l.pointer_id != Some(p.pointer_id()) {
                    return false;
                }
                l.dragging = false;
                l.pointer_id = None;
                true
            });
            if ended {
                dom::remove_class(&i4, "ilb-grabbing");
                let _ = i4.release_pointer_capture(p.pointer_id());
            }
        });
    }
    let bind = |id: &str, f: fn()| {
        if let Some(el) = dom::by_id(id) {
            dom::on_el(&el, "click", move |e| {
                e.prevent_default();
                e.stop_propagation();
                f();
            });
        }
    };
    bind("ilb-close", close);
    bind("ilb-prev", || step(-1));
    bind("ilb-next", || step(1));
    bind("ilb-zoom-in", || zoom_to(LB.with(|l| l.borrow().scale) * BTN_STEP, None, true));
    bind("ilb-zoom-out", || zoom_to(LB.with(|l| l.borrow().scale) / BTN_STEP, None, true));
    bind("ilb-zoom-label", || toggle_actual_size(None));
    bind("ilb-rotate-left", || rotate(-90.0));
    bind("ilb-rotate-right", || rotate(90.0));
    bind("ilb-copy", || dom::spawn(copy_image()));
    // The download link must keep its default action.
    if let Some(dl) = dom::by_id("ilb-download") {
        dom::on_el(&dl, "click", |e| e.stop_propagation());
    }
    let i5 = im.clone();
    dom::on_el(&im, "load", move |_| {
        LB.with(|l| {
            let mut l = l.borrow_mut();
            l.nat_w = i5.natural_width().max(1) as f64;
            l.nat_h = i5.natural_height().max(1) as f64;
        });
        fit(false);
    });
    dom::on_el(dom::window().as_ref(), "resize", |_| {
        if LB.with(|l| l.borrow().open) {
            fit(false);
        }
    });
    true
}

pub fn open(el: &HtmlImageElement) {
    if !ensure() {
        return;
    }
    let scope: Element = dom::closest_el(el, LIST_SELECTOR)
        .map(Into::into)
        .or_else(|| el.parent_element())
        .unwrap_or_else(|| dom::body().into());
    let found: Vec<HtmlImageElement> = dom::qsa_in(&scope, IMG_SELECTOR).into_iter().map(|e| e.unchecked_into()).collect();
    let items = if found.is_empty() { vec![el.clone()] } else { found };
    let at = items.iter().position(|i| i == el).unwrap_or(0) as i64;
    let listener = dom::Listener::new(dom::document().as_ref(), "keydown", true, on_key);
    let last = dom::active_element().and_then(|a| a.dyn_into::<HtmlElement>().ok());
    LB.with(|l| {
        let mut l = l.borrow_mut();
        l.items = items;
        l.last_focus = last;
        l.open = true;
        if let Some(old) = l.key_listener.replace(listener) {
            old.remove();
        }
    });
    if let Some(r) = root() {
        dom::remove_class(&r, "hidden");
        dom::set_attr(&r, "aria-hidden", "false");
        dom::set_attr(&r, "aria-label", &t("viewer.title"));
    }
    show(at, false);
    if let Some(c) = dom::by_id("ilb-close") {
        let o = FocusOptions::new();
        o.set_prevent_scroll(true);
        let _ = c.focus_with_options(&o);
    }
}

pub fn close() {
    let Some(r) = root() else { return };
    let (listener, last) = LB.with(|l| {
        let mut l = l.borrow_mut();
        l.open = false;
        l.dragging = false;
        l.items.clear();
        l.index = -1;
        (l.key_listener.take(), l.last_focus.take())
    });
    if let Some(li) = listener {
        li.remove();
    }
    dom::add_class(&r, "hidden");
    dom::set_attr(&r, "aria-hidden", "true");
    // Only the decoded big image is dropped; the blob URL stays valid.
    if let Some(im) = img() {
        let _ = im.remove_attribute("src");
    }
    if let Some(f) = last.filter(|f| dom::document().contains(Some(f))) {
        let o = FocusOptions::new();
        o.set_prevent_scroll(true);
        let _ = f.focus_with_options(&o);
    }
}

pub fn bind() {
    dom::on_el(dom::document().as_ref(), "click", |e| {
        let Some(t) = dom::event_target_el(&e) else { return };
        if t.tag_name() != "IMG" || t.closest("#img-lightbox").ok().flatten().is_some() || !t.matches(IMG_SELECTOR).unwrap_or(false) {
            return;
        }
        e.prevent_default();
        open(t.unchecked_ref());
    });
}
