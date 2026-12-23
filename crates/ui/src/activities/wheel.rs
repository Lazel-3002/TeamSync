//! Lucky wheel: item editor + presets, canvas wheel, synced spins (the
//! spinner picks the winner and every client animates to the same angle).

use crate::{dom, js, rtc};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::f64::consts::PI;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d as Ctx, HtmlCanvasElement};

const MAX_ITEMS: usize = 15;
const COLORS: [(&str, &str); 8] = [
    ("#7c3aed", "#a78bfa"),
    ("#e25771", "#fb7185"),
    ("#087f8c", "#2dd4bf"),
    ("#d58422", "#fbbf24"),
    ("#3156b8", "#60a5fa"),
    ("#b44291", "#f472b6"),
    ("#16805a", "#34d399"),
    ("#c0522b", "#fb923c"),
];
const REMOVE_SVG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="m7 7 10 10M17 7 7 17"></path></svg>"#;

#[derive(Default)]
struct Wheel {
    items: Vec<String>,
    history: Vec<String>,
    rotation: f64,
    spin_timer: i32,
    spin_id: Option<String>,
    spinning: bool,
}

thread_local! {
    static W: RefCell<Wheel> = RefCell::new(Wheel::default());
}

pub fn items() -> Vec<String> {
    W.with(|w| w.borrow().items.clone())
}

fn color_at(i: usize) -> (&'static str, &'static str) {
    COLORS[i % COLORS.len()]
}

fn normalize(items: &Value) -> Vec<String> {
    items
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    o => o.to_string(),
                })
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(32).collect::<String>())
                .filter(|s| !s.is_empty())
                .take(MAX_ITEMS)
                .collect()
        })
        .unwrap_or_default()
}

fn fit_label(ctx: &Ctx, label: &str, max: f64) -> String {
    let w = |s: &str| ctx.measure_text(s).map(|m| m.width()).unwrap_or(0.0);
    if w(label) <= max {
        return label.to_string();
    }
    let mut chars: Vec<char> = label.chars().collect();
    while chars.len() > 1 && w(&format!("{}…", chars.iter().collect::<String>())) > max {
        chars.pop();
    }
    format!("{}…", chars.iter().collect::<String>())
}

