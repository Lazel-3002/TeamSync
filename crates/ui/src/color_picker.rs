//! Themed colour picker that replaces the native `<input type="color">`
//! dialog (port of js/color-picker.js). The input keeps working as before:
//! picking fires `input`, closing with a new value fires `change`.
//! Opt out per input with `data-native-color="true"`.

use crate::{dom, storage};
use std::cell::{Cell, RefCell};
use wasm_bindgen::JsCast;
use web_sys::{Event, HtmlElement, HtmlInputElement, PointerEvent};

const CSS: &str = include_str!("../../../web/css/color-picker.css");
const RECENT_KEY: &str = "teamsync_color_recents";
const RECENT_MAX: usize = 10;
const PRESETS: &[&str] = &[
    "#ffffff", "#d1d5db", "#9ca3af", "#4b5563", "#1f2937", "#000000", "#ef4444", "#f97316", "#f59e0b", "#eab308", "#84cc16", "#22c55e", "#10b981",
    "#14b8a6", "#06b6d4", "#3b82f6", "#6366f1", "#8b5cf6", "#d946ef", "#ec4899",
];
const EYE_SVG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m2 22 1-1h3l9-9"/><path d="M3 21v-3l9-9"/><path d="m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z"/></svg>"#;

fn text(key: &str) -> &'static str {
    let lang = storage::get("teamsync_language").unwrap_or_else(|| "en".into());
    let row: [&'static str; 3] = match lang.as_str() {
        "tr" => ["Renk seçici", "Son kullanılan", "Ekrandan renk seç"],
        "de" => ["Farbwähler", "Zuletzt", "Farbe vom Bildschirm wählen"],
        "es" => ["Selector de color", "Recientes", "Elegir color de la pantalla"],
        "fr" => ["Sélecteur de couleur", "Récents", "Choisir une couleur à l’écran"],
        "pt-BR" => ["Seletor de cores", "Recentes", "Escolher cor da tela"],
        "ru" => ["Выбор цвета", "Недавние", "Выбрать цвет с экрана"],
        "ar" => ["منتقي الألوان", "الأخيرة", "اختر لونًا من الشاشة"],
        "kk" => ["Түс таңдағыш", "Соңғылары", "Экраннан түс таңдау"],
        "tk" => ["Reňk saýlaýjy", "Soňkylar", "Ekrandan reňk saýla"],
        "mn" => ["Өнгө сонгогч", "Сүүлийн", "Дэлгэцээс өнгө сонгох"],
        "zh-CN" => ["颜色选择器", "最近使用", "从屏幕取色"],
        "ja" => ["カラーピッカー", "最近の色", "画面から色を選択"],
        _ => ["Color picker", "Recent", "Pick color from screen"],
    };
    match key {
        "title" => row[0],
        "recent" => row[1],
        _ => row[2],
    }
}

// ------------------------------------------------------------ colour math

pub fn normalize_hex(raw: &str) -> Option<String> {
    let v = raw.trim().trim_start_matches('#');
    let v: String = if v.len() == 3 && v.chars().all(|c| c.is_ascii_hexdigit()) { v.chars().flat_map(|c| [c, c]).collect() } else { v.to_string() };
    (v.len() == 6 && v.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", v.to_lowercase()))
}

pub fn hex_to_rgb(hex: &str) -> (f64, f64, f64) {
    let v = normalize_hex(hex).unwrap_or_else(|| "#000000".into());
    let p = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).unwrap_or(0) as f64;
    (p(1), p(3), p(5))
}

