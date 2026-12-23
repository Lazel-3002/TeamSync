//! DOM helpers — the Rust equivalents of the `document.getElementById(...)`,
//! `classList`, `addEventListener` idioms used throughout the old renderer.

use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::convert::FromWasmAbi;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, HtmlInputElement, Window};

pub fn window() -> Window {
    web_sys::window().expect("no window")
}

pub fn document() -> Document {
    window().document().expect("no document")
}

pub fn body() -> HtmlElement {
    document().body().expect("no body")
}

pub fn html() -> HtmlElement {
    document().document_element().expect("no <html>").unchecked_into()
}

pub fn by_id(id: &str) -> Option<HtmlElement> {
    document().get_element_by_id(id).and_then(|e| e.dyn_into().ok())
}

pub fn by_id_as<T: JsCast>(id: &str) -> Option<T> {
    document().get_element_by_id(id).and_then(|e| e.dyn_into().ok())
}

pub fn input(id: &str) -> Option<HtmlInputElement> {
    by_id_as(id)
}

pub fn qs(sel: &str) -> Option<HtmlElement> {
    document().query_selector(sel).ok().flatten().and_then(|e| e.dyn_into().ok())
}

pub fn qs_in(root: &Element, sel: &str) -> Option<HtmlElement> {
    root.query_selector(sel).ok().flatten().and_then(|e| e.dyn_into().ok())
}

pub fn qsa(sel: &str) -> Vec<HtmlElement> {
    node_list(document().query_selector_all(sel).ok())
}

pub fn qsa_in(root: &Element, sel: &str) -> Vec<HtmlElement> {
    node_list(root.query_selector_all(sel).ok())
}

fn node_list(list: Option<web_sys::NodeList>) -> Vec<HtmlElement> {
    let mut out = Vec::new();
    if let Some(list) = list {
        for i in 0..list.length() {
            if let Some(el) = list.item(i).and_then(|n| n.dyn_into::<HtmlElement>().ok()) {
                out.push(el);
            }
        }
    }
    out
}

pub fn create(tag: &str) -> HtmlElement {
    document().create_element(tag).expect("createElement").unchecked_into()
}

pub fn create_with(tag: &str, class: &str, html: &str) -> HtmlElement {
    let el = create(tag);
    if !class.is_empty() {
        el.set_class_name(class);
    }
    if !html.is_empty() {
        el.set_inner_html(html);
    }
    el
}

pub fn set_text(el: &Element, s: &str) {
    el.set_text_content(Some(s));
}

pub fn text_of(el: &Element) -> String {
    el.text_content().unwrap_or_default()
}

pub fn set_text_id(id: &str, s: &str) {
    if let Some(el) = by_id(id) {
        el.set_text_content(Some(s));
    }
}

pub fn set_html_id(id: &str, s: &str) {
    if let Some(el) = by_id(id) {
        el.set_inner_html(s);
    }
}

pub fn add_class(el: &Element, c: &str) {
    let _ = el.class_list().add_1(c);
}

pub fn remove_class(el: &Element, c: &str) {
    let _ = el.class_list().remove_1(c);
}

/// `classList.toggle(c, force)` — never rewrites the attribute for a no-op
/// change (important: MutationObservers watch several of these elements).
pub fn toggle_class(el: &Element, c: &str, on: bool) {
    let _ = el.class_list().toggle_with_force(c, on);
}

pub fn has_class(el: &Element, c: &str) -> bool {
    el.class_list().contains(c)
}

pub fn class_id(id: &str, c: &str, on: bool) {
    if let Some(el) = by_id(id) {
        toggle_class(&el, c, on);
    }
}

pub fn show_id(id: &str) {
    class_id(id, "hidden", false);
}

pub fn hide_id(id: &str) {
    class_id(id, "hidden", true);
}

pub fn is_hidden(el: &Element) -> bool {
    has_class(el, "hidden")
}

pub fn attr(el: &Element, name: &str) -> Option<String> {
    el.get_attribute(name)
}

pub fn set_attr(el: &Element, name: &str, val: &str) {
    let _ = el.set_attribute(name, val);
}

pub fn remove_attr(el: &Element, name: &str) {
    let _ = el.remove_attribute(name);
}