fn draw_canvas(canvas: &HtmlCanvasElement, items: &[String]) {
    let Some(ctx) = canvas.get_context("2d").ok().flatten().and_then(|c| c.dyn_into::<Ctx>().ok()) else { return };
    let size = canvas.width() as f64;
    let center = size / 2.0;
    let radius = size * 0.475;
    ctx.clear_rect(0.0, 0.0, size, size);
    ctx.save();
    ctx.begin_path();
    let _ = ctx.arc(center, center, radius + size * 0.012, 0.0, PI * 2.0);
    ctx.set_fill_style_str("#0b0911");
    ctx.set_shadow_color("rgba(0,0,0,.5)");
    ctx.set_shadow_blur(size * 0.045);
    ctx.fill();
    ctx.set_shadow_blur(0.0);

    let n = if items.is_empty() { 8 } else { items.len() };
    let slice = PI * 2.0 / n as f64;
    let offset = -PI / 2.0 - slice / 2.0;
    for i in 0..n {
        let start = offset + i as f64 * slice;
        let end = start + slice;
        let (from, to) = if items.is_empty() {
            if i % 2 == 1 { ("#211d2c", "#2b2539") } else { ("#17141f", "#211c2c") }
        } else {
            color_at(i)
        };
        let g = ctx.create_linear_gradient(center + start.cos() * radius, center + start.sin() * radius, center + end.cos() * radius, center + end.sin() * radius);
        let _ = g.add_color_stop(0.0, from);
        let _ = g.add_color_stop(1.0, to);
        ctx.begin_path();
        ctx.move_to(center, center);
        let _ = ctx.arc(center, center, radius, start, end);
        ctx.close_path();
        ctx.set_fill_style_canvas_gradient(&g);
        ctx.fill();
        ctx.set_stroke_style_str("rgba(255,255,255,.18)");
        ctx.set_line_width((size * 0.0025).max(1.0));
        ctx.stroke();
        let Some(item) = items.get(i) else { continue };
        let middle = start + slice / 2.0;
        let font = (size * 0.022).max((size * 0.036).min(size * (0.22 / n as f64)));
        ctx.save();
        let _ = ctx.translate(center, center);
        let _ = ctx.rotate(middle);
        ctx.set_font(&format!("800 {font}px Inter, system-ui, sans-serif"));
        ctx.set_fill_style_str("#fffaf2");
        ctx.set_text_align("right");
        ctx.set_text_baseline("middle");
        ctx.set_shadow_color("rgba(0,0,0,.38)");
        ctx.set_shadow_blur(font * 0.35);
        let label_w = radius * if n > 10 { 0.47 } else { 0.55 };
        let left = middle.cos() < 0.0;
        if left {
            let _ = ctx.rotate(PI);
            ctx.set_text_align("left");
        }
        let _ = ctx.fill_text(&fit_label(&ctx, item, label_w), if left { -radius * 0.86 } else { radius * 0.86 }, 0.0);
        ctx.restore();
    }
    ctx.begin_path();
    let _ = ctx.arc(center, center, radius * 0.19, 0.0, PI * 2.0);
    ctx.set_fill_style_str("#100d18");
    ctx.fill();
    ctx.set_stroke_style_str("rgba(255,255,255,.14)");
    ctx.set_line_width(size * 0.008);
    ctx.stroke();
    ctx.begin_path();
    let _ = ctx.arc(center, center, radius, 0.0, PI * 2.0);
    ctx.set_stroke_style_str("#e8b650");
    ctx.set_line_width(size * 0.012);
    ctx.stroke();
    if items.is_empty() {
        let (x, y, w, h) = (center - size * 0.17, center - size * 0.028, size * 0.34, size * 0.056);
        ctx.begin_path();
        let _ = js::call(ctx.as_ref(), "roundRect", &[x.into(), y.into(), w.into(), h.into(), (size * 0.028).min(w / 2.0).min(h / 2.0).into()]);
        ctx.set_fill_style_str("rgba(9,8,14,.76)");
        ctx.fill();
        ctx.set_fill_style_str("#8d829e");
        ctx.set_font(&format!("800 {}px Inter, system-ui, sans-serif", size * 0.021));
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        let _ = ctx.fill_text("SEÇENEK EKLE", center, center);
    }
    ctx.restore();
}

fn draw() {
    let items = items();
    for id in ["wheel-canvas", "wheel-preview-canvas"] {
        if let Some(c) = dom::by_id_as::<HtmlCanvasElement>(id) {
            draw_canvas(&c, &items);
        }
    }
}