pub fn rgb_to_hex((r, g, b): (f64, f64, f64)) -> String {
    let c = |n: f64| n.round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", c(r), c(g), c(b))
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Hsv {
    pub h: f64,
    pub s: f64,
    pub v: f64,
}

pub fn rgb_to_hsv((r, g, b): (f64, f64, f64)) -> Hsv {
    let (rn, gn, bn) = (r / 255.0, g / 255.0, b / 255.0);
    let max = rn.max(gn).max(bn);
    let min = rn.min(gn).min(bn);
    let d = max - min;
    let mut h = 0.0;
    if d != 0.0 {
        h = if max == rn {
            ((gn - bn) / d) % 6.0
        } else if max == gn {
            (bn - rn) / d + 2.0
        } else {
            (rn - gn) / d + 4.0
        };
        h *= 60.0;
        if h < 0.0 {
            h += 360.0;
        }
    }
    Hsv { h, s: if max != 0.0 { d / max } else { 0.0 }, v: max }
}

pub fn hsv_to_rgb(Hsv { h, s, v }: Hsv) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    ((r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0)
}

fn is_light((r, g, b): (f64, f64, f64)) -> bool {
    0.299 * r + 0.587 * g + 0.114 * b > 150.0
}

fn load_recents() -> Vec<String> {
    storage::get_value(RECENT_KEY).as_array().map(|a| a.iter().filter_map(|v| v.as_str().and_then(normalize_hex)).take(RECENT_MAX).collect()).unwrap_or_default()
}

fn push_recent(hex: &str) {
    let Some(v) = normalize_hex(hex) else { return };
    let mut list: Vec<String> = load_recents().into_iter().filter(|c| *c != v).collect();
    list.insert(0, v);
    list.truncate(RECENT_MAX);
    storage::set_json(RECENT_KEY, &list);
}

// ------------------------------------------------------------------- panel

struct Els {
    panel: HtmlElement,
    sv: HtmlElement,
    sv_dot: HtmlElement,
    hue: HtmlElement,
    hue_dot: HtmlElement,
    eye: HtmlElement,
    recents: HtmlElement,
    recent_head: HtmlElement,
    fields: Vec<(&'static str, HtmlInputElement)>,
}

thread_local! {
    static ELS: RefCell<Option<std::rc::Rc<Els>>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<HtmlInputElement>> = const { RefCell::new(None) };
    static START: RefCell<String> = RefCell::new(String::new());
    static HSV: Cell<Hsv> = Cell::new(Hsv::default());
    static EDITING: Cell<Option<&'static str>> = const { Cell::new(None) };
    static SUPPRESS_OPEN: Cell<bool> = const { Cell::new(false) };
    static CLOSE_TIMER: dom::Timer = const { dom::Timer::new() };
    static PLACE_LISTENERS: RefCell<Vec<dom::Listener>> = const { RefCell::new(Vec::new()) };
}

fn els() -> Option<std::rc::Rc<Els>> {
    ELS.with(|e| e.borrow().clone())
}

fn ensure_styles() {
    if dom::by_id("tscp-styles").is_some() {
        return;
    }
    let s = dom::create("style");
    s.set_id("tscp-styles");
    dom::set_text(&s, CSS);
    if let Some(h) = dom::document().head() {
        let _ = h.append_child(&s);
    }
}

fn swatch(hex: &str) -> HtmlElement {
    let b = dom::create("button");
    dom::set_attr(&b, "type", "button");
    b.set_class_name("tscp-swatch");
    dom::set_attr(&b, "data-tscp-swatch", hex);
    dom::set_style(&b, "background", hex);
    b.set_title(&hex.to_uppercase());
    dom::set_attr(&b, "aria-label", &hex.to_uppercase());
    b
}

fn build() -> std::rc::Rc<Els> {
    if let Some(e) = els().filter(|e| e.panel.is_connected()) {
        return e;
    }
    ensure_styles();
    let panel = dom::create("div");
    panel.set_class_name("tscp-panel");
    dom::set_attr(&panel, "role", "dialog");
    panel.set_inner_html(&format!(
        r#"
      <div class="tscp-sv" tabindex="0" role="application"><i class="tscp-sv-dot"></i></div>
      <div class="tscp-row">
        <button type="button" class="tscp-eye">{EYE_SVG}</button>
        <i class="tscp-preview"></i>
        <div class="tscp-hue" tabindex="0" role="slider" aria-valuemin="0" aria-valuemax="359"><i class="tscp-hue-dot"></i></div>
      </div>
      <div class="tscp-fields">
        <label class="tscp-field"><input type="text" data-tscp-field="hex" maxlength="7" spellcheck="false" autocomplete="off"><span>HEX</span></label>
        <label class="tscp-field"><input type="text" data-tscp-field="r" maxlength="3" inputmode="numeric" spellcheck="false" autocomplete="off"><span>R</span></label>
        <label class="tscp-field"><input type="text" data-tscp-field="g" maxlength="3" inputmode="numeric" spellcheck="false" autocomplete="off"><span>G</span></label>
        <label class="tscp-field"><input type="text" data-tscp-field="b" maxlength="3" inputmode="numeric" spellcheck="false" autocomplete="off"><span>B</span></label>
      </div>
      <div class="tscp-swatches" data-tscp-presets></div>
      <div class="tscp-sep" data-tscp-recent-head hidden><b></b></div>
      <div class="tscp-swatches" data-tscp-recents hidden></div>"#
    ));
    let _ = dom::body().append_child(&panel);
    let q = |s: &str| dom::qs_in(&panel, s).expect("colour picker markup");
    let field = |k: &'static str| (k, q(&format!("[data-tscp-field=\"{k}\"]")).unchecked_into::<HtmlInputElement>());
    let e = std::rc::Rc::new(Els {
        sv: q(".tscp-sv"),
        sv_dot: q(".tscp-sv-dot"),
        hue: q(".tscp-hue"),
        hue_dot: q(".tscp-hue-dot"),
        eye: q(".tscp-eye"),
        recents: q("[data-tscp-recents]"),
        recent_head: q("[data-tscp-recent-head]"),
        fields: vec![field("hex"), field("r"), field("g"), field("b")],
        panel: panel.clone(),
    });
    let presets = q("[data-tscp-presets]");
    for h in PRESETS {
        let _ = presets.append_child(&swatch(h));
    }
    ELS.with(|x| *x.borrow_mut() = Some(e.clone()));
    wire(&e);
    e
}

fn current_hex() -> String {
    rgb_to_hex(hsv_to_rgb(HSV.with(|h| h.get())))
}

fn set_hsv(f: impl FnOnce(&mut Hsv), skip: Option<Option<&'static str>>) {
    let mut h = HSV.with(|x| x.get());
    f(&mut h);
    HSV.with(|x| x.set(h));
    commit(&current_hex(), skip);
}

fn set_hex(hex: &str, skip: Option<Option<&'static str>>) {
    let Some(v) = normalize_hex(hex) else { return };
    let n = rgb_to_hsv(hex_to_rgb(&v));
    let old = HSV.with(|x| x.get());
    HSV.with(|x| x.set(Hsv { h: if n.s == 0.0 { old.h } else { n.h }, ..n }));
    commit(&v, skip);
}

/// `skip`: None → the field being edited; Some(x) → explicit.
fn commit(hex: &str, skip: Option<Option<&'static str>>) {
    paint(skip.unwrap_or_else(|| EDITING.with(|e| e.get())));
    let Some(t) = TARGET.with(|t| t.borrow().clone()) else { return };
    if t.value() == hex {
        return;
    }
    t.set_value(hex);
    fire(&t, "input");
}

fn fire(t: &HtmlInputElement, name: &str) {
    let init = web_sys::EventInit::new();
    init.set_bubbles(true);
    if let Ok(ev) = Event::new_with_event_init_dict(name, &init) {
        let _ = t.dispatch_event(&ev);
    }
}

fn paint(skip: Option<&'static str>) {
    let Some(e) = els() else { return };
    let h = HSV.with(|x| x.get());
    let hex = current_hex();
    let rgb = hex_to_rgb(&hex);
    let st = e.panel.style();
    let _ = st.set_property("--tscp-hue", &h.h.round().to_string());
    let _ = st.set_property("--tscp-color", &hex);
    dom::set_style(&e.sv_dot, "left", &format!("{}%", h.s * 100.0));
    dom::set_style(&e.sv_dot, "top", &format!("{}%", (1.0 - h.v) * 100.0));
    dom::set_style(&e.sv_dot, "border-color", if is_light(rgb) { "rgba(15,23,42,.85)" } else { "#fff" });
    dom::set_style(&e.hue_dot, "left", &format!("{}%", h.h / 360.0 * 100.0));
    dom::set_attr(&e.hue, "aria-valuenow", &h.h.round().to_string());
    dom::set_attr(&e.sv, "aria-label", &hex.to_uppercase());
    for (k, input) in &e.fields {
        if skip == Some(*k) {
            continue;
        }
        input.set_value(&match *k {
            "hex" => hex.to_uppercase(),
            "r" => (rgb.0 as u8).to_string(),
            "g" => (rgb.1 as u8).to_string(),
            _ => (rgb.2 as u8).to_string(),
        });
    }
    for sw in dom::qsa_in(&e.panel, "[data-tscp-swatch]") {
        dom::toggle_class(&sw, "tscp-active", dom::data(&sw, "tscpSwatch").as_deref() == Some(hex.as_str()));
    }
}

fn render_recents(e: &Els) {
    let list = load_recents();
    e.recents.set_inner_html("");
    e.recent_head.set_hidden(list.is_empty());
    e.recents.set_hidden(list.is_empty());
    if let Some(b) = dom::qs_in(&e.recent_head, "b") {
        dom::set_text(&b, text("recent"));
    }
    for h in list {
        let _ = e.recents.append_child(&swatch(&h));
    }
}

fn dragify(el: &HtmlElement, on_move: std::rc::Rc<dyn Fn(f64, f64)>) {
    let el2 = el.clone();
    dom::on_el(el, "pointerdown", move |e| {
        let Some(p) = e.dyn_ref::<PointerEvent>() else { return };
        if p.button() != 0 {
            return;
        }
        let _ = el2.set_pointer_capture(p.pointer_id());
        let o = web_sys::FocusOptions::new();
        o.set_prevent_scroll(true);
        let _ = el2.focus_with_options(&o);
        on_move(p.client_x() as f64, p.client_y() as f64);
        e.prevent_default();
        let listeners: std::rc::Rc<RefCell<Vec<dom::Listener>>> = Default::default();
        let mv = on_move.clone();
        let l1 = dom::Listener::new(el2.as_ref(), "pointermove", false, move |ev| {
            if let Some(m) = ev.dyn_ref::<PointerEvent>() {
                mv(m.client_x() as f64, m.client_y() as f64);
            }
        });
        let up = {
            let (el3, ls) = (el2.clone(), listeners.clone());
            move |ev: Event| {
                if let Some(m) = ev.dyn_ref::<PointerEvent>() {
                    let _ = el3.release_pointer_capture(m.pointer_id());
                }
                let ls = ls.clone();
                dom::set_timeout(0, move || {
                    for l in ls.borrow_mut().drain(..) {
                        l.remove();
                    }
                });
            }
        };
        let l2 = dom::Listener::new(el2.as_ref(), "pointerup", false, up.clone());
        let l3 = dom::Listener::new(el2.as_ref(), "pointercancel", false, up);
        listeners.borrow_mut().extend([l1, l2, l3]);
    });
}

fn wire(e: &std::rc::Rc<Els>) {
    let sv = e.sv.clone();
    dragify(
        &e.sv,
        std::rc::Rc::new(move |x, y| {
            let r = dom::rect(&sv);
            set_hsv(
                |h| {
                    h.s = ((x - r.left()) / r.width()).clamp(0.0, 1.0);
                    h.v = 1.0 - ((y - r.top()) / r.height()).clamp(0.0, 1.0);
                },
                None,
            );
        }),
    );
    let hue = e.hue.clone();
    dragify(
        &e.hue,
        std::rc::Rc::new(move |x, _| {
            let r = dom::rect(&hue);
            set_hsv(|h| h.h = ((x - r.left()) / r.width()).clamp(0.0, 1.0) * 359.999, None);
        }),
    );
    dom::on_el(&e.sv, "keydown", |ev| {
        let Some(k) = dom::as_kb(&ev) else { return };
        let step = if k.shift_key() { 0.1 } else { 0.01 };
        match k.key().as_str() {
            "ArrowLeft" => set_hsv(|h| h.s = (h.s - step).clamp(0.0, 1.0), None),
            "ArrowRight" => set_hsv(|h| h.s = (h.s + step).clamp(0.0, 1.0), None),
            "ArrowUp" => set_hsv(|h| h.v = (h.v + step).clamp(0.0, 1.0), None),
            "ArrowDown" => set_hsv(|h| h.v = (h.v - step).clamp(0.0, 1.0), None),
            _ => return,
        }
        ev.prevent_default();
    });
    dom::on_el(&e.hue, "keydown", |ev| {
        let Some(k) = dom::as_kb(&ev) else { return };
        let step = if k.shift_key() { 10.0 } else { 1.0 };
        match k.key().as_str() {
            "ArrowLeft" | "ArrowDown" => set_hsv(|h| h.h = (h.h - step + 360.0) % 360.0, None),
            "ArrowRight" | "ArrowUp" => set_hsv(|h| h.h = (h.h + step) % 360.0, None),
            _ => return,
        }
        ev.prevent_default();
    });
    let e2 = e.clone();
    dom::on_el(&e.panel, "keydown", move |ev| {
        let k = dom::key_of(&ev);
        if k == "Tab" {
            return;
        }
        let on_area = dom::event_target_el(&ev).is_some_and(|t| e2.sv.is_same_node(Some(&t)) || e2.hue.is_same_node(Some(&t)));
        if k == "Enter" && on_area {
            ev.prevent_default();
            close(true);
        }
        ev.stop_propagation();
    });
    dom::on_el(&e.panel, "click", |ev| {
        if let Some(s) = dom::closest(&ev, "[data-tscp-swatch]") {
            set_hex(&dom::data(&s, "tscpSwatch").unwrap_or_default(), None);
        }
    });
    dom::on_el(&e.eye, "click", |_| {
        let ctor = crate::js::get(&crate::js::global(), "EyeDropper");
        let Ok(ctor) = ctor.dyn_into::<js_sys::Function>() else { return };
        dom::spawn(async move {
            let Ok(ed) = js_sys::Reflect::construct(&ctor, &js_sys::Array::new()) else { return };
            if let Ok(r) = crate::js::call_async(&ed, "open", &[]).await {
                if let Some(h) = crate::js::get_str(&r, "sRGBHex").and_then(|h| normalize_hex(&h)) {
                    set_hex(&h, None);
                }
            }
        });
    });
    for (key, input) in e.fields.clone() {
        let i1 = input.clone();
        dom::on_el(&input, "focus", move |_| {
            EDITING.with(|x| x.set(Some(key)));
            i1.select();
        });
        dom::on_el(&input, "blur", |_| {
            EDITING.with(|x| x.set(None));
            paint(None);
        });
        let i2 = input.clone();
        dom::on_el(&input, "input", move |_| {
            if key == "hex" {
                if let Some(h) = normalize_hex(&i2.value()) {
                    set_hex(&h, Some(Some("hex")));
                }
                return;
            }
            let digits: String = i2.value().chars().filter(|c| c.is_ascii_digit()).take(3).collect();
            if digits != i2.value() {
                i2.set_value(&digits);
            }
            if digits.is_empty() {
                return;
            }
            let mut rgb = hex_to_rgb(&current_hex());
            let n = digits.parse::<f64>().unwrap_or(0.0).clamp(0.0, 255.0);
            match key {
                "r" => rgb.0 = n,
                "g" => rgb.1 = n,
                _ => rgb.2 = n,
            }
            set_hex(&rgb_to_hex(rgb), Some(Some(key)));
        });
        let i3 = input.clone();
        dom::on_el(&input, "keydown", move |ev| {
            let Some(k) = dom::as_kb(&ev) else { return };
            if key != "hex" && (k.key() == "ArrowUp" || k.key() == "ArrowDown") {
                let step = if k.shift_key() { 10.0 } else { 1.0 };
                let d = if k.key() == "ArrowUp" { step } else { -step };
                let mut rgb = hex_to_rgb(&current_hex());
                match key {
                    "r" => rgb.0 = (rgb.0 + d).clamp(0.0, 255.0),
                    "g" => rgb.1 = (rgb.1 + d).clamp(0.0, 255.0),
                    _ => rgb.2 = (rgb.2 + d).clamp(0.0, 255.0),
                }
                set_hex(&rgb_to_hex(rgb), Some(None));
                i3.select();
                ev.prevent_default();
                return;
            }
            if k.key() == "Enter" {
                ev.prevent_default();
                close(true);
            }
        });
    }
}

fn place() {
    let (Some(e), Some(t)) = (els(), TARGET.with(|t| t.borrow().clone())) else { return };
    let r = dom::rect(&t);
    let (w, h) = (e.panel.offset_width() as f64, e.panel.offset_height() as f64);
    let (iw, ih) = dom::inner_size();
    let (gap, edge) = (10.0, 10.0);
    let left = r.left().clamp(edge, (iw - w - edge).max(edge));
    let mut top = r.bottom() + gap;
    let mut origin = "top left";
    if top + h > ih - edge {
        let above = r.top() - gap - h;
        if above >= edge {
            top = above;
            origin = "bottom left";
        } else {
            top = (ih - h - edge).max(edge);
        }
    }
    dom::set_style(&e.panel, "left", &format!("{}px", left.round()));
    dom::set_style(&e.panel, "top", &format!("{}px", top.round()));
    let _ = e.panel.style().set_property("--tscp-origin", origin);
}

pub fn open(input: &HtmlInputElement) {
    if TARGET.with(|t| t.borrow().as_ref() == Some(input)) {
        return;
    }
    if TARGET.with(|t| t.borrow().is_some()) {
        close(true);
    }
    CLOSE_TIMER.with(|t| t.clear());
    let e = build();
    TARGET.with(|t| *t.borrow_mut() = Some(input.clone()));
    let start = normalize_hex(&input.value()).unwrap_or_else(|| "#000000".into());
    START.with(|s| *s.borrow_mut() = start.clone());
    dom::remove_class(&e.panel, "tscp-closing");
    dom::set_attr(&e.panel, "aria-label", text("title"));
    e.panel.set_hidden(false);
    let has_eye = !crate::js::get(&crate::js::global(), "EyeDropper").is_undefined();
    e.eye.set_hidden(!has_eye);
    e.eye.set_title(text("eyedropper"));
    dom::set_attr(&e.eye, "aria-label", text("eyedropper"));
    render_recents(&e);
    HSV.with(|x| x.set(rgb_to_hsv(hex_to_rgb(&start))));
    paint(None);
    place();
    dom::add_class(input, "tscp-open");
    dom::set_attr(input, "aria-expanded", "true");
    let l1 = dom::Listener::new(dom::window().as_ref(), "resize", false, |_| place());
    let l2 = dom::Listener::new(dom::window().as_ref(), "scroll", true, |_| place());
    PLACE_LISTENERS.with(|p| *p.borrow_mut() = vec![l1, l2]);
    let o = web_sys::FocusOptions::new();
    o.set_prevent_scroll(true);
    let _ = e.sv.focus_with_options(&o);
}

pub fn close(commit_value: bool) {
    let Some(input) = TARGET.with(|t| t.borrow_mut().take()) else { return };
    let start = START.with(|s| s.borrow().clone());
    let final_value = if commit_value { normalize_hex(&input.value()).unwrap_or_else(|| start.clone()) } else { start.clone() };
    if !commit_value && input.value() != start {
        input.set_value(&start);
        fire(&input, "input");
    }
    if commit_value && final_value != start {
        push_recent(&final_value);
        fire(&input, "change");
    }
    dom::remove_class(&input, "tscp-open");
    dom::remove_attr(&input, "aria-expanded");
    for l in PLACE_LISTENERS.with(|p| std::mem::take(&mut *p.borrow_mut())) {
        l.remove();
    }
    if let Some(e) = els() {
        dom::add_class(&e.panel, "tscp-closing");
        CLOSE_TIMER.with(|t| {
            t.set(110, move || {
                if TARGET.with(|t| t.borrow().is_none()) {
                    e.panel.set_hidden(true);
                    dom::remove_class(&e.panel, "tscp-closing");
                }
            })
        });
    }
}

fn picker_input(e: &Event) -> Option<HtmlInputElement> {
    dom::closest(e, "input[type=\"color\"]").map(|i| i.unchecked_into())
}

fn eligible(i: &HtmlInputElement) -> bool {
    !i.disabled() && !i.read_only() && dom::data(i, "nativeColor").as_deref() != Some("true")
}

pub fn init() {
    let doc = dom::document();
    dom::on_capture(doc.as_ref(), "pointerdown", |e: Event| {
        if let Some(p) = els() {
            if !p.panel.hidden() && dom::event_target_el(&e).is_some_and(|t| p.panel.contains(Some(&t))) {
                return;
            }
        }
        let hit = picker_input(&e);
        if TARGET.with(|t| t.borrow().is_some()) {
            let reclick = hit.is_some() && TARGET.with(|t| t.borrow().as_ref() == hit.as_ref());
            close(true);
            // Pressing the same swatch again only closes.
            SUPPRESS_OPEN.with(|s| s.set(reclick));
            if reclick {
                return;
            }
        }
        if hit.as_ref().is_some_and(eligible) {
            e.prevent_default();
        }
    });
    dom::on_capture(doc.as_ref(), "click", |e: Event| {
        let Some(hit) = picker_input(&e).filter(eligible) else { return };
        e.prevent_default();
        if SUPPRESS_OPEN.with(|s| s.replace(false)) {
            return;
        }
        open(&hit);
    });
    dom::on_capture(doc.as_ref(), "keydown", |e: Event| {
        let k = dom::key_of(&e);
        if TARGET.with(|t| t.borrow().is_some()) && k == "Escape" {
            e.prevent_default();
            e.stop_propagation();
            close(false);
            return;
        }
        if k != "Enter" && k != " " {
            return;
        }
        let Some(a) = dom::active_element().and_then(|a| a.dyn_into::<HtmlInputElement>().ok()) else { return };
        if a.type_() != "color" || !eligible(&a) {
            return;
        }
        e.prevent_default();
        open(&a);
    });
    dom::on_el(dom::window().as_ref(), "blur", |_| {
        if TARGET.with(|t| t.borrow().is_some()) {
            close(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        assert_eq!(normalize_hex("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_hex("12345g"), None);
        for hex in ["#6366f1", "#ffffff", "#000000", "#10b981", "#ec4899"] {
            assert_eq!(rgb_to_hex(hsv_to_rgb(rgb_to_hsv(hex_to_rgb(hex)))), hex);
        }
    }
}