/// `el.dataset[key]`: accepts the dataset (camelCase) name, like the JS code
/// did — `data(el, "srvMenu")` reads `data-srv-menu`. Kebab keys pass through.
pub fn data(el: &Element, key: &str) -> Option<String> {
    el.get_attribute(&data_attr(key))
}

/// Dataset name → attribute name (`srvMenu` → `data-srv-menu`).
pub fn data_attr(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 8);
    out.push_str("data-");
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn set_style(el: &HtmlElement, prop: &str, val: &str) {
    let _ = el.style().set_property(prop, val);
}

pub fn set_display(el: &HtmlElement, val: &str) {
    set_style(el, "display", val);
}

pub fn display_id(id: &str, val: &str) {
    if let Some(el) = by_id(id) {
        set_display(&el, val);
    }
}

pub fn value(id: &str) -> String {
    let Some(el) = document().get_element_by_id(id) else { return String::new() };
    if let Some(i) = el.dyn_ref::<HtmlInputElement>() {
        return i.value();
    }
    if let Some(t) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return t.value();
    }
    if let Some(s) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        return s.value();
    }
    String::new()
}

pub fn set_value(id: &str, v: &str) {
    let Some(el) = document().get_element_by_id(id) else { return };
    if let Some(i) = el.dyn_ref::<HtmlInputElement>() {
        i.set_value(v);
    } else if let Some(t) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        t.set_value(v);
    } else if let Some(s) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        s.set_value(v);
    }
}

pub fn checked(id: &str) -> bool {
    input(id).map(|i| i.checked()).unwrap_or(false)
}

pub fn set_checked(id: &str, v: bool) {
    if let Some(i) = input(id) {
        i.set_checked(v);
    }
}

pub fn el_value(el: &Element) -> String {
    if let Some(i) = el.dyn_ref::<HtmlInputElement>() {
        return i.value();
    }
    if let Some(t) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return t.value();
    }
    if let Some(s) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        return s.value();
    }
    String::new()
}

/// Registers a listener for the life of the page.
pub fn on<E, F>(target: &EventTarget, event: &str, f: F)
where
    E: FromWasmAbi + 'static,
    F: FnMut(E) + 'static,
{
    let cb = Closure::<dyn FnMut(E)>::new(f);
    let _ = target.add_event_listener_with_callback(event, cb.as_ref().unchecked_ref());
    cb.forget();
}

/// Capture-phase listener.
pub fn on_capture<E, F>(target: &EventTarget, event: &str, f: F)
where
    E: FromWasmAbi + 'static,
    F: FnMut(E) + 'static,
{
    let cb = Closure::<dyn FnMut(E)>::new(f);
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_capture(true);
    let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
        event,
        cb.as_ref().unchecked_ref(),
        &opts,
    );
    cb.forget();
}

pub fn on_passive<E, F>(target: &EventTarget, event: &str, passive: bool, f: F)
where
    E: FromWasmAbi + 'static,
    F: FnMut(E) + 'static,
{
    let cb = Closure::<dyn FnMut(E)>::new(f);
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_passive(passive);
    let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
        event,
        cb.as_ref().unchecked_ref(),
        &opts,
    );
    cb.forget();
}

/// A removable listener. Dropping the handle does NOT remove it; call `remove`.
pub struct Listener {
    target: EventTarget,
    event: String,
    capture: bool,
    cb: Closure<dyn FnMut(Event)>,
}

impl Listener {
    pub fn new(target: &EventTarget, event: &str, capture: bool, f: impl FnMut(Event) + 'static) -> Self {
        let cb = Closure::<dyn FnMut(Event)>::new(f);
        let _ = target.add_event_listener_with_callback_and_bool(event, cb.as_ref().unchecked_ref(), capture);
        Listener { target: target.clone(), event: event.to_string(), capture, cb }
    }
    pub fn remove(self) {
        let _ = self.target.remove_event_listener_with_callback_and_bool(
            &self.event,
            self.cb.as_ref().unchecked_ref(),
            self.capture,
        );
    }
}

pub fn on_id<F: FnMut(Event) + 'static>(id: &str, event: &str, f: F) {
    if let Some(el) = by_id(id) {
        on::<Event, _>(&el, event, f);
    }
}

pub fn on_click<F: FnMut(Event) + 'static>(id: &str, f: F) {
    on_id(id, "click", f);
}