fn render_history() {
    let h = W.with(|w| w.borrow().history.clone());
    dom::set_text_id("wheel-history-count", &h.len().to_string());
    let html = if h.is_empty() {
        r#"<p id="wheel-history-empty">İlk sonuç burada görünecek.</p>"#.to_string()
    } else {
        h.iter().enumerate().map(|(i, w)| format!(r#"<div class="wheel-history-item"><strong>{}</strong><span>{}</span></div>"#, h.len() - i, dom::esc(w))).collect()
    };
    dom::set_html_id("wheel-history-list", &html);
}

fn render_play_items() {
    let items = items();
    dom::set_text_id("wheel-play-count", &items.len().to_string());
    dom::set_html_id(
        "wheel-play-items",
        &items.iter().enumerate().map(|(i, it)| format!(r#"<div class="wheel-play-item"><i style="background:{}"></i><span>{}</span></div>"#, color_at(i).1, dom::esc(it))).collect::<String>(),
    );
}

fn update_controls() {
    let n = items().len();
    let enough = n >= 2;
    let input = dom::value("wheel-new-item");
    dom::set_text_id("wheel-item-count", &format!("{n} / {MAX_ITEMS}"));
    if let Some(r) = dom::by_id("wheel-ready") {
        let _ = r.toggle_attribute_with_force("disabled", !enough);
    }
    if let Some(a) = dom::by_id("wheel-add-item") {
        let _ = a.toggle_attribute_with_force("disabled", input.trim().is_empty() || n >= MAX_ITEMS);
    }
    dom::class_id("wheel-empty-state", "hidden", n > 0);
    dom::set_text_id("wheel-preview-status", &if n > 0 { format!("{n} seçenek hazır") } else { "Seçenek bekleniyor".into() });
    dom::set_text_id("wheel-setup-hint", &if enough { "Her şey hazır. Sonradan tekrar düzenleyebilirsin.".into() } else { format!("Başlamak için {} seçenek daha ekle.", 2 - n) });
}

fn render_items() {
    let items = items();
    dom::set_html_id(
        "wheel-items-list",
        &items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let (a, b) = color_at(i);
                format!(
                    r#"<div class="wheel-item-row"><span class="wheel-item-swatch" style="background:linear-gradient(135deg, {a}, {b})">{}</span><span class="wheel-item-name">{}</span><button class="wheel-remove-item" type="button" data-wheel-remove="{i}" aria-label="{} seçeneğini kaldır">{REMOVE_SVG}</button></div>"#,
                    i + 1,
                    dom::esc(it),
                    dom::esc(it)
                )
            })
            .collect::<String>(),
    );
    render_play_items();
    update_controls();
}

fn reset_rotation() {
    W.with(|w| w.borrow_mut().rotation = 0.0);
    if let Some(c) = dom::by_id("wheel-canvas") {
        dom::set_style(&c, "transition", "none");
        dom::set_style(&c, "transform", "rotate(0deg)");
    }
}

fn set_items(items: Vec<String>, announce: bool) {
    W.with(|w| {
        let mut w = w.borrow_mut();
        w.items = items;
        w.history.clear();
    });
    render_history();
    render_items();
    reset_rotation();
    draw();
    if announce {
        rtc::broadcast(json!({ "type": "wheel_items", "items": self::items() }));
    }
}

fn add_item() {
    let v: String = dom::value("wheel-new-item").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(32).collect();
    let mut list = items();
    if v.is_empty() || list.len() >= MAX_ITEMS {
        return;
    }
    dom::set_value("wheel-new-item", "");
    list.push(v);
    set_items(list, true);
    dom::focus_id("wheel-new-item");
}

fn live_status(text: &str, spinning: bool) {
    if let Some(s) = dom::by_id("wheel-live-status") {
        if let Some(last) = s.last_child() {
            last.set_text_content(Some(&format!(" {text}")));
        }
        dom::toggle_class(&s, "is-spinning", spinning);
    }
}

fn handle_ready() {
    if items().len() < 2 {
        return;
    }
    dom::class_id("wheel-setup", "hidden", true);
    dom::class_id("wheel-play", "hidden", false);
    render_play_items();
    draw();
    live_status("Çark hazır", false);
}

fn set_buttons_disabled(v: bool) {
    for id in ["wheel-spin-btn", "wheel-spin-again", "wheel-reset-btn"] {
        if let Some(b) = dom::by_id(id) {
            let _ = b.toggle_attribute_with_force("disabled", v);
        }
    }
}

fn cancel_spin() {
    let t = W.with(|w| {
        let mut w = w.borrow_mut();
        w.spin_id = None;
        w.spinning = false;
        std::mem::replace(&mut w.spin_timer, 0)
    });
    dom::clear_timeout(t);
    set_buttons_disabled(false);
    dom::class_id("wheel-pointer", "is-ticking", false);
}

fn hide_winner(announce: bool) {
    dom::class_id("wheel-winner-overlay", "hidden", true);
    if announce {
        rtc::broadcast(json!({ "type": "wheel_result_close" }));
    }
    dom::focus_id("wheel-spin-btn");
}

fn handle_reset() {
    cancel_spin();
    dom::class_id("wheel-play", "hidden", true);
    dom::class_id("wheel-setup", "hidden", false);
    dom::class_id("wheel-winner-overlay", "hidden", true);
    W.with(|w| w.borrow_mut().history.clear());
    render_history();
    reset_rotation();
    live_status("Çark hazır", false);
}

/// Lobiden/odadan çıkış: çark boş hâline döner.
pub fn reset() {
    handle_reset();
    set_items(Vec::new(), false);
}

fn winner_from_rotation(rot: f64) -> Option<usize> {
    let n = items().len();
    if n == 0 {
        return None;
    }
    let slice = 360.0 / n as f64;
    let norm = rot.rem_euclid(360.0);
    Some(((((360.0 - norm) % 360.0) / slice).round() as usize) % n)
}

fn show_winner(idx: Option<usize>) {
    let list = items();
    let idx = idx.map(|i| i.min(list.len().saturating_sub(1))).or_else(|| winner_from_rotation(W.with(|w| w.borrow().rotation)));
    let Some(winner) = idx.and_then(|i| list.get(i)).cloned() else { return };
    W.with(|w| {
        let mut w = w.borrow_mut();
        w.history.push(winner.clone());
        let n = w.history.len();
        if n > 6 {
            w.history.drain(0..n - 6);
        }
    });
    render_history();
    dom::set_text_id("wheel-winner-text", &winner);
    dom::class_id("wheel-winner-overlay", "hidden", false);
    live_status(&format!("Sonuç: {winner}"), false);
    dom::focus_id("wheel-winner-close");
}

fn handle_spin(p: &Value) {
    let Some(canvas) = dom::by_id("wheel-canvas") else { return };
    if items().len() < 2 {
        return;
    }
    let Some(target) = p["targetDeg"].as_f64().or_else(|| p.as_f64()).filter(|t| t.is_finite()) else { return };
    let incoming = normalize(&p["items"]);
    if incoming.len() >= 2 && incoming != items() {
        W.with(|w| w.borrow_mut().items = incoming);
        render_items();
        draw();
    }
    cancel_spin();
    dom::class_id("wheel-winner-overlay", "hidden", true);
    let duration = p["duration"].as_f64().filter(|d| *d > 0.0).unwrap_or(5200.0).clamp(80.0, 15_000.0);
    let spin_id = p["spinId"].as_str().map(str::to_string).unwrap_or_else(|| format!("legacy-{}", dom::now() as u64));
    W.with(|w| {
        let mut w = w.borrow_mut();
        w.spinning = true;
        w.spin_id = Some(spin_id.clone());
        w.rotation = target;
    });
    set_buttons_disabled(true);
    dom::class_id("wheel-pointer", "is-ticking", true);
    live_status("Çark dönüyor", true);
    dom::set_style(&canvas, "transition", &format!("transform {duration}ms cubic-bezier(.12,.72,.08,1)"));
    let c2 = canvas.clone();
    dom::raf(move || dom::set_style(&c2, "transform", &format!("rotate({target}deg)")));
    let winner = p["winnerIndex"].as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as usize);
    let timer = dom::set_timeout((duration + 100.0) as i32, move || {
        if W.with(|w| w.borrow().spin_id.as_deref() != Some(spin_id.as_str())) {
            return;
        }
        let idx = winner.or_else(|| winner_from_rotation(W.with(|w| w.borrow().rotation)));
        cancel_spin();
        show_winner(idx);
    });
    W.with(|w| w.borrow_mut().spin_timer = timer);
}

fn request_spin() {
    let (spinning, n, current) = W.with(|w| {
        let w = w.borrow();
        (w.spinning, w.items.len(), w.rotation)
    });
    if spinning || n < 2 {
        return;
    }
    let winner = (js_sys::Math::random() * n as f64).floor() as usize;
    let slice = 360.0 / n as f64;
    let norm_cur = current.rem_euclid(360.0);
    let target_norm = (-(winner as f64) * slice).rem_euclid(360.0);
    let align = (target_norm - norm_cur + 360.0) % 360.0;
    let turns = 6.0 + (js_sys::Math::random() * 3.0).floor();
    let duration = js::get_f64(&js::global(), "__wheelSpinDurationMs").filter(|d| *d > 0.0).unwrap_or(5200.0);
    let payload = json!({
        "type": "wheel_spin",
        "spinId": format!("{}-{}", dom::now() as u64, crate::util::rand_hex(6)),
        "targetDeg": current + turns * 360.0 + align,
        "winnerIndex": winner,
        "duration": duration,
        "items": items()
    });
    rtc::broadcast(payload.clone());
    handle_spin(&payload);
}

pub fn handle_message(ty: &str, d: &Value) {
    match ty {
        "wheel_items" => set_items(normalize(&d["items"]), false),
        "wheel_ready" => {
            if d["items"].is_array() {
                set_items(normalize(&d["items"]), false);
            }
            handle_ready();
        }
        "wheel_reset" => handle_reset(),
        "wheel_spin" => handle_spin(d),
        "wheel_result_close" => hide_winner(false),
        _ => {}
    }
}

pub fn init() {
    dom::on_click("wheel-add-item", |_| add_item());
    dom::on_id("wheel-new-item", "input", |_| update_controls());
    dom::on_id("wheel-new-item", "keydown", |e| {
        if dom::key_of(&e) == "Enter" {
            e.prevent_default();
            add_item();
        }
    });
    if let Some(list) = dom::by_id("wheel-items-list") {
        dom::on_el(&list, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-wheel-remove]") {
                if let Some(i) = dom::data(&b, "wheelRemove").and_then(|v| v.parse::<usize>().ok()) {
                    let mut l = items();
                    if i < l.len() {
                        l.remove(i);
                        set_items(l, true);
                    }
                }
            }
        });
    }
    for b in dom::qsa(".wheel-preset") {
        let b2 = b.clone();
        dom::on_el(&b, "click", move |_| {
            let raw: Vec<Value> = dom::data(&b2, "wheelItems").unwrap_or_default().split('|').map(|s| Value::String(s.into())).collect();
            set_items(normalize(&Value::Array(raw)), true);
            dom::focus_id("wheel-new-item");
        });
    }
    dom::on_click("wheel-ready", |_| {
        if items().len() < 2 {
            return;
        }
        handle_ready();
        rtc::broadcast(json!({ "type": "wheel_ready", "items": items() }));
    });
    dom::on_click("wheel-reset-btn", |_| {
        handle_reset();
        rtc::broadcast(json!({ "type": "wheel_reset" }));
        crate::lobbies::mark_waiting();
    });
    dom::on_click("wheel-spin-btn", |_| request_spin());
    dom::on_click("wheel-spin-again", |_| {
        hide_winner(false);
        request_spin();
    });
    dom::on_click("wheel-winner-close", |_| hide_winner(true));
    if let Some(ov) = dom::by_id("wheel-winner-overlay") {
        let o2 = ov.clone();
        dom::on_el(&ov, "click", move |e| {
            if e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()).is_some_and(|n| n.is_same_node(Some(&o2))) {
                hide_winner(true);
            }
        });
    }
    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        if dom::key_of(&e) == "Escape" && dom::by_id("wheel-winner-overlay").is_some_and(|o| !dom::has_class(&o, "hidden")) {
            hide_winner(true);
        }
    });
    set_items(Vec::new(), false);
}