pub fn on_el<F: FnMut(Event) + 'static>(el: &EventTarget, event: &str, f: F) {
    on::<Event, _>(el, event, f);
}

pub fn click_id(id: &str) {
    if let Some(el) = by_id(id) {
        el.click();
    }
}

pub fn focus_id(id: &str) {
    if let Some(el) = by_id(id) {
        let _ = el.focus();
    }
}

pub fn remove_el(el: &Element) {
    el.remove();
}

pub fn remove_id(id: &str) {
    if let Some(el) = document().get_element_by_id(id) {
        el.remove();
    }
}

pub fn event_target_el(e: &Event) -> Option<Element> {
    e.target().and_then(|t| t.dyn_into::<Element>().ok())
}

/// `event.target.closest(sel)`.
pub fn closest(e: &Event, sel: &str) -> Option<HtmlElement> {
    event_target_el(e)
        .and_then(|t| t.closest(sel).ok().flatten())
        .and_then(|el| el.dyn_into().ok())
}

pub fn closest_el(el: &Element, sel: &str) -> Option<HtmlElement> {
    el.closest(sel).ok().flatten().and_then(|el| el.dyn_into().ok())
}

pub fn contains(parent: &Element, child: &Element) -> bool {
    parent.contains(Some(child))
}

pub fn active_element() -> Option<Element> {
    document().active_element()
}

pub fn dispatch(target: &EventTarget, name: &str) {
    if let Ok(ev) = Event::new_with_event_init_dict(name, &{
        let init = web_sys::EventInit::new();
        init.set_bubbles(true);
        init
    }) {
        let _ = target.dispatch_event(&ev);
    }
}

pub fn dispatch_custom(target: &EventTarget, name: &str, detail: &JsValue) {
    let init = web_sys::CustomEventInit::new();
    init.set_detail(detail);
    init.set_bubbles(true);
    if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict(name, &init) {
        let _ = target.dispatch_event(&ev);
    }
}

pub fn rect(el: &Element) -> web_sys::DomRect {
    el.get_bounding_client_rect()
}

pub fn inner_size() -> (f64, f64) {
    let w = window();
    (
        w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(0.0),
        w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0),
    )
}

pub fn scroll_to_bottom(el: &Element) {
    el.set_scroll_top(el.scroll_height());
}

pub fn computed_style(el: &Element, prop: &str) -> String {
    window()
        .get_computed_style(el)
        .ok()
        .flatten()
        .and_then(|s| s.get_property_value(prop).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Timers

thread_local! {
    static TIMER_CBS: RefCell<std::collections::HashMap<i32, Closure<dyn FnMut()>>> = RefCell::new(Default::default());
}

/// `setTimeout`. The closure is freed after it runs or is cleared.
pub fn set_timeout(ms: i32, f: impl FnOnce() + 'static) -> i32 {
    let slot: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));
    let slot2 = slot.clone();
    let mut f = Some(f);
    let cb = Closure::<dyn FnMut()>::new(move || {
        if let Some(f) = f.take() {
            f();
        }
        if let Some(id) = *slot2.borrow() {
            // Drop our own closure on the next tick (dropping while running is UB-ish
            // for wasm-bindgen closures, so defer it).
            let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(
                Closure::once_into_js(move || {
                    TIMER_CBS.with(|t| t.borrow_mut().remove(&id));
                })
                .unchecked_ref(),
                0,
            );
        }
    });
    let id = window()
        .set_timeout_with_callback_and_timeout_and_arguments_0(cb.as_ref().unchecked_ref(), ms.max(0))
        .unwrap_or(0);
    *slot.borrow_mut() = Some(id);
    TIMER_CBS.with(|t| t.borrow_mut().insert(id, cb));
    id
}

/// Drops a closure on the next tick: the timer being cleared may be the one
/// currently running, and freeing a closure while it executes is an error.
fn drop_later(cb: Closure<dyn FnMut()>) {
    let holder = std::cell::RefCell::new(Some(cb));
    let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(
        Closure::once_into_js(move || {
            holder.borrow_mut().take();
        })
        .unchecked_ref(),
        0,
    );
}

pub fn clear_timeout(id: i32) {
    if id != 0 {
        window().clear_timeout_with_handle(id);
        if let Some(cb) = TIMER_CBS.with(|t| t.borrow_mut().remove(&id)) {
            drop_later(cb);
        }
    }
}

thread_local! {
    static INTERVAL_CBS: RefCell<std::collections::HashMap<i32, Closure<dyn FnMut()>>> = RefCell::new(Default::default());
}

pub fn set_interval(ms: i32, f: impl FnMut() + 'static) -> i32 {
    let cb = Closure::<dyn FnMut()>::new(f);
    let id = window()
        .set_interval_with_callback_and_timeout_and_arguments_0(cb.as_ref().unchecked_ref(), ms.max(1))
        .unwrap_or(0);
    INTERVAL_CBS.with(|t| t.borrow_mut().insert(id, cb));
    id
}

pub fn clear_interval(id: i32) {
    if id != 0 {
        window().clear_interval_with_handle(id);
        if let Some(cb) = INTERVAL_CBS.with(|t| t.borrow_mut().remove(&id)) {
            drop_later(cb);
        }
    }
}

/// A timer slot that replaces (clears) its previous timer when re-armed —
/// the `clearTimeout(x); x = setTimeout(...)` idiom.
#[derive(Default)]
pub struct Timer(std::cell::Cell<i32>);

impl Timer {
    pub const fn new() -> Self {
        Timer(std::cell::Cell::new(0))
    }
    pub fn set(&self, ms: i32, f: impl FnOnce() + 'static) {
        self.clear();
        self.0.set(set_timeout(ms, f));
    }
    pub fn clear(&self) {
        clear_timeout(self.0.replace(0));
    }
    pub fn active(&self) -> bool {
        self.0.get() != 0
    }
    /// Marks the timer as fired (call at the start of the callback).
    pub fn fired(&self) {
        self.0.set(0);
    }
}

#[derive(Default)]
pub struct Interval(std::cell::Cell<i32>);

impl Interval {
    pub const fn new() -> Self {
        Interval(std::cell::Cell::new(0))
    }
    pub fn set(&self, ms: i32, f: impl FnMut() + 'static) {
        self.clear();
        self.0.set(set_interval(ms, f));
    }
    pub fn clear(&self) {
        clear_interval(self.0.replace(0));
    }
    pub fn active(&self) -> bool {
        self.0.get() != 0
    }
}

pub fn raf(f: impl FnOnce() + 'static) -> i32 {
    window()
        .request_animation_frame(Closure::once_into_js(f).unchecked_ref())
        .unwrap_or(0)
}

pub fn now() -> f64 {
    js_sys::Date::now()
}

pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

pub fn perf_now() -> f64 {
    window().performance().map(|p| p.now()).unwrap_or_else(js_sys::Date::now)
}

pub fn spawn<F: std::future::Future<Output = ()> + 'static>(f: F) {
    wasm_bindgen_futures::spawn_local(f);
}

/// `await new Promise(r => setTimeout(r, ms))`.
pub async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms.max(0));
    });
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

/// Escapes text for safe interpolation into innerHTML templates.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn prevent(e: &Event) {
    e.prevent_default();
}

pub fn stop(e: &Event) {
    e.stop_propagation();
}

pub fn key_of(e: &Event) -> String {
    e.dyn_ref::<web_sys::KeyboardEvent>().map(|k| k.key()).unwrap_or_default()
}

pub fn as_kb(e: &Event) -> Option<&web_sys::KeyboardEvent> {
    e.dyn_ref::<web_sys::KeyboardEvent>()
}

pub fn as_mouse(e: &Event) -> Option<&web_sys::MouseEvent> {
    e.dyn_ref::<web_sys::MouseEvent>()
}

pub fn is_visible(el: &HtmlElement) -> bool {
    el.offset_parent().is_some()
}

pub fn copy_to_clipboard(text: &str) -> js_sys::Promise {
    window().navigator().clipboard().write_text(text)
}

pub fn location_search_param(name: &str) -> Option<String> {
    let search = window().location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    params.get(name)
}

/// Oynatır. Kaynak hemen değişirse `play()` reddedilir (AbortError); yeni kaynak
/// kendi `play()` çağrısıyla sürer, yakalanmayan hata olarak görünmesin.
pub fn play(el: &web_sys::HtmlMediaElement) {
    if let Ok(p) = el.play() {
        spawn(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(p).await;
        });
    }
}
