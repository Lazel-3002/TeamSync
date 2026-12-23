//! Whiteboard v2: a vector, infinite, multi-user board (port of
//! js/whiteboard.js). The board is a list of ops with ids, so undo/redo,
//! object eraser, move/rotate/scale and PNG export work on the list, late
//! joiners get the list in chunks, and duplicates merge by id. The camera is
//! local. Legacy `draw` / `wb-clear` / `wb-sync` packets are still read.
//!
//! Wire: wb2-hello, wb2-sync {seq,total,ops,paper}, wb2-add {ops},
//! wb2-remove {ids}, wb2-move {ids,dx,dy}, wb2-rotate {ids,angle,cx,cy},
//! wb2-scale {ids,factor,cx,cy}, wb2-clear, wb2-live / wb2-live-end,
//! wb2-paper {mode}, wb2-cursor {x,y}, wb2-img-begin/-part/-end.

use crate::{dom, focus, rtc, state, toast};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d as Ctx, HtmlCanvasElement, HtmlElement, HtmlImageElement};

const WORLD_W: f64 = 1920.0;
const WORLD_H: f64 = 1080.0;
const SWATCHES: [&str; 10] = ["ink", "#ef4444", "#f97316", "#f59e0b", "#22c55e", "#14b8a6", "#3b82f6", "#6366f1", "#a855f7", "#ec4899"];
const MIN_SCALE: f64 = 0.08;
const MAX_SCALE: f64 = 8.0;
const SYNC_CHUNK: usize = 60;
const LIVE_INTERVAL: f64 = 45.0;
const CURSOR_INTERVAL: f64 = 70.0;
const CURSOR_TTL: f64 = 5000.0;
const MAX_OPS: usize = 6000;
const MAX_POINTS: usize = 20000;
const STROKE_SPLIT: usize = 1500;
const MAX_TEXT: usize = 2000;
const PREVIEW_COST: usize = 4000;
const ROTATE_GAP: f64 = 26.0;
const ROTATE_R: f64 = 9.0;
const ROTATE_SNAP: f64 = PI / 12.0;
const CORNER_R: f64 = 5.0;
const MAX_IMAGE_DIM: f64 = 1200.0;
const MAX_IMAGE_BYTES: f64 = 12.0 * 1024.0 * 1024.0;
const IMG_CHUNK: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default)]
struct Box2 {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Clone, Debug, Default)]
struct Op {
    id: String,
    t: String,
    c: String,
    w: f64,
    p: Option<Vec<f64>>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    a: f64,
    s: String,
    img: String,
    ts: f64,
}

#[derive(Clone)]
enum Hist {
    Add(Vec<Op>),
    Del(Vec<Op>),
    Clear(Vec<Op>),
    Move(Vec<String>, f64, f64),
    Rot(Vec<String>, f64, f64, f64),
    Scale(Vec<String>, f64, f64, f64),
}

#[derive(Clone)]
enum Drag {
    Pan { sx: f64, sy: f64, cx: f64, cy: f64 },
    Rotate { ids: Vec<String>, cx: f64, cy: f64, start: f64, applied: f64 },
    Scale { ids: Vec<String>, cx: f64, cy: f64, start_dist: f64, applied: f64 },
    Move { last: (f64, f64), dx: f64, dy: f64, ids: Vec<String> },
    Marquee(Box2),
    Erase { last: (f64, f64) },
    Draw { anchor: (f64, f64) },
}

struct Cursor {
    el: HtmlElement,
    tag: HtmlElement,
    x: f64,
    y: f64,
    ts: f64,
}

struct ImgRec {
    src: String,
    el: HtmlImageElement,
    ready: bool,
}

struct Editor {
    el: web_sys::HtmlTextAreaElement,
    x: f64,
    y: f64,
    color: String,
    size: f64,
    armed: bool,
}

struct Board {
    ops: Vec<Op>,
    live: HashMap<String, Op>,
    cursors: HashMap<String, Cursor>,
    selection: HashSet<String>,
    erasing: HashSet<String>,
    undo: Vec<Hist>,
    redo: Vec<Hist>,
    cam: (f64, f64, f64),
    tool: String,
    color: String,
    size: f64,
    paper: String,
    grid: bool,
    version: u64,
    images: indexmap::IndexMap<String, ImgRec>,
    /// "gönderen|kimlik" → yarım kalan resim aktarımı.
    image_parts: HashMap<String, ImgPending>,
    ctx: Option<Ctx>,
    canvas: Option<HtmlCanvasElement>,
    dpr: f64,
    view: (f64, f64),
    render_queued: bool,
    inited: bool,
    draft: Option<Op>,
    drag: Option<Drag>,
    editor: Option<Editor>,
    space: bool,
    shift: bool,
    last_live: f64,
    live_sent: usize,
    last_cursor: f64,
    auto_fit: bool,
    static_canvas: Option<HtmlCanvasElement>,
    static_key: String,
    static_version: u64,
    static_cam: Option<(f64, f64, f64)>,
    static_paint_version: i64,
    static_cost: usize,
    rotation_hinted: bool,
    cam_busy: bool,
    cam_busy_timer: i32,
    grid_key: String,
    canvas_rect: Option<(f64, f64)>,
    joined: bool,
    drawing: bool,
}

impl Default for Board {
    fn default() -> Self {
        Board {
            ops: Vec::new(),
            live: HashMap::new(),
            cursors: HashMap::new(),
            selection: HashSet::new(),
            erasing: HashSet::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            cam: (0.0, 0.0, 1.0),
            tool: "pen".into(),
            color: "ink".into(),
            size: 4.0,
            paper: "light".into(),
            grid: true,
            version: 0,
            images: indexmap::IndexMap::new(),
            image_parts: HashMap::new(),
            ctx: None,
            canvas: None,
            dpr: 1.0,
            view: (0.0, 0.0),
            render_queued: false,
            inited: false,
            draft: None,
            drag: None,
            editor: None,
            space: false,
            shift: false,
            last_live: 0.0,
            live_sent: 0,
            last_cursor: 0.0,
            auto_fit: true,
            static_canvas: None,
            static_key: String::new(),
            static_version: 0,
            static_cam: None,
            static_paint_version: -1,
            static_cost: 0,
            rotation_hinted: false,
            cam_busy: false,
            cam_busy_timer: 0,
            grid_key: String::new(),
            canvas_rect: None,
            joined: false,
            drawing: false,
        }
    }
}

thread_local! {
    static W: RefCell<Board> = RefCell::new(Board::default());
}

fn w<R>(f: impl FnOnce(&mut Board) -> R) -> R {
    W.with(|b| f(&mut b.borrow_mut()))
}

fn el(id: &str) -> Option<HtmlElement> {
    dom::by_id(id)
}

fn card() -> Option<HtmlElement> {
    el("wb-card")
}

fn uid() -> String {
    format!("{}{}", crate::util::rand_hex(7), crate::util::to_base36(dom::now() as u64).chars().rev().take(4).collect::<String>())
}

fn paper_theme(paper: &str) -> (&'static str, &'static str) {
    if paper == "dark" { ("#141922", "#f1f5f9") } else { ("#ffffff", "#0f172a") }
}

fn resolve_color(c: &str, paper: &str) -> String {
    if c == "ink" { paper_theme(paper).1.into() } else { c.into() }
}

fn font_of(op: &Op) -> f64 {
    (op.w * 6.0).max(12.0)
}

fn stroke_width(op: &Op) -> f64 {
    if op.t == "image" {
        0.0
    } else {
        op.w * if op.t == "highlighter" { 4.0 } else { 1.0 }
    }
}

fn is_hex_color(c: &str) -> bool {
    c == "ink" || (c.starts_with('#') && (4..=9).contains(&c.len()) && c[1..].chars().all(|x| x.is_ascii_hexdigit()))
}

pub fn joined() -> bool {
    w(|b| b.joined)
}

pub fn is_drawing() -> bool {
    w(|b| b.drawing)
}

// ---------------------------------------------------------------- geometry

fn rotate_point(x: f64, y: f64, cx: f64, cy: f64, sin: f64, cos: f64) -> (f64, f64) {
    let (dx, dy) = (x - cx, y - cy);
    (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
}

fn pivot(op: &Op) -> (f64, f64) {
    if op.t == "text" { (op.x0, op.y0) } else { ((op.x0 + op.x1) / 2.0, (op.y0 + op.y1) / 2.0) }
}

fn measure(ctx: Option<&Ctx>, font: &str, text: &str) -> f64 {
    let Some(c) = ctx else { return text.chars().count() as f64 * 8.0 };
    c.save();
    let _ = c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    c.set_font(font);
    let wd = c.measure_text(text).map(|m| m.width()).unwrap_or(0.0);
    c.restore();
    wd
}

fn local_box(op: &Op, ctx: Option<&Ctx>) -> Box2 {
    if let Some(p) = &op.p {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for c in p.chunks(2) {
            if c.len() < 2 {
                continue;
            }
            x0 = x0.min(c[0]);
            x1 = x1.max(c[0]);
            y0 = y0.min(c[1]);
            y1 = y1.max(c[1]);
        }
        let pad = stroke_width(op) / 2.0 + 2.0;
        return Box2 { x0: x0 - pad, y0: y0 - pad, x1: x1 + pad, y1: y1 + pad };
    }
    if op.t == "text" {
        let f = font_of(op);
        let font = format!("{f}px Inter, system-ui, sans-serif");
        let lines: Vec<&str> = op.s.split('\n').collect();
        let wd = lines.iter().map(|l| measure(ctx, &font, l)).fold(0.0, f64::max);
        return Box2 { x0: op.x0 - 2.0, y0: op.y0 - 2.0, x1: op.x0 + wd + 4.0, y1: op.y0 + lines.len() as f64 * f * 1.28 + 4.0 };
    }
    let pad = if op.t == "image" { 0.0 } else { stroke_width(op) / 2.0 + if op.t == "arrow" { stroke_width(op) * 2.0 } else { 0.0 } + 2.0 };
    Box2 { x0: op.x0.min(op.x1) - pad, y0: op.y0.min(op.y1) - pad, x1: op.x0.max(op.x1) + pad, y1: op.y0.max(op.y1) + pad }
}

fn bbox(op: &Op, ctx: Option<&Ctx>) -> Box2 {
    let bb = local_box(op, ctx);
    if op.a == 0.0 {
        return bb;
    }
    let (px, py) = pivot(op);
    let (s, c) = op.a.sin_cos();
    let pts = [(bb.x0, bb.y0), (bb.x1, bb.y0), (bb.x1, bb.y1), (bb.x0, bb.y1)].map(|(x, y)| rotate_point(x, y, px, py, s, c));
    let mut r = Box2 { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY };
    for (x, y) in pts {
        r.x0 = r.x0.min(x);
        r.x1 = r.x1.max(x);
        r.y0 = r.y0.min(y);
        r.y1 = r.y1.max(y);
    }
    r
}

fn content_bounds(b: &Board) -> Box2 {
    let ctx = b.ctx.as_ref();
    let mut out: Option<Box2> = None;
    for op in &b.ops {
        let bb = bbox(op, ctx);
        out = Some(match out {
            None => bb,
            Some(o) => Box2 { x0: o.x0.min(bb.x0), y0: o.y0.min(bb.y0), x1: o.x1.max(bb.x1), y1: o.y1.max(bb.y1) },
        });
    }
    out.unwrap_or(Box2 { x0: 0.0, y0: 0.0, x1: WORLD_W, y1: WORLD_H })
}

fn dist_to_segment(px: f64, py: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0) };
    ((px - (x0 + t * dx)).powi(2) + (py - (y0 + t * dy)).powi(2)).sqrt()
}

fn hit_op(op: &Op, x: f64, y: f64, tol: f64, ctx: Option<&Ctx>) -> bool {
    let bb = bbox(op, ctx);
    if x < bb.x0 - tol || x > bb.x1 + tol || y < bb.y0 - tol || y > bb.y1 + tol {
        return false;
    }
    let (mut x, mut y) = (x, y);
    if op.a != 0.0 {
        let (px, py) = pivot(op);
        let (s, c) = (-op.a).sin_cos();
        (x, y) = rotate_point(x, y, px, py, s, c);
    }
    let t = tol + stroke_width(op) / 2.0;
    if let Some(p) = &op.p {
        if p.len() < 4 {
            return ((x - p[0]).powi(2) + (y - p[1]).powi(2)).sqrt() <= t;
        }
        return (0..p.len() - 2).step_by(2).any(|i| dist_to_segment(x, y, p[i], p[i + 1], p[i + 2], p[i + 3]) <= t);
    }
    match op.t.as_str() {
        "line" | "arrow" => dist_to_segment(x, y, op.x0, op.y0, op.x1, op.y1) <= t,
        "rect" => {
            let (l, r, tp, bt) = (op.x0.min(op.x1), op.x0.max(op.x1), op.y0.min(op.y1), op.y0.max(op.y1));
            dist_to_segment(x, y, l, tp, r, tp) <= t || dist_to_segment(x, y, r, tp, r, bt) <= t || dist_to_segment(x, y, r, bt, l, bt) <= t || dist_to_segment(x, y, l, bt, l, tp) <= t
        }
        "ellipse" => {
            let (cx, cy) = ((op.x0 + op.x1) / 2.0, (op.y0 + op.y1) / 2.0);
            let rx = ((op.x1 - op.x0).abs() / 2.0).max(0.001);
            let ry = ((op.y1 - op.y0).abs() / 2.0).max(0.001);
            let n = (((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2)).sqrt();
            (n - 1.0).abs() * rx.min(ry) <= t + 2.0
        }
        _ => {
            let lb = local_box(op, ctx);
            x >= lb.x0 - tol && x <= lb.x1 + tol && y >= lb.y0 - tol && y <= lb.y1 + tol
        }
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

fn sanitize(raw: &Value) -> Option<Op> {
    let t = raw["t"].as_str()?;
    if !["pen", "highlighter", "line", "arrow", "rect", "ellipse", "text", "image"].contains(&t) {
        return None;
    }
    let id: String = raw["id"].as_str().map(str::to_string).unwrap_or_else(uid).chars().take(24).collect();
    let c = raw["c"].as_str().filter(|c| is_hex_color(c)).unwrap_or("ink").to_string();
    let mut op = Op { id, t: t.into(), c, w: num(&raw["w"]).filter(|w| *w != 0.0).unwrap_or(4.0).clamp(1.0, 64.0), ..Default::default() };
    if t == "pen" || t == "highlighter" {
        let arr = raw["p"].as_array()?;
        if arr.len() < 2 {
            return None;
        }
        let mut p: Vec<f64> = arr.iter().take(MAX_POINTS).filter_map(num).collect();
        if p.len() < 2 {
            return None;
        }
        if p.len() % 2 == 1 {
            p.pop();
        }
        op.p = Some(p);
    } else {
        op.x0 = num(&raw["x0"])?;
        op.y0 = num(&raw["y0"])?;
        op.x1 = num(&raw["x1"])?;
        op.y1 = num(&raw["y1"])?;
        if let Some(a) = num(&raw["a"]).filter(|a| *a != 0.0) {
            op.a = a % (PI * 2.0);
        }
        if t == "text" {
            op.s = raw["s"].as_str().unwrap_or("").chars().take(MAX_TEXT).collect();
            if op.s.trim().is_empty() {
                return None;
            }
        }
        if t == "image" {
            op.img = raw["img"].as_str().unwrap_or("").chars().take(24).collect();
            if op.img.is_empty() {
                return None;
            }
            op.w = 0.0;
        }
    }
    Some(op)
}

fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

fn op_json(op: &Op) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(op.id));
    m.insert("t".into(), json!(op.t));
    m.insert("c".into(), json!(op.c));
    m.insert("w".into(), json!(op.w));
    match &op.p {
        Some(p) => {
            m.insert("p".into(), json!(p.iter().map(|n| round1(*n)).collect::<Vec<_>>()));
        }
        None => {
            for (k, v) in [("x0", op.x0), ("y0", op.y0), ("x1", op.x1), ("y1", op.y1)] {
                m.insert(k.into(), json!(round1(v)));
            }
            if op.a != 0.0 {
                m.insert("a".into(), json!((op.a * 10000.0).round() / 10000.0));
            }
            if op.t == "text" {
                m.insert("s".into(), json!(op.s));
            }
            if op.t == "image" {
                m.insert("img".into(), json!(op.img));
            }
        }
    }
    Value::Object(m)
}

fn ops_json(ops: &[Op]) -> Value {
    Value::Array(ops.iter().map(op_json).collect())
}

// ---------------------------------------------------------------- state changes

fn touch(b: &mut Board) {
    b.version += 1;
    b.static_version += 1;
}

fn add_ops(raw: &[Value]) -> usize {
    let added = w(|b| {
        let mut n = 0;
        for r in raw {
            let Some(op) = sanitize(r) else { continue };
            if b.ops.iter().any(|o| o.id == op.id) {
                continue;
            }
            if b.ops.len() >= MAX_OPS {
                break;
            }
            b.ops.push(op);
            n += 1;
        }
        if n > 0 {
            touch(b);
        }
        n
    });
    if added > 0 {
        request_render();
    }
    added
}

fn remove_ids(ids: &[String]) -> usize {
    let set: HashSet<&String> = ids.iter().collect();
    let removed = w(|b| {
        let before = b.ops.len();
        b.ops.retain(|o| !set.contains(&o.id));
        for id in ids {
            b.selection.remove(id);
        }
        let n = before - b.ops.len();
        if n > 0 {
            touch(b);
        }
        n
    });
    if removed > 0 {
        request_render();
    }
    removed
}

fn for_ids(ids: &[String], mut f: impl FnMut(&mut Op)) {
    let set: HashSet<&String> = ids.iter().collect();
    w(|b| {
        for op in b.ops.iter_mut().filter(|o| set.contains(&o.id)) {
            f(op);
        }
        touch(b);
    });
    request_render();
}

fn move_ids(ids: &[String], dx: f64, dy: f64) {
    if !dx.is_finite() || !dy.is_finite() {
        return;
    }
    for_ids(ids, |op| match &mut op.p {
        Some(p) => {
            for (i, v) in p.iter_mut().enumerate() {
                *v += if i % 2 == 0 { dx } else { dy };
            }
        }
        None => {
            op.x0 += dx;
            op.y0 += dy;
            op.x1 += dx;
            op.y1 += dy;
        }
    });
}

fn rotate_ids(ids: &[String], angle: f64, cx: f64, cy: f64) {
    if !angle.is_finite() || !cx.is_finite() || !cy.is_finite() || angle == 0.0 {
        return;
    }
    let (s, c) = angle.sin_cos();
    for_ids(ids, |op| {
        if let Some(p) = &mut op.p {
            for i in (0..p.len().saturating_sub(1)).step_by(2) {
                let (x, y) = rotate_point(p[i], p[i + 1], cx, cy, s, c);
                p[i] = x;
                p[i + 1] = y;
            }
        } else if op.t == "line" || op.t == "arrow" {
            (op.x0, op.y0) = rotate_point(op.x0, op.y0, cx, cy, s, c);
            (op.x1, op.y1) = rotate_point(op.x1, op.y1, cx, cy, s, c);
        } else {
            let (px, py) = pivot(op);
            let (rx, ry) = rotate_point(px, py, cx, cy, s, c);
            let (dx, dy) = (rx - px, ry - py);
            op.x0 += dx;
            op.y0 += dy;
            op.x1 += dx;
            op.y1 += dy;
            op.a += angle;
        }
    });
}

/// Uniform scaling only: a non-uniform scale of a rotated box would shear.
fn scale_ids(ids: &[String], factor: f64, cx: f64, cy: f64) {
    if !factor.is_finite() || factor <= 0.0 || factor == 1.0 || !cx.is_finite() || !cy.is_finite() {
        return;
    }
    for_ids(ids, |op| {
        match &mut op.p {
            Some(p) => {
                for (i, v) in p.iter_mut().enumerate() {
                    let o = if i % 2 == 0 { cx } else { cy };
                    *v = o + (*v - o) * factor;
                }
            }
            None => {
                op.x0 = cx + (op.x0 - cx) * factor;
                op.y0 = cy + (op.y0 - cy) * factor;
                op.x1 = cx + (op.x1 - cx) * factor;
                op.y1 = cy + (op.y1 - cy) * factor;
            }
        }
        if op.t != "image" {
            op.w = (op.w * factor).clamp(0.5, 400.0);
        }
    });
}

fn clear_local() {
    w(|b| {
        b.ops.clear();
        b.selection.clear();
        b.erasing.clear();
        b.live.clear();
        touch(b);
    });
    request_render();
}

fn update_history_buttons() {
    let (u, r) = w(|b| (b.undo.is_empty(), b.redo.is_empty()));
    if let Some(x) = el("wb-undo") {
        let _ = x.toggle_attribute_with_force("disabled", u);
    }
    if let Some(x) = el("wb-redo") {
        let _ = x.toggle_attribute_with_force("disabled", r);
    }
}

fn push_undo(h: Hist) {
    w(|b| {
        b.undo.push(h);
        if b.undo.len() > 100 {
            b.undo.remove(0);
        }
        b.redo.clear();
    });
    update_history_buttons();
}

fn commit_ops(ops: Vec<Op>) {
    if ops.is_empty() {
        return;
    }
    let j = ops_json(&ops);
    add_ops(j.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
    rtc::broadcast(json!({ "type": "wb2-add", "ops": j }));
    push_undo(Hist::Add(ops));
}

fn erase_ids(ids: Vec<String>) {
    let ops: Vec<Op> = w(|b| b.ops.iter().filter(|o| ids.contains(&o.id)).cloned().collect());
    if ops.is_empty() {
        return;
    }
    remove_ids(&ids);
    rtc::broadcast(json!({ "type": "wb2-remove", "ids": ids }));
    push_undo(Hist::Del(ops));
}

fn apply_hist(h: &Hist, forward: bool) {
    let sign = if forward { 1.0 } else { -1.0 };
    match h {
        Hist::Add(ops) if forward => {
            let j = ops_json(ops);
            add_ops(j.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
            rtc::broadcast(json!({ "type": "wb2-add", "ops": j }));
        }
        Hist::Del(ops) if !forward => {
            let j = ops_json(ops);
            add_ops(j.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
            rtc::broadcast(json!({ "type": "wb2-add", "ops": j }));
        }
        Hist::Clear(ops) if !forward => {
            let j = ops_json(ops);
            add_ops(j.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
            rtc::broadcast(json!({ "type": "wb2-add", "ops": j }));
        }
        Hist::Add(ops) | Hist::Del(ops) => {
            let ids: Vec<String> = ops.iter().map(|o| o.id.clone()).collect();
            remove_ids(&ids);
            rtc::broadcast(json!({ "type": "wb2-remove", "ids": ids }));
        }
        Hist::Clear(_) => {
            clear_local();
            rtc::broadcast(json!({ "type": "wb2-clear" }));
        }
        Hist::Move(ids, dx, dy) => {
            move_ids(ids, dx * sign, dy * sign);
            rtc::broadcast(json!({ "type": "wb2-move", "ids": ids, "dx": dx * sign, "dy": dy * sign }));
        }
        Hist::Rot(ids, a, cx, cy) => {
            rotate_ids(ids, a * sign, *cx, *cy);
            rtc::broadcast(json!({ "type": "wb2-rotate", "ids": ids, "angle": a * sign, "cx": cx, "cy": cy }));
        }
        Hist::Scale(ids, f, cx, cy) => {
            let f = if forward { *f } else { 1.0 / f };
            scale_ids(ids, f, *cx, *cy);
            rtc::broadcast(json!({ "type": "wb2-scale", "ids": ids, "factor": f, "cx": cx, "cy": cy }));
        }
    }
}

fn undo() {
    let Some(h) = w(|b| b.undo.pop()) else { return };
    apply_hist(&h, false);
    w(|b| b.redo.push(h));
    update_history_buttons();
}

fn redo() {
    let Some(h) = w(|b| b.redo.pop()) else { return };
    apply_hist(&h, true);
    w(|b| b.undo.push(h));
    update_history_buttons();
}

fn clear_all() {
    let ops = w(|b| b.ops.clone());
    if ops.is_empty() {
        rtc::broadcast(json!({ "type": "wb2-clear" }));
        return;
    }
    clear_local();
    rtc::broadcast(json!({ "type": "wb2-clear" }));
    push_undo(Hist::Clear(ops));
    toast::info("Tahta temizlendi — Ctrl+Z ile geri alabilirsin");
}

fn set_paper(mode: &str, share: bool) {
    let p = if mode == "dark" { "dark" } else { "light" };
    w(|b| {
        b.paper = p.into();
        b.static_version += 1;
    });
    if let Some(c) = card() {
        dom::set_attr(&c, "data-paper", p);
    }
    if share {
        rtc::broadcast(json!({ "type": "wb2-paper", "mode": p }));
    }
    request_render();
}

// ---------------------------------------------------------------- tools

fn set_tool(tool: &str) {
    w(|b| {
        b.tool = tool.into();
        if tool != "select" {
            b.selection.clear();
        }
    });
    for btn in dom::qsa("#wb-rail [data-tool]") {
        let on = dom::data(&btn, "tool").as_deref() == Some(tool);
        dom::toggle_class(&btn, "active", on);
        dom::set_attr(&btn, "aria-pressed", if on { "true" } else { "false" });
    }
    if let Some(c) = el("wb-canvas") {
        dom::set_attr(
            &c,
            "data-cursor",
            match tool {
                "hand" => "grab",
                "select" => "default",
                "text" => "text",
                "eraser" => "eraser",
                _ => "draw",
            },
        );
    }
    if tool == "select" || tool == "hand" {
        close_style();
    }
    request_render();
}

fn set_color(color: &str) {
    let paper = w(|b| {
        b.color = color.into();
        if let Some(e) = &mut b.editor {
            e.color = color.into();
        }
        b.paper.clone()
    });
    if let Some(d) = el("wb-color-dot") {
        dom::set_style(&d, "background", &resolve_color(color, &paper));
    }
    if color != "ink" {
        if let Some(i) = dom::input("wb-color") {
            if i.value() != color {
                i.set_value(color);
            }
        }
    }
    for sw in dom::qsa("#wb-swatches .wb-swatch") {
        dom::toggle_class(&sw, "active", dom::data(&sw, "color").as_deref() == Some(color));
    }
    sync_editor();
}

fn set_size(size: f64) {
    let s = if size.is_finite() && size > 0.0 { size } else { 4.0 }.clamp(1.0, 32.0);
    w(|b| b.size = s);
    if let Some(i) = dom::input("wb-size") {
        if i.value().parse::<f64>().ok() != Some(s) {
            i.set_value(&s.to_string());
        }
    }
    if let Some(d) = el("wb-size-dot") {
        let px = s.clamp(2.0, 26.0);
        dom::set_style(&d, "width", &format!("{px}px"));
        dom::set_style(&d, "height", &format!("{px}px"));
    }
    dom::set_text_id("wb-size-value", &s.to_string());
}

fn open_style() {
    dom::class_id("wb-style", "hidden", false);
    dom::class_id("wb-style-btn", "active", true);
}

fn close_style() {
    dom::class_id("wb-style", "hidden", true);
    dom::class_id("wb-style-btn", "active", false);
}

// ---------------------------------------------------------------- camera & rendering

fn screen_to_world(b: &Board, px: f64, py: f64) -> (f64, f64) {
    (b.cam.0 + px / b.cam.2, b.cam.1 + py / b.cam.2)
}

fn world_to_screen(b: &Board, x: f64, y: f64) -> (f64, f64) {
    ((x - b.cam.0) * b.cam.2, (y - b.cam.1) * b.cam.2)
}

fn fit_camera(b: &mut Board, padding: f64) {
    let bb = content_bounds(b);
    let (vw, vh) = b.view;
    let wd = (bb.x1 - bb.x0 + padding * 2.0).max(1.0);
    let ht = (bb.y1 - bb.y0 + padding * 2.0).max(1.0);
    let scale = (vw / wd).min(vh / ht).clamp(MIN_SCALE, MAX_SCALE);
    b.cam = ((bb.x0 + bb.x1) / 2.0 - vw / (2.0 * scale), (bb.y0 + bb.y1) / 2.0 - vh / (2.0 * scale), scale);
}

fn update_zoom_label() {
    let text = format!("{}%", (w(|b| b.cam.2) * 100.0).round());
    if let Some(z) = el("wb-zoom-level") {
        if dom::text_of(&z) != text {
            dom::set_text(&z, &text);
        }
    }
}

fn mark_cam_busy() {
    let old = w(|b| {
        b.cam_busy = true;
        b.cam_busy_timer
    });
    dom::clear_timeout(old);
    let t = dom::set_timeout(130, || {
        w(|b| b.cam_busy = false);
        request_render();
    });
    w(|b| b.cam_busy_timer = t);
}

fn zoom_at(px: f64, py: f64, factor: f64) {
    w(|b| {
        let before = screen_to_world(b, px, py);
        b.cam.2 = (b.cam.2 * factor).clamp(MIN_SCALE, MAX_SCALE);
        let after = screen_to_world(b, px, py);
        b.cam.0 += before.0 - after.0;
        b.cam.1 += before.1 - after.1;
        b.auto_fit = false;
    });
    mark_cam_busy();
    update_zoom_label();
    request_render();
}

fn reset_zoom() {
    w(|b| {
        let c = screen_to_world(b, b.view.0 / 2.0, b.view.1 / 2.0);
        b.cam = (c.0 - b.view.0 / 2.0, c.1 - b.view.1 / 2.0, 1.0);
    });
    update_zoom_label();
    request_render();
}

pub fn request_render() {
    if w(|b| std::mem::replace(&mut b.render_queued, true)) {
        return;
    }
    dom::raf(render);
}

fn accent(alpha: f64) -> String {
    let mut rgb = [99.0, 102.0, 241.0];
    if let Some(p) = dom::qs("#wb-card .wb-accent-probe") {
        let c = dom::computed_style(&p, "color");
        let nums: Vec<f64> = c.split(|ch: char| !(ch.is_ascii_digit() || ch == '.')).filter_map(|s| s.parse().ok()).collect();
        if nums.len() >= 3 {
            rgb = [nums[0], nums[1], nums[2]];
        }
    }
    format!("rgba({}, {}, {}, {alpha})", rgb[0], rgb[1], rgb[2])
}

fn stroke_path(c: &Ctx, p: &[f64], width: f64) {
    if p.len() < 4 {
        c.begin_path();
        let _ = c.arc(p[0], p[1], (width / 2.0).max(0.4), 0.0, PI * 2.0);
        c.fill();
        return;
    }
    c.begin_path();
    c.move_to(p[0], p[1]);
    let mut i = 2;
    while i + 3 < p.len() {
        c.quadratic_curve_to(p[i], p[i + 1], (p[i] + p[i + 2]) / 2.0, (p[i + 1] + p[i + 3]) / 2.0);
        i += 2;
    }
    c.line_to(p[p.len() - 2], p[p.len() - 1]);
    c.stroke();
}

fn draw_arrow(c: &Ctx, op: &Op) {
    let head = (op.w * 3.4).max(9.0);
    let ang = (op.y1 - op.y0).atan2(op.x1 - op.x0);
    let len = (op.x1 - op.x0).hypot(op.y1 - op.y0);
    let body = (len - head * 0.8).max(0.0);
    c.begin_path();
    c.move_to(op.x0, op.y0);
    c.line_to(op.x0 + ang.cos() * body, op.y0 + ang.sin() * body);
    c.stroke();
    c.begin_path();
    c.move_to(op.x1, op.y1);
    c.line_to(op.x1 - (ang - 0.42).cos() * head, op.y1 - (ang - 0.42).sin() * head);
    c.line_to(op.x1 - (ang + 0.42).cos() * head, op.y1 - (ang + 0.42).sin() * head);
    c.close_path();
    c.fill();
}

fn draw_op(c: &Ctx, op: &Op, alpha: f64, paper: &str, images: &indexmap::IndexMap<String, ImgRec>) {
    let color = resolve_color(&op.c, paper);
    c.save();
    c.set_global_alpha(alpha * if op.t == "highlighter" { 0.34 } else { 1.0 });
    if op.t == "highlighter" {
        let _ = c.set_global_composite_operation(if paper == "dark" { "screen" } else { "multiply" });
    }
    c.set_stroke_style_str(&color);
    c.set_fill_style_str(&color);
    c.set_line_width(stroke_width(op));
    c.set_line_cap("round");
    c.set_line_join("round");
    if op.a != 0.0 {
        let (px, py) = pivot(op);
        let _ = c.translate(px, py);
        let _ = c.rotate(op.a);
        let _ = c.translate(-px, -py);
    }
    match op.t.as_str() {
        "pen" | "highlighter" => {
            if let Some(p) = op.p.as_ref().filter(|p| p.len() >= 2) {
                stroke_path(c, p, stroke_width(op));
            }
        }
        "line" => {
            c.begin_path();
            c.move_to(op.x0, op.y0);
            c.line_to(op.x1, op.y1);
            c.stroke();
        }
        "arrow" => draw_arrow(c, op),
        "rect" => {
            let (x, y, wd, ht) = (op.x0.min(op.x1), op.y0.min(op.y1), (op.x1 - op.x0).abs(), (op.y1 - op.y0).abs());
            let r = 10f64.min(wd / 4.0).min(ht / 4.0);
            c.begin_path();
            if r > 0.5 {
                let _ = crate::js::call(c.as_ref(), "roundRect", &[x.into(), y.into(), wd.into(), ht.into(), r.into()]);
            } else {
                c.rect(x, y, wd, ht);
            }
            c.stroke();
        }
        "ellipse" => {
            c.begin_path();
            let _ = c.ellipse((op.x0 + op.x1) / 2.0, (op.y0 + op.y1) / 2.0, (op.x1 - op.x0).abs() / 2.0, (op.y1 - op.y0).abs() / 2.0, 0.0, 0.0, PI * 2.0);
            c.stroke();
        }
        "text" => {
            let f = font_of(op);
            c.set_font(&format!("{f}px Inter, system-ui, sans-serif"));
            c.set_text_baseline("top");
            for (i, line) in op.s.split('\n').enumerate() {
                let _ = c.fill_text(line, op.x0, op.y0 + i as f64 * f * 1.28);
            }
        }
        "image" => {
            let bb = local_box(op, None);
            let (wd, ht) = (bb.x1 - bb.x0, bb.y1 - bb.y0);
            match images.get(&op.img).filter(|r| r.ready) {
                Some(rec) => {
                    let _ = c.draw_image_with_html_image_element_and_dw_and_dh(&rec.el, bb.x0, bb.y0, wd, ht);
                }
                None => {
                    // Placeholder until the image data arrives.
                    c.set_global_alpha(alpha * 0.5);
                    c.set_stroke_style_str(&resolve_color("ink", paper));
                    c.set_line_width(wd.max(ht) / 120.0);
                    let dash = js_sys::Array::of2(&(wd.max(ht) / 30.0).into(), &(wd.max(ht) / 40.0).into());
                    let _ = c.set_line_dash(&dash);
                    c.stroke_rect(bb.x0, bb.y0, wd, ht);
                    let _ = c.set_line_dash(&js_sys::Array::new());
                }
            }
        }
        _ => {}
    }
    c.restore();
}

/// The dot grid is the stage's CSS background (no per-frame canvas cost).
fn sync_grid(b: &mut Board) {
    let Some(stage) = dom::qs("#wb-card .wb-stage") else { return };
    let scale = b.cam.2;
    let mut step = 40.0;
    while step * scale < 16.0 {
        step *= 2.0;
    }
    while step * scale > 96.0 {
        step /= 2.0;
    }
    let gap = step * scale;
    let ox = -(b.cam.0.rem_euclid(step)) * scale - gap / 2.0;
    let oy = -(b.cam.1.rem_euclid(step)) * scale - gap / 2.0;
    let key = format!("{}|{gap:.2}|{ox:.1}|{oy:.1}", b.grid);
    if key == b.grid_key {
        return;
    }
    b.grid_key = key;
    if let Some(c) = card() {
        dom::set_attr(&c, "data-grid", if b.grid { "on" } else { "off" });
    }
    dom::set_style(&stage, "background-size", &format!("{gap}px {gap}px"));
    dom::set_style(&stage, "background-position", &format!("{ox}px {oy}px"));
}

fn view_rect(b: &Board) -> Box2 {
    Box2 { x0: b.cam.0, y0: b.cam.1, x1: b.cam.0 + b.view.0 / b.cam.2, y1: b.cam.1 + b.view.1 / b.cam.2 }
}

fn overlaps(a: &Box2, v: &Box2) -> bool {
    !(a.x1 < v.x0 || a.x0 > v.x1 || a.y1 < v.y0 || a.y0 > v.y1)
}

fn paint_static(b: &mut Board) {
    let Some(canvas) = b.canvas.clone() else { return };
    let cam = b.cam;
    let key = format!("{}|{:.2}|{:.2}|{:.4}|{}|{}|{}", b.static_version, cam.0, cam.1, cam.2, canvas.width(), canvas.height(), b.paper);
    if key == b.static_key && b.static_canvas.is_some() {
        return;
    }
    let sc = b.static_canvas.get_or_insert_with(|| dom::create("canvas").unchecked_into()).clone();
    if sc.width() != canvas.width() || sc.height() != canvas.height() {
        sc.set_width(canvas.width());
        sc.set_height(canvas.height());
    }
    let Some(c) = sc.get_context("2d").ok().flatten().and_then(|x| x.dyn_into::<Ctx>().ok()) else { return };
    let _ = c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    c.clear_rect(0.0, 0.0, sc.width() as f64, sc.height() as f64);
    let d = b.dpr;
    let _ = c.set_transform(d * cam.2, 0.0, 0.0, d * cam.2, -cam.0 * cam.2 * d, -cam.1 * cam.2 * d);
    let view = view_rect(b);
    let mut cost = 0;
    let ctx = b.ctx.clone();
    for op in &b.ops {
        if !overlaps(&bbox(op, ctx.as_ref()), &view) {
            continue;
        }
        draw_op(&c, op, if b.erasing.contains(&op.id) { 0.2 } else { 1.0 }, &b.paper, &b.images);
        cost += op.p.as_ref().map(|p| p.len() / 2).unwrap_or(4);
    }
    b.static_cost = cost;
    b.static_key = key;
    b.static_cam = Some(cam);
    b.static_paint_version = b.static_version as i64;
}

fn draw_static(b: &mut Board, ctx: &Ctx) {
    let cam = b.cam;
    let Some(canvas) = b.canvas.clone() else { return };
    // While the camera moves, a costly board is shown as the shifted cache;
    // the sharp frame comes 130 ms after movement stops.
    if let (true, Some(sc), Some(scam)) = (b.cam_busy, b.static_canvas.clone(), b.static_cam) {
        if b.static_paint_version == b.static_version as i64 && sc.width() == canvas.width() && sc.height() == canvas.height() && b.static_cost > PREVIEW_COST {
            let k = cam.2 / scam.2;
            let _ = ctx.set_transform(k, 0.0, 0.0, k, (scam.0 - cam.0) * cam.2 * b.dpr, (scam.1 - cam.1) * cam.2 * b.dpr);
            let _ = ctx.draw_image_with_html_canvas_element(&sc, 0.0, 0.0);
            return;
        }
    }
    paint_static(b);
    let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    if let Some(sc) = &b.static_canvas {
        let _ = ctx.draw_image_with_html_canvas_element(sc, 0.0, 0.0);
    }
}

fn selection_bounds(b: &Board) -> Option<Box2> {
    let ctx = b.ctx.as_ref();
    let mut out: Option<Box2> = None;
    for op in b.ops.iter().filter(|o| b.selection.contains(&o.id)) {
        let bb = bbox(op, ctx);
        out = Some(match out {
            None => bb,
            Some(o) => Box2 { x0: o.x0.min(bb.x0), y0: o.y0.min(bb.y0), x1: o.x1.max(bb.x1), y1: o.y1.max(bb.y1) },
        });
    }
    out
}

/// (x, y, anchor_y) of the rotate handle in screen pixels.
fn rotate_handle(b: &Board) -> Option<(f64, f64, f64)> {
    let bb = selection_bounds(b)?;
    let top = world_to_screen(b, (bb.x0 + bb.x1) / 2.0, bb.y0);
    Some((top.0, top.1 - ROTATE_GAP, top.1))
}

/// Corner handles (screen) and the opposite corner (world) that stays fixed.
fn corner_handles(b: &Board) -> Option<Vec<(f64, f64, f64, f64, &'static str)>> {
    let bb = selection_bounds(b)?;
    let a = world_to_screen(b, bb.x0, bb.y0);
    let c = world_to_screen(b, bb.x1, bb.y1);
    let pad = 6.0;
    let (l, t, r, bt) = (a.0 - pad, a.1 - pad, c.0 + pad, c.1 + pad);
    Some(vec![(l, t, bb.x1, bb.y1, "nwse"), (r, t, bb.x0, bb.y1, "nesw"), (r, bt, bb.x0, bb.y0, "nwse"), (l, bt, bb.x1, bb.y0, "nesw")])
}

fn draw_selection(b: &Board, ctx: &Ctx) {
    let Some(bb) = selection_bounds(b) else { return };
    let acc = accent(1.0);
    let bg = paper_theme(&b.paper).0;
    let a = world_to_screen(b, bb.x0, bb.y0);
    let c = world_to_screen(b, bb.x1, bb.y1);
    let pad = 6.0;
    ctx.save();
    ctx.set_stroke_style_str(&acc);
    ctx.set_line_width(1.5);
    let _ = ctx.set_line_dash(&js_sys::Array::of2(&6.into(), &4.into()));
    ctx.stroke_rect(a.0 - pad, a.1 - pad, c.0 - a.0 + pad * 2.0, c.1 - a.1 + pad * 2.0);
    let _ = ctx.set_line_dash(&js_sys::Array::new());
    for (x, y, ..) in corner_handles(b).unwrap_or_default() {
        ctx.begin_path();
        ctx.rect(x - CORNER_R, y - CORNER_R, CORNER_R * 2.0, CORNER_R * 2.0);
        ctx.set_fill_style_str(bg);
        ctx.fill();
        ctx.stroke();
    }
    if let Some((hx, hy, ay)) = rotate_handle(b) {
        ctx.begin_path();
        ctx.move_to(hx, ay - pad);
        ctx.line_to(hx, hy);
        ctx.stroke();
        ctx.begin_path();
        let _ = ctx.arc(hx, hy, ROTATE_R, 0.0, PI * 2.0);
        ctx.set_fill_style_str(bg);
        ctx.fill();
        ctx.stroke();
        ctx.begin_path();
        let _ = ctx.arc(hx, hy, ROTATE_R - 3.5, -PI * 0.75, PI * 0.6);
        ctx.stroke();
    }
    ctx.restore();
}

fn is_focused_card() -> bool {
    focus::focused().is_some_and(|f| f.id() == "wb-card")
}

fn render() {
    let focused = is_focused_card();
    W.with(|cell| {
        let mut bref = cell.borrow_mut();
        let b = &mut *bref;
        b.render_queued = false;
        let Some(ctx) = b.ctx.clone() else { return };
        if b.view.0 == 0.0 || b.view.1 == 0.0 {
            return;
        }
        if b.auto_fit && !focused {
            fit_camera(b, 60.0);
        }
        sync_grid(b);
        let Some(canvas) = b.canvas.clone() else { return };
        let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
        draw_static(b, &ctx);
        let (cam, d) = (b.cam, b.dpr);
        let _ = ctx.set_transform(d * cam.2, 0.0, 0.0, d * cam.2, -cam.0 * cam.2 * d, -cam.1 * cam.2 * d);
        for op in b.live.values() {
            draw_op(&ctx, op, 0.95, &b.paper, &b.images);
        }
        if let Some(dr) = &b.draft {
            draw_op(&ctx, dr, 1.0, &b.paper, &b.images);
        }
        let _ = ctx.set_transform(d, 0.0, 0.0, d, 0.0, 0.0);
        draw_selection(b, &ctx);
        if let Some(Drag::Marquee(m)) = &b.drag {
            let a = world_to_screen(b, m.x0, m.y0);
            let c = world_to_screen(b, m.x1, m.y1);
            ctx.save();
            ctx.set_fill_style_str(&accent(0.12));
            ctx.set_stroke_style_str(&accent(1.0));
            ctx.set_line_width(1.0);
            ctx.fill_rect(a.0.min(c.0), a.1.min(c.1), (c.0 - a.0).abs(), (c.1 - a.1).abs());
            ctx.stroke_rect(a.0.min(c.0), a.1.min(c.1), (c.0 - a.0).abs(), (c.1 - a.1).abs());
            ctx.restore();
        }
        for cur in b.cursors.values() {
            let p = world_to_screen(b, cur.x, cur.y);
            let off = p.0 < -40.0 || p.1 < -40.0 || p.0 > b.view.0 + 40.0 || p.1 > b.view.1 + 40.0;
            dom::set_style(&cur.el, "transform", &format!("translate({}px, {}px)", p.0, p.1));
            dom::set_style(&cur.el, "opacity", if off { "0" } else { "1" });
        }
    });
    if w(|b| b.auto_fit) && !focused {
        update_zoom_label();
    }
    sync_editor();
}

// ---------------------------------------------------------------- images

fn store_image(id: &str, src: &str) {
    if id.is_empty() || !src.starts_with("data:image/") || w(|b| b.images.contains_key(id)) {
        return;
    }
    let Ok(img) = HtmlImageElement::new() else { return };
    let id2 = id.to_string();
    dom::on_el(&img, "load", move |_| {
        w(|b| {
            if let Some(r) = b.images.get_mut(&id2) {
                r.ready = true;
            }
            b.static_version += 1;
        });
        request_render();
    });
    img.set_src(src);
    w(|b| {
        b.images.insert(id.into(), ImgRec { src: src.into(), el: img, ready: false });
        if b.images.len() > 80 {
            if let Some(k) = b.images.keys().next().cloned().filter(|k| k != id) {
                b.images.shift_remove(&k);
            }
        }
    });
}

fn send_image_data(id: &str, target: Option<&str>) {
    let Some(src) = w(|b| b.images.get(id).map(|r| r.src.clone())) else { return };
    let send = |m: Value| match target {
        Some(t) => rtc::broadcast_to(t, m),
        None => rtc::broadcast(m),
    };
    let chars: Vec<char> = src.chars().collect();
    let total = chars.len().div_ceil(IMG_CHUNK);
    send(json!({ "type": "wb2-img-begin", "id": id, "total": total }));
    for (i, chunk) in chars.chunks(IMG_CHUNK).enumerate() {
        send(json!({ "type": "wb2-img-part", "id": id, "seq": i, "data": chunk.iter().collect::<String>() }));
    }
    send(json!({ "type": "wb2-img-end", "id": id }));
}

struct ImgPending {
    parts: Vec<Option<String>>,
    at: f64,
    from: String,
}

/// Yarım kalan aktarımlar: gönderen başına en fazla 4, en fazla 60 sn.
const IMG_PENDING_PER_PEER: usize = 4;
const IMG_PENDING_TTL: f64 = 60_000.0;

fn receive_image_part(peer: &str, msg: &Value) {
    let id: String = msg["id"].as_str().unwrap_or("").chars().take(24).collect();
    if id.is_empty() {
        return;
    }
    // Başka bir eş süren aktarımın parçalarını ezemesin.
    let key = format!("{peer}|{id}");
    match msg["type"].as_str() {
        Some("wb2-img-begin") => {
            let Some(total) = num(&msg["total"]).filter(|t| t.fract() == 0.0 && (1.0..=400.0).contains(t)) else { return };
            let now = dom::now();
            w(|b| {
                b.image_parts.retain(|_, p| now - p.at <= IMG_PENDING_TTL);
                let mine = b.image_parts.values().filter(|p| p.from == peer).count();
                if mine < IMG_PENDING_PER_PEER || b.image_parts.contains_key(&key) {
                    b.image_parts.insert(key, ImgPending { parts: vec![None; total as usize], at: now, from: peer.into() });
                }
            });
        }
        Some("wb2-img-part") => {
            let (Some(seq), Some(data)) = (num(&msg["seq"]).filter(|s| s.fract() == 0.0 && *s >= 0.0), msg["data"].as_str().filter(|d| d.len() <= IMG_CHUNK * 4)) else { return };
            w(|b| {
                if let Some(p) = b.image_parts.get_mut(&key) {
                    if let Some(slot) = p.parts.get_mut(seq as usize) {
                        *slot = Some(data.into());
                    }
                }
            });
        }
        _ => {
            let Some(ImgPending { parts, .. }) = w(|b| b.image_parts.remove(&key)) else { return };
            if parts.iter().any(Option::is_none) {
                return;
            }
            store_image(&id, &parts.into_iter().flatten().collect::<String>());
        }
    }
}

async fn normalize_image(file: web_sys::File) -> Result<(String, f64, f64), &'static str> {
    if !file.type_().starts_with("image/") {
        return Err("decode");
    }
    if file.size() > MAX_IMAGE_BYTES {
        return Err("too-big");
    }
    let url = crate::util::object_url(&file);
    let img = HtmlImageElement::new().map_err(|_| "decode")?;
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    for (ev, ok) in [("load", true), ("error", false)] {
        let tx = tx.clone();
        dom::on_el(&img, ev, move |_| {
            if let Some(f) = tx.borrow_mut().take() {
                f(ok)
            }
        });
    }
    img.set_src(&url);
    let ok = rx.await.unwrap_or(false);
    crate::util::revoke_url(&url);
    if !ok {
        return Err("decode");
    }
    let (nw, nh) = (img.natural_width() as f64, img.natural_height() as f64);
    let k = (MAX_IMAGE_DIM / nw.max(nh)).min(1.0);
    let (wd, ht) = ((nw * k).round().max(1.0), (nh * k).round().max(1.0));
    let cv: HtmlCanvasElement = dom::create("canvas").unchecked_into();
    cv.set_width(wd as u32);
    cv.set_height(ht as u32);
    let c = cv.get_context("2d").ok().flatten().and_then(|x| x.dyn_into::<Ctx>().ok()).ok_or("decode")?;
    let _ = c.draw_image_with_html_image_element_and_dw_and_dh(&img, 0.0, 0.0, wd, ht);
    let mut src = cv.to_data_url_with_type_and_encoder_options("image/webp", &0.85.into()).map_err(|_| "decode")?;
    if src.len() > 1_400_000 {
        src = cv.to_data_url_with_type_and_encoder_options("image/webp", &0.6.into()).map_err(|_| "decode")?;
    }
    Ok((src, wd, ht))
}

async fn insert_image_file(file: web_sys::File) {
    let (src, iw, ih) = match normalize_image(file).await {
        Ok(v) => v,
        Err(e) => {
            toast::danger(if e == "too-big" { "Fotoğraf çok büyük" } else { "Fotoğraf yüklenemedi" });
            return;
        }
    };
    let img_id = uid();
    store_image(&img_id, &src);
    let op = w(|b| {
        let (vw, vh) = (b.view.0 / b.cam.2, b.view.1 / b.cam.2);
        let k = (vw * 0.45 / iw).min(vh * 0.45 / ih).min(1.0);
        let (wd, ht) = (iw * k, ih * k);
        let c = screen_to_world(b, b.view.0 / 2.0, b.view.1 / 2.0);
        Op { id: uid(), t: "image".into(), img: img_id.clone(), c: "ink".into(), w: 0.0, x0: c.0 - wd / 2.0, y0: c.1 - ht / 2.0, x1: c.0 + wd / 2.0, y1: c.1 + ht / 2.0, ..Default::default() }
    });
    let id = op.id.clone();
    send_image_data(&img_id, None);
    commit_ops(vec![op]);
    set_tool("select");
    w(|b| {
        b.selection.clear();
        b.selection.insert(id);
    });
    hint_rotation();
    request_render();
}

// ---------------------------------------------------------------- text editor

fn open_text_editor(pt: (f64, f64)) {
    commit_text();
    let Some(layer) = el("wb-layer") else { return };
    let ta: web_sys::HtmlTextAreaElement = dom::create("textarea").unchecked_into();
    ta.set_class_name("wb-text-input");
    ta.set_rows(1);
    ta.set_spellcheck(false);
    let (color, size) = w(|b| (b.color.clone(), b.size));
    let _ = layer.append_child(&ta);
    w(|b| b.editor = Some(Editor { el: ta.clone(), x: pt.0, y: pt.1, color, size, armed: false }));
    sync_editor();
    let _ = ta.focus();
    // Blurs in the frame the box opens (focus order, window activation) must
    // not close it before the user can type.
    let t2 = ta.clone();
    dom::set_timeout(120, move || {
        w(|b| {
            if let Some(e) = b.editor.as_mut().filter(|e| e.el.is_same_node(Some(&t2))) {
                e.armed = true;
            }
        })
    });
    let t3 = ta.clone();
    dom::on_el(&ta, "input", move |_| {
        dom::set_style(&t3, "height", "auto");
        dom::set_style(&t3, "height", &format!("{}px", t3.scroll_height()));
    });
    dom::on_el(&ta, "keydown", |e| {
        e.stop_propagation();
        let k = dom::as_kb(&e);
        if dom::key_of(&e) == "Escape" || (dom::key_of(&e) == "Enter" && k.is_some_and(|k| k.ctrl_key() || k.meta_key())) {
            e.prevent_default();
            commit_text();
        }
    });
    let t4 = ta.clone();
    dom::on_el(&ta, "blur", move |_| {
        let refocus = w(|b| b.editor.as_ref().is_some_and(|e| e.el.is_same_node(Some(&t4)) && !e.armed));
        if refocus {
            let _ = t4.focus();
            return;
        }
        commit_text();
    });
}

fn sync_editor() {
    let Some((el, p, f, color)) = w(|b| {
        let e = b.editor.as_ref()?;
        let p = world_to_screen(b, e.x, e.y);
        Some((e.el.clone(), p, (e.size * 6.0).max(12.0) * b.cam.2, resolve_color(&e.color, &b.paper)))
    }) else {
        return;
    };
    dom::set_style(&el, "left", &format!("{}px", p.0));
    dom::set_style(&el, "top", &format!("{}px", p.1));
    dom::set_style(&el, "font-size", &format!("{f}px"));
    dom::set_style(&el, "line-height", "1.28");
    dom::set_style(&el, "color", &color);
}

fn commit_text() {
    let Some(e) = w(|b| b.editor.take()) else { return };
    let value = e.el.value();
    e.el.remove();
    if value.trim().is_empty() {
        return;
    }
    commit_ops(vec![Op { id: uid(), t: "text".into(), c: e.color, w: e.size, x0: e.x, y0: e.y, x1: e.x, y1: e.y, s: value, ..Default::default() }]);
}

// ---------------------------------------------------------------- live preview

fn send_live(force: bool) {
    let now = dom::now();
    let msg = w(|b| {
        let d = b.draft.as_ref()?;
        if !force && now - b.last_live < LIVE_INTERVAL {
            return None;
        }
        b.last_live = now;
        match &d.p {
            Some(p) => {
                if p.len() <= b.live_sent {
                    return None;
                }
                let m = json!({ "type": "wb2-live", "id": d.id, "t": d.t, "c": d.c, "w": d.w, "i": b.live_sent, "p": p[b.live_sent..].to_vec() });
                b.live_sent = p.len();
                Some(m)
            }
            None => Some(json!({ "type": "wb2-live", "id": d.id, "t": d.t, "c": d.c, "w": d.w, "x0": d.x0, "y0": d.y0, "x1": d.x1, "y1": d.y1 })),
        }
    });
    if let Some(m) = msg {
        rtc::broadcast(m);
    }
}

fn send_live_end(id: &str) {
    rtc::broadcast(json!({ "type": "wb2-live-end", "id": id }));
    w(|b| b.live_sent = 0);
}

/// Live previews are never written to the board; validated field by field.
fn apply_live(msg: &Value) {
    let id: String = msg["id"].as_str().unwrap_or("").chars().take(24).collect();
    let Some(tool) = msg["t"].as_str().filter(|t| ["pen", "highlighter", "line", "arrow", "rect", "ellipse"].contains(t)) else { return };
    if id.is_empty() {
        return;
    }
    let path = tool == "pen" || tool == "highlighter";
    w(|b| {
        let fresh = !b.live.contains_key(&id) || (path && num(&msg["i"]) == Some(0.0));
        if fresh {
            let c = msg["c"].as_str().filter(|c| is_hex_color(c)).unwrap_or("ink").to_string();
            b.live.insert(id.clone(), Op { id: id.clone(), t: tool.into(), c, w: num(&msg["w"]).unwrap_or(4.0).clamp(1.0, 64.0), p: path.then(Vec::new), ..Default::default() });
        }
        let Some(op) = b.live.get_mut(&id) else { return };
        op.ts = dom::now();
        if path {
            if let (Some(arr), Some(p)) = (msg["p"].as_array(), op.p.as_mut()) {
                let i = num(&msg["i"]).unwrap_or(0.0) as usize;
                if i > p.len() {
                    return;
                }
                p.truncate(i);
                p.extend(arr.iter().filter_map(num));
                p.truncate(MAX_POINTS);
            }
        } else if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (num(&msg["x0"]), num(&msg["y0"]), num(&msg["x1"]), num(&msg["y1"])) {
            (op.x0, op.y0, op.x1, op.y1) = (x0, y0, x1, y1);
        }
    });
    request_render();
}

fn sweep_live() {
    let now = dom::now();
    let changed = w(|b| {
        let before = b.live.len() + b.cursors.len();
        b.live.retain(|_, op| now - op.ts <= 15000.0);
        b.cursors.retain(|_, c| {
            let keep = now - c.ts <= CURSOR_TTL;
            if !keep {
                c.el.remove();
            }
            keep
        });
        before != b.live.len() + b.cursors.len()
    });
    if changed {
        request_render();
    }
}

// ---------------------------------------------------------------- cursors

fn peer_label(peer: &str) -> String {
    let raw = state::peer(peer).map(|p| p.borrow().name.clone()).unwrap_or_default();
    let n = crate::volume::display_name(peer, &raw);
    let n: String = n.chars().take(24).collect();
    if n.is_empty() { "Katılımcı".into() } else { n }
}

fn peer_hue(peer: &str) -> u32 {
    let mut h: u32 = 0;
    for c in peer.encode_utf16() {
        h = (h * 31 + c as u32) % 360;
    }
    h
}

fn set_cursor(peer: &str, msg: &Value) {
    let (Some(x), Some(y)) = (msg["x"].as_f64().filter(|v| v.is_finite()), msg["y"].as_f64().filter(|v| v.is_finite())) else { return };
    let label = peer_label(peer);
    let exists = w(|b| {
        if let Some(c) = b.cursors.get_mut(peer) {
            c.x = x;
            c.y = y;
            c.ts = dom::now();
            dom::set_text(&c.tag, &label);
            true
        } else {
            false
        }
    });
    if !exists {
        let Some(layer) = el("wb-layer") else { return };
        let cur = dom::create_with("div", "wb-cursor", "");
        dom::set_style(&cur, "--wb-cursor-hue", &peer_hue(peer).to_string());
        let _ = cur.append_child(&dom::create_with("span", "wb-cursor-dot", ""));
        let tag = dom::create_with("span", "wb-cursor-name", "");
        dom::set_text(&tag, &label);
        let _ = cur.append_child(&tag);
        let _ = layer.append_child(&cur);
        w(|b| b.cursors.insert(peer.into(), Cursor { el: cur, tag, x, y, ts: dom::now() }));
    }
    request_render();
}

fn send_cursor(pt: (f64, f64)) {
    let now = dom::now();
    if w(|b| now - b.last_cursor < CURSOR_INTERVAL) {
        return;
    }
    w(|b| b.last_cursor = now);
    rtc::broadcast(json!({ "type": "wb2-cursor", "x": round1(pt.0), "y": round1(pt.1) }));
}

// ---------------------------------------------------------------- interaction

fn canvas_box() -> (f64, f64) {
    if let Some(r) = w(|b| b.canvas_rect) {
        return r;
    }
    let r = el("wb-canvas").map(|c| {
        let r = dom::rect(&c);
        (r.left(), r.top())
    });
    let r = r.unwrap_or((0.0, 0.0));
    w(|b| b.canvas_rect = Some(r));
    r
}

fn pointer_screen(e: &web_sys::MouseEvent) -> (f64, f64) {
    let (l, t) = canvas_box();
    (e.client_x() as f64 - l, e.client_y() as f64 - t)
}

/// Drawing only while the card is focused (a click on the small card focuses it).
fn interactive() -> bool {
    card().is_some_and(|c| !dom::has_class(&c, "hidden")) && joined() && is_focused_card()
}

fn constrain(pt: (f64, f64), anchor: (f64, f64), tool: &str) -> (f64, f64) {
    if !w(|b| b.shift) {
        return pt;
    }
    let (dx, dy) = (pt.0 - anchor.0, pt.1 - anchor.1);
    if tool == "line" || tool == "arrow" {
        let step = PI / 4.0;
        let ang = (dy.atan2(dx) / step).round() * step;
        let len = dx.hypot(dy);
        return (anchor.0 + ang.cos() * len, anchor.1 + ang.sin() * len);
    }
    let side = dx.abs().max(dy.abs());
    let sg = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
    (anchor.0 + sg(dx) * side, anchor.1 + sg(dy) * side)
}

fn over_rotate_handle(sp: (f64, f64)) -> bool {
    w(|b| {
        if b.tool != "select" || b.selection.is_empty() {
            return false;
        }
        rotate_handle(b).is_some_and(|(hx, hy, _)| (sp.0 - hx).hypot(sp.1 - hy) <= ROTATE_R + 5.0)
    })
}

fn corner_under(sp: (f64, f64)) -> Option<(f64, f64, &'static str)> {
    w(|b| {
        if b.tool != "select" || b.selection.is_empty() {
            return None;
        }
        corner_handles(b)?.into_iter().find(|(x, y, ..)| (sp.0 - x).abs() <= CORNER_R + 4.0 && (sp.1 - y).abs() <= CORNER_R + 4.0).map(|(_, _, ax, ay, c)| (ax, ay, c))
    })
}

fn hint_rotation() {
    if w(|b| b.rotation_hinted || b.selection.is_empty()) {
        return;
    }
    w(|b| b.rotation_hinted = true);
    toast::info("Seçimi döndürmek için sürükle");
}

fn topmost_at(x: f64, y: f64) -> Option<String> {
    w(|b| {
        let tol = 6.0 / b.cam.2;
        let ctx = b.ctx.clone();
        b.ops.iter().rev().find(|op| hit_op(op, x, y, tol, ctx.as_ref())).map(|o| o.id.clone())
    })
}

fn capture(e: &web_sys::PointerEvent) {
    if let Some(c) = el("wb-canvas") {
        let _ = c.set_pointer_capture(e.pointer_id());
    }
}

fn on_pointer_down(e: web_sys::PointerEvent) {
    if !interactive() || dom::qs("#wb-card .inactive-overlay").is_some() {
        return;
    }
    w(|b| b.canvas_rect = None);
    if w(|b| b.editor.is_some()) {
        commit_text();
    }
    close_style();
    let sp = pointer_screen(&e);
    let pt = w(|b| screen_to_world(b, sp.0, sp.1));
    let tool = w(|b| b.tool.clone());
    let pan = e.button() == 1 || e.button() == 2 || w(|b| b.space) || tool == "hand";
    if pan {
        e.prevent_default();
        w(|b| {
            b.drag = Some(Drag::Pan { sx: e.client_x() as f64, sy: e.client_y() as f64, cx: b.cam.0, cy: b.cam.1 });
            b.auto_fit = false;
        });
        capture(&e);
        if let Some(c) = el("wb-canvas") {
            dom::set_attr(&c, "data-panning", "1");
        }
        return;
    }
    if e.button() != 0 {
        return;
    }
    capture(&e);
    w(|b| b.auto_fit = false);
    match tool.as_str() {
        "select" => {
            if over_rotate_handle(sp) {
                w(|b| {
                    if let Some(bb) = selection_bounds(b) {
                        let (cx, cy) = ((bb.x0 + bb.x1) / 2.0, (bb.y0 + bb.y1) / 2.0);
                        b.drag = Some(Drag::Rotate { ids: b.selection.iter().cloned().collect(), cx, cy, start: (pt.1 - cy).atan2(pt.0 - cx), applied: 0.0 });
                    }
                });
                return;
            }
            if let Some((ax, ay, _)) = corner_under(sp) {
                w(|b| {
                    let d = (pt.0 - ax).hypot(pt.1 - ay).max(0.0001);
                    b.drag = Some(Drag::Scale { ids: b.selection.iter().cloned().collect(), cx: ax, cy: ay, start_dist: d, applied: 1.0 });
                });
                return;
            }
            let hit = topmost_at(pt.0, pt.1);
            w(|b| {
                match hit {
                    Some(h) => {
                        if !b.selection.contains(&h) {
                            if !e.shift_key() {
                                b.selection.clear();
                            }
                            b.selection.insert(h);
                        } else if e.shift_key() {
                            b.selection.remove(&h);
                        }
                        b.drag = Some(Drag::Move { last: pt, dx: 0.0, dy: 0.0, ids: b.selection.iter().cloned().collect() });
                    }
                    None => {
                        if !e.shift_key() {
                            b.selection.clear();
                        }
                        b.drag = Some(Drag::Marquee(Box2 { x0: pt.0, y0: pt.1, x1: pt.0, y1: pt.1 }));
                    }
                }
            });
            hint_rotation();
            request_render();
        }
        "eraser" => {
            w(|b| b.drag = Some(Drag::Erase { last: pt }));
            erase_along(pt, pt);
        }
        "text" => {
            // preventDefault: otherwise the compatibility mousedown moves focus
            // to <body> and the fresh text box blurs in its first frame.
            e.prevent_default();
            open_text_editor(pt);
        }
        t => {
            let (color, size) = w(|b| (b.color.clone(), b.size));
            let draft = match t {
                "pen" | "highlighter" => Op { id: uid(), t: t.into(), c: color, w: size, p: Some(vec![pt.0, pt.1]), ..Default::default() },
                "line" | "arrow" | "rect" | "ellipse" => Op { id: uid(), t: t.into(), c: color, w: size, x0: pt.0, y0: pt.1, x1: pt.0, y1: pt.1, ..Default::default() },
                _ => return,
            };
            w(|b| {
                b.live_sent = 0;
                b.draft = Some(draft);
                b.drag = Some(Drag::Draw { anchor: pt });
                b.drawing = true;
            });
            send_live(true);
            request_render();
        }
    }
}

fn erase_along(from: (f64, f64), to: (f64, f64)) {
    let changed = w(|b| {
        let tol = b.size.max(6.0) / b.cam.2;
        let steps = ((to.0 - from.0).hypot(to.1 - from.1) / tol.max(1.0)).ceil().max(1.0) as usize;
        let ctx = b.ctx.clone();
        let mut hits = Vec::new();
        for op in b.ops.iter().filter(|o| !b.erasing.contains(&o.id)) {
            if (0..=steps).any(|s| {
                let k = s as f64 / steps as f64;
                hit_op(op, from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k, tol, ctx.as_ref())
            }) {
                hits.push(op.id.clone());
            }
        }
        let changed = !hits.is_empty();
        b.erasing.extend(hits);
        if changed {
            b.static_version += 1;
        }
        changed
    });
    if changed {
        request_render();
    }
}

fn split_long_stroke() {
    let long = w(|b| b.draft.as_ref().and_then(|d| d.p.as_ref()).is_some_and(|p| p.len() >= STROKE_SPLIT * 2));
    if !long {
        return;
    }
    send_live(true);
    let Some(finished) = w(|b| b.draft.take()) else { return };
    send_live_end(&finished.id);
    let tail = finished.p.as_ref().map(|p| p[p.len() - 2..].to_vec()).unwrap_or_default();
    w(|b| b.draft = Some(Op { id: uid(), t: finished.t.clone(), c: finished.c.clone(), w: finished.w, p: Some(tail), ..Default::default() }));
    commit_ops(vec![finished]);
    send_live(true);
}

fn on_pointer_move(e: web_sys::PointerEvent) {
    if !interactive() {
        return;
    }
    let sp = pointer_screen(&e);
    let pt = w(|b| screen_to_world(b, sp.0, sp.1));
    let Some(drag) = w(|b| b.drag.clone()) else {
        if w(|b| b.tool == "select") {
            let cursor = if over_rotate_handle(sp) { "rotate" } else { corner_under(sp).map(|c| c.2).unwrap_or("default") };
            if let Some(c) = el("wb-canvas") {
                dom::set_attr(&c, "data-cursor", cursor);
            }
        }
        if is_focused_card() {
            send_cursor(pt);
        }
        return;
    };
    match drag {
        Drag::Pan { sx, sy, cx, cy } => {
            w(|b| {
                b.cam.0 = cx - (e.client_x() as f64 - sx) / b.cam.2;
                b.cam.1 = cy - (e.client_y() as f64 - sy) / b.cam.2;
            });
            mark_cam_busy();
            request_render();
        }
        Drag::Marquee(m) => {
            w(|b| b.drag = Some(Drag::Marquee(Box2 { x1: pt.0, y1: pt.1, ..m })));
            request_render();
        }
        Drag::Scale { ids, cx, cy, start_dist, applied } => {
            let mut want = ((pt.0 - cx).hypot(pt.1 - cy) / start_dist).clamp(0.05, 40.0);
            if let Some((bb, scale)) = w(|b| selection_bounds(b).map(|bb| (bb, b.cam.2))) {
                let size = (bb.x1 - bb.x0).max(bb.y1 - bb.y0) * (want / applied);
                if size < 4.0 || size * scale > 20000.0 {
                    want = applied;
                }
            }
            let step = want / applied;
            if (step - 1.0).abs() > 0.0005 {
                scale_ids(&ids, step, cx, cy);
                w(|b| b.drag = Some(Drag::Scale { ids, cx, cy, start_dist, applied: want }));
            }
        }
        Drag::Rotate { ids, cx, cy, start, applied } => {
            let mut want = (pt.1 - cy).atan2(pt.0 - cx) - start;
            if w(|b| b.shift) {
                want = (want / ROTATE_SNAP).round() * ROTATE_SNAP;
            }
            let delta = want - applied;
            if delta != 0.0 {
                rotate_ids(&ids, delta, cx, cy);
                w(|b| b.drag = Some(Drag::Rotate { ids, cx, cy, start, applied: want }));
            }
        }
        Drag::Move { last, dx, dy, ids } => {
            let (ddx, ddy) = (pt.0 - last.0, pt.1 - last.1);
            move_ids(&ids, ddx, ddy);
            w(|b| b.drag = Some(Drag::Move { last: pt, dx: dx + ddx, dy: dy + ddy, ids }));
        }
        Drag::Erase { last } => {
            erase_along(last, pt);
            w(|b| b.drag = Some(Drag::Erase { last: pt }));
        }
        Drag::Draw { anchor } => {
            send_cursor(pt);
            let grew = w(|b| {
                let scale = b.cam.2;
                let Some(d) = b.draft.as_mut() else { return false };
                match &mut d.p {
                    Some(p) => {
                        let n = p.len();
                        if (pt.0 - p[n - 2]).hypot(pt.1 - p[n - 1]) >= 1.4 / scale {
                            p.push(pt.0);
                            p.push(pt.1);
                            return true;
                        }
                        false
                    }
                    None => false,
                }
            });
            if grew {
                split_long_stroke();
            } else {
                let t = w(|b| b.draft.as_ref().map(|d| d.t.clone()));
                if let Some(t) = t.filter(|t| t != "pen" && t != "highlighter") {
                    let end = constrain(pt, anchor, &t);
                    w(|b| {
                        if let Some(d) = b.draft.as_mut() {
                            d.x1 = end.0;
                            d.y1 = end.1;
                        }
                    });
                }
            }
            send_live(false);
            request_render();
        }
    }
}

fn on_pointer_up(e: web_sys::PointerEvent) {
    if let Some(c) = el("wb-canvas") {
        let _ = c.release_pointer_capture(e.pointer_id());
        dom::remove_attr(&c, "data-panning");
    }
    let Some(drag) = w(|b| {
        b.drawing = false;
        b.drag.take()
    }) else {
        return;
    };
    match drag {
        Drag::Marquee(m) => {
            w(|b| {
                let (x0, x1, y0, y1) = (m.x0.min(m.x1), m.x0.max(m.x1), m.y0.min(m.y1), m.y0.max(m.y1));
                let ctx = b.ctx.clone();
                let inside: Vec<String> = b.ops.iter().filter(|op| {
                    let bb = bbox(op, ctx.as_ref());
                    bb.x0 >= x0 && bb.x1 <= x1 && bb.y0 >= y0 && bb.y1 <= y1
                }).map(|o| o.id.clone()).collect();
                b.selection.extend(inside);
            });
            hint_rotation();
            request_render();
        }
        Drag::Scale { ids, cx, cy, applied, .. } => {
            if (applied - 1.0).abs() > 0.0005 {
                rtc::broadcast(json!({ "type": "wb2-scale", "ids": ids, "factor": applied, "cx": cx, "cy": cy }));
                push_undo(Hist::Scale(ids, applied, cx, cy));
            }
        }
        Drag::Rotate { ids, cx, cy, applied, .. } => {
            if applied.abs() > 0.0001 {
                rtc::broadcast(json!({ "type": "wb2-rotate", "ids": ids, "angle": applied, "cx": cx, "cy": cy }));
                push_undo(Hist::Rot(ids, applied, cx, cy));
            }
        }
        Drag::Move { dx, dy, ids, .. } => {
            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                rtc::broadcast(json!({ "type": "wb2-move", "ids": ids, "dx": dx, "dy": dy }));
                push_undo(Hist::Move(ids, dx, dy));
            }
        }
        Drag::Erase { .. } => {
            let ids: Vec<String> = w(|b| {
                b.static_version += 1;
                b.erasing.drain().collect()
            });
            erase_ids(ids);
            request_render();
        }
        Drag::Draw { .. } => {
            let Some(finished) = w(|b| b.draft.take()) else { return };
            send_live_end(&finished.id);
            if finished.p.is_some() {
                commit_ops(vec![finished]);
            } else {
                // A stray click leaves no shape.
                let size = (finished.x1 - finished.x0).abs().max((finished.y1 - finished.y0).abs()) * w(|b| b.cam.2);
                if size >= 4.0 {
                    commit_ops(vec![finished]);
                } else {
                    request_render();
                }
            }
        }
        Drag::Pan { .. } => {}
    }
}

fn on_wheel(e: web_sys::WheelEvent) {
    if !interactive() {
        return;
    }
    e.prevent_default();
    let Some(c) = el("wb-canvas") else { return };
    let r = dom::rect(&c);
    let (px, py) = (e.client_x() as f64 - r.left(), e.client_y() as f64 - r.top());
    if e.ctrl_key() || e.delta_y().abs() > e.delta_x().abs() {
        zoom_at(px, py, (-e.delta_y() * 0.0016).exp());
    } else {
        w(|b| {
            b.cam.0 += e.delta_x() / b.cam.2;
            b.auto_fit = false;
        });
        mark_cam_busy();
        request_render();
    }
}

fn rotate_selection(angle: f64) -> bool {
    let Some((ids, cx, cy)) = w(|b| {
        let bb = selection_bounds(b)?;
        Some((b.selection.iter().cloned().collect::<Vec<_>>(), (bb.x0 + bb.x1) / 2.0, (bb.y0 + bb.y1) / 2.0))
    }) else {
        return false;
    };
    rotate_ids(&ids, angle, cx, cy);
    rtc::broadcast(json!({ "type": "wb2-rotate", "ids": ids, "angle": angle, "cx": cx, "cy": cy }));
    push_undo(Hist::Rot(ids, angle, cx, cy));
    true
}

/// Capture phase: the app shortcut gate swallows M/D/C/S/R/F in bubble.
fn on_key_down(e: web_sys::KeyboardEvent) {
    let code = e.code();
    if code == "ShiftLeft" || code == "ShiftRight" {
        w(|b| b.shift = true);
    }
    if !interactive() {
        return;
    }
    if dom::closest(&e, "input, textarea, select, [contenteditable=\"true\"]").is_some() {
        return;
    }
    if code == "Space" && !w(|b| b.space) {
        w(|b| b.space = true);
        if let Some(c) = el("wb-canvas") {
            dom::set_attr(&c, "data-cursor", "grab");
        }
        e.prevent_default();
        return;
    }
    let m = e.ctrl_key() || e.meta_key();
    if m && code == "KeyZ" {
        e.prevent_default();
        if e.shift_key() {
            redo();
        } else {
            undo();
        }
        return;
    }
    if m && code == "KeyY" {
        e.prevent_default();
        redo();
        return;
    }
    if m && code == "KeyA" {
        e.prevent_default();
        set_tool("select");
        w(|b| b.selection = b.ops.iter().map(|o| o.id.clone()).collect());
        request_render();
        return;
    }
    if m {
        return;
    }
    let key = e.key();
    match code.as_str() {
        "Delete" | "Backspace" => {
            let sel: Vec<String> = w(|b| b.selection.iter().cloned().collect());
            if !sel.is_empty() {
                e.prevent_default();
                erase_ids(sel);
            }
            return;
        }
        "Escape" => {
            // Esc only drops the selection; it must not leave focus mode.
            if w(|b| !b.selection.is_empty()) {
                w(|b| b.selection.clear());
                request_render();
                e.stop_propagation();
            }
            return;
        }
        _ => {}
    }
    if (key == "[" || key == "]") && w(|b| !b.selection.is_empty()) {
        e.prevent_default();
        rotate_selection(if key == "[" { -ROTATE_SNAP } else { ROTATE_SNAP });
        return;
    }
    let tool = match code.as_str() {
        "KeyV" => Some("select"),
        "KeyP" => Some("pen"),
        "KeyH" => Some("highlighter"),
        "KeyE" => Some("eraser"),
        "KeyL" => Some("line"),
        "KeyA" => Some("arrow"),
        "KeyR" => Some("rect"),
        "KeyO" => Some("ellipse"),
        "KeyT" => Some("text"),
        _ => None,
    };
    if let Some(t) = tool {
        e.prevent_default();
        set_tool(t);
        return;
    }
    let (vw, vh) = w(|b| b.view);
    if code == "Digit0" || code == "Numpad0" {
        e.prevent_default();
        reset_zoom();
    } else if key == "+" || key == "=" {
        e.prevent_default();
        zoom_at(vw / 2.0, vh / 2.0, 1.2);
    } else if key == "-" || key == "_" {
        e.prevent_default();
        zoom_at(vw / 2.0, vh / 2.0, 1.0 / 1.2);
    }
}

fn on_key_up(e: web_sys::KeyboardEvent) {
    let code = e.code();
    if code == "ShiftLeft" || code == "ShiftRight" {
        w(|b| b.shift = false);
    }
    if code == "Space" {
        w(|b| b.space = false);
        let t = w(|b| b.tool.clone());
        set_tool(&t);
    }
}

fn export_png() {
    let canvas = w(|b| {
        let bb = content_bounds(b);
        let pad = 48.0;
        let (wd, ht) = (bb.x1 - bb.x0 + pad * 2.0, bb.y1 - bb.y0 + pad * 2.0);
        let scale = (2400.0 / wd.max(ht)).clamp(0.4, 2.0);
        let out: HtmlCanvasElement = dom::create("canvas").unchecked_into();
        out.set_width((wd * scale).round().max(1.0) as u32);
        out.set_height((ht * scale).round().max(1.0) as u32);
        let c = out.get_context("2d").ok().flatten()?.dyn_into::<Ctx>().ok()?;
        c.set_fill_style_str(paper_theme(&b.paper).0);
        c.fill_rect(0.0, 0.0, out.width() as f64, out.height() as f64);
        let _ = c.set_transform(scale, 0.0, 0.0, scale, (-bb.x0 + pad) * scale, (-bb.y0 + pad) * scale);
        for op in &b.ops {
            draw_op(&c, op, 1.0, &b.paper, &b.images);
        }
        Some(out)
    });
    let Some(out) = canvas else { return };
    let cb = Closure::once_into_js(move |blob: JsValue| {
        let Some(blob) = blob.dyn_ref::<web_sys::Blob>() else { return };
        let url = crate::util::object_url(blob);
        let a: web_sys::HtmlAnchorElement = dom::create("a").unchecked_into();
        a.set_href(&url);
        let stamp: String = js_sys::Date::new_0().to_iso_string().as_string().unwrap_or_default().chars().take(19).map(|c| if c == ':' || c == 'T' { '-' } else { c }).collect();
        a.set_download(&format!("beyaz-tahta-{stamp}.png"));
        let _ = dom::body().append_child(&a);
        a.click();
        a.remove();
        dom::set_timeout(10_000, move || crate::util::revoke_url(&url));
    });
    let _ = out.to_blob_with_type(cb.unchecked_ref(), "image/png");
}

// ---------------------------------------------------------------- network

/// Full board to one peer, in chunks, plus the image data in use.
pub fn sync_to(peer: &str) {
    if !w(|b| b.inited) {
        return;
    }
    let (ops, paper, imgs) = w(|b| (b.ops.clone(), b.paper.clone(), b.ops.iter().filter(|o| o.t == "image" && !o.img.is_empty()).map(|o| o.img.clone()).collect::<HashSet<_>>()));
    let total = ops.len().div_ceil(SYNC_CHUNK).max(1);
    for i in 0..total {
        let chunk: Vec<Op> = ops.iter().skip(i * SYNC_CHUNK).take(SYNC_CHUNK).cloned().collect();
        rtc::broadcast_to(peer, json!({ "type": "wb2-sync", "seq": i, "total": total, "paper": paper, "ops": ops_json(&chunk) }));
    }
    for id in imgs {
        send_image_data(&id, Some(peer));
    }
}

/// Only the smallest id in the room answers a hello (merging is by id, so
/// extra answers are just wasted traffic).
fn should_answer(asker: &str) -> bool {
    let me = state::my_id();
    state::peers().iter().filter(|(id, _)| id != asker).all(|(id, _)| me.as_str() <= id.as_str())
}

fn announce_remote_activity() {
    let Some(c) = card() else { return };
    let joined = joined();
    if !dom::has_class(&c, "hidden") && joined {
        return;
    }
    let was_hidden = dom::has_class(&c, "hidden");
    dom::remove_class(&c, "hidden");
    focus::make_card_focusable(&c);
    crate::users::update_empty_grid();
    if !joined {
        focus::show_inactive_overlay("wb-card", "Beyaz Tahta", || {
            w(|b| b.joined = true);
            focus::remove_inactive_overlay("wb-card");
            if focus::focused().is_none() {
                if let Some(c) = card() {
                    focus::toggle_focus(&c);
                }
            }
            resize();
        });
    }
    if was_hidden {
        resize();
    }
}

fn legacy_draw(msg: &Value) {
    // Old clients send normalised (0..1) segments; each becomes a short op.
    let n = |k: &str| num(&msg[k]).unwrap_or(0.0);
    let (x0, y0, x1, y1) = (n("x0") * WORLD_W, n("y0") * WORLD_H, n("x1") * WORLD_W, n("y1") * WORLD_H);
    let c = msg["color"].as_str().unwrap_or("ink");
    let wd = num(&msg["size"]).map(|s| s * 2.0).filter(|s| *s != 0.0).unwrap_or(4.0).clamp(1.0, 64.0);
    let op = match msg["tool"].as_str() {
        Some("text") => json!({ "id": uid(), "t": "text", "c": c, "w": wd / 2.0, "x0": x0, "y0": y0, "x1": x0, "y1": y0, "s": msg["text"].as_str().unwrap_or("") }),
        Some("rect") => json!({ "id": uid(), "t": "rect", "c": c, "w": wd, "x0": x0, "y0": y0, "x1": x1, "y1": y1 }),
        Some("circle") => {
            let (rx, ry) = ((x1 - x0).abs(), (y1 - y0).abs());
            json!({ "id": uid(), "t": "ellipse", "c": c, "w": wd, "x0": x0 - rx, "y0": y0 - ry, "x1": x0 + rx, "y1": y0 + ry })
        }
        _ => json!({ "id": uid(), "t": "pen", "c": c, "w": wd, "p": [x0, y0, x1, y1] }),
    };
    add_ops(&[op]);
}

fn ids_of(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

/// Returns true for every whiteboard packet (wb2-*, legacy draw/wb-clear/wb-sync).
pub fn handle_message(peer: &str, msg: &Value) -> bool {
    let Some(ty) = msg["type"].as_str() else { return false };
    let legacy = matches!(ty, "draw" | "wb-clear" | "wb-sync");
    if !legacy && !ty.starts_with("wb2-") {
        return false;
    }
    if !w(|b| b.inited) {
        init();
    }
    if w(|b| b.ctx.is_none()) {
        return true;
    }
    let f = |k: &str| num(&msg[k]).unwrap_or(f64::NAN);
    match ty {
        "wb2-hello" => {
            // En küçük kimlikli eşin tahtası boşsa yeni gelen boş görüyordu.
            if w(|b| !b.ops.is_empty()) || should_answer(peer) {
                sync_to(peer);
            }
        }
        "wb2-sync" => {
            if let Some(a) = msg["ops"].as_array() {
                add_ops(a);
            }
            if let Some(p) = msg["paper"].as_str().filter(|_| num(&msg["seq"]) == Some(0.0)) {
                set_paper(p, false);
            }
            if w(|b| !b.ops.is_empty()) {
                announce_remote_activity();
            }
        }
        "wb2-add" => {
            if msg["ops"].as_array().is_some_and(|a| add_ops(a) > 0) {
                announce_remote_activity();
            }
        }
        "wb2-remove" => {
            if let Some(ids) = ids_of(&msg["ids"]) {
                remove_ids(&ids);
            }
        }
        "wb2-move" => {
            if let Some(ids) = ids_of(&msg["ids"]) {
                move_ids(&ids, f("dx"), f("dy"));
            }
        }
        "wb2-rotate" => {
            if let Some(ids) = ids_of(&msg["ids"]) {
                rotate_ids(&ids, f("angle"), f("cx"), f("cy"));
            }
        }
        "wb2-scale" => {
            if let Some(ids) = ids_of(&msg["ids"]) {
                scale_ids(&ids, f("factor"), f("cx"), f("cy"));
            }
        }
        "wb2-img-begin" | "wb2-img-part" | "wb2-img-end" => receive_image_part(peer, msg),
        "wb2-clear" | "wb-clear" => clear_local(),
        "wb2-paper" => set_paper(msg["mode"].as_str().unwrap_or("light"), false),
        "wb2-live" => {
            apply_live(msg);
            announce_remote_activity();
        }
        "wb2-live-end" => {
            let id = msg["id"].as_str().unwrap_or("").to_string();
            w(|b| b.live.remove(&id));
            request_render();
        }
        "wb2-cursor" => set_cursor(peer, msg),
        "draw" => {
            legacy_draw(msg);
            announce_remote_activity();
        }
        // An old JPEG snapshot cannot become ops; new clients get wb2-sync.
        _ => {}
    }
    true
}

// ---------------------------------------------------------------- card

fn open_board() {
    w(|b| b.joined = true);
    super::close_all_cards(false, Some("wb-card"));
    let Some(c) = card() else { return };
    dom::remove_class(&c, "hidden");
    focus::remove_inactive_overlay("wb-card");
    focus::make_card_focusable(&c);
    crate::users::update_empty_grid();
    if focus::focused().is_none() {
        focus::toggle_focus(&c);
    }
    resize();
    rtc::broadcast(json!({ "type": "wb2-hello" }));
}

fn close_board() {
    if let Some(d) = w(|b| b.draft.take()) {
        send_live_end(&d.id);
    }
    commit_text();
    let Some(c) = card() else { return };
    if is_focused_card() {
        focus::toggle_focus(&c);
    }
    dom::add_class(&c, "hidden");
    w(|b| {
        b.joined = false;
        b.drawing = false;
    });
}

fn resize() {
    let (Some(canvas), Some(stage)) = (el("wb-canvas"), dom::qs("#wb-card .wb-stage")) else { return };
    let r = dom::rect(&stage);
    if r.width() < 2.0 || r.height() < 2.0 {
        return;
    }
    let dpr = dom::window().device_pixel_ratio().clamp(1.0, 2.0);
    let (wd, ht) = (r.width().round(), r.height().round());
    let c: HtmlCanvasElement = canvas.clone().unchecked_into();
    c.set_width((wd * dpr).round() as u32);
    c.set_height((ht * dpr).round() as u32);
    dom::set_style(&canvas, "width", &format!("{wd}px"));
    dom::set_style(&canvas, "height", &format!("{ht}px"));
    w(|b| {
        b.canvas_rect = None;
        b.dpr = dpr;
        let first = b.view.0 == 0.0;
        b.view = (wd, ht);
        if first {
            fit_camera(b, 40.0);
        }
    });
    update_zoom_label();
    request_render();
}

fn bind_ui() {
    for btn in dom::qsa("#wb-rail [data-tool]") {
        let b2 = btn.clone();
        dom::on_el(&btn, "click", move |e| {
            e.stop_propagation();
            set_tool(&dom::data(&b2, "tool").unwrap_or_else(|| "pen".into()));
        });
    }
    dom::on_click("wb-image-btn", |e| {
        e.stop_propagation();
        if let Some(f) = dom::input("wb-file") {
            f.set_value("");
            f.click();
        }
    });
    dom::on_id("wb-file", "change", |_| {
        if let Some(file) = dom::input("wb-file").and_then(|f| f.files()).and_then(|f| f.get(0)) {
            dom::spawn(insert_image_file(file));
        }
    });
    // Paste a screenshot straight onto the board.
    dom::on_el(dom::document().as_ref(), "paste", |e| {
        if !interactive() || dom::active_element().is_some_and(|a| a.closest("input, textarea").ok().flatten().is_some()) {
            return;
        }
        let Some(ce) = e.dyn_ref::<web_sys::ClipboardEvent>() else { return };
        let Some(items) = ce.clipboard_data().map(|d| d.items()) else { return };
        for i in 0..items.length() {
            let Some(item) = items.get(i) else { continue };
            if !item.type_().starts_with("image/") {
                continue;
            }
            if let Ok(Some(file)) = item.get_as_file() {
                e.prevent_default();
                dom::spawn(insert_image_file(file));
                return;
            }
        }
    });
    dom::on_click("wb-style-btn", |e| {
        e.stop_propagation();
        if dom::by_id("wb-style").is_some_and(|s| dom::has_class(&s, "hidden")) {
            open_style();
        } else {
            close_style();
        }
    });
    dom::on_click("wb-style", |e| e.stop_propagation());
    dom::on_id("wb-color", "input", |_| set_color(&dom::value("wb-color")));
    dom::on_id("wb-size", "input", |_| set_size(dom::value("wb-size").parse().unwrap_or(4.0)));
    dom::on_click("wb-undo", |e| {
        e.stop_propagation();
        undo();
    });
    dom::on_click("wb-redo", |e| {
        e.stop_propagation();
        redo();
    });
    dom::on_click("wb-save", |e| {
        e.stop_propagation();
        export_png();
    });
    dom::on_click("wb-grid", |e| {
        e.stop_propagation();
        let g = w(|b| {
            b.grid = !b.grid;
            b.grid
        });
        dom::class_id("wb-grid", "active", g);
        request_render();
    });
    dom::on_click("wb-paper", |e| {
        e.stop_propagation();
        let p = w(|b| b.paper.clone());
        set_paper(if p == "light" { "dark" } else { "light" }, true);
    });
    dom::on_click("wb-clear", |e| {
        e.stop_propagation();
        clear_all();
    });
    dom::on_click("wb-close", |e| {
        e.stop_propagation();
        close_board();
    });
    dom::on_click("wb-zoom-in", |e| {
        e.stop_propagation();
        let (vw, vh) = w(|b| b.view);
        zoom_at(vw / 2.0, vh / 2.0, 1.25);
    });
    dom::on_click("wb-zoom-out", |e| {
        e.stop_propagation();
        let (vw, vh) = w(|b| b.view);
        zoom_at(vw / 2.0, vh / 2.0, 1.0 / 1.25);
    });
    dom::on_click("wb-zoom-level", |e| {
        e.stop_propagation();
        reset_zoom();
    });
    dom::on_click("wb-fit", |e| {
        e.stop_propagation();
        w(|b| fit_camera(b, 60.0));
        update_zoom_label();
        request_render();
    });
    if let Some(c) = el("wb-canvas") {
        dom::on_el(&c, "pointerdown", |e| {
            if let Ok(p) = e.dyn_into::<web_sys::PointerEvent>() {
                on_pointer_down(p);
            }
        });
        dom::on_el(&c, "pointermove", |e| {
            if let Ok(p) = e.dyn_into::<web_sys::PointerEvent>() {
                on_pointer_move(p);
            }
        });
        dom::on_passive(&c, "wheel", false, |e: web_sys::WheelEvent| on_wheel(e));
        dom::on_el(&c, "contextmenu", |e| e.prevent_default());
    }
    for ev in ["pointerup", "pointercancel"] {
        dom::on_el(dom::window().as_ref(), ev, |e| {
            if let Ok(p) = e.dyn_into::<web_sys::PointerEvent>() {
                on_pointer_up(p);
            }
        });
    }
    dom::on_capture(dom::document().as_ref(), "keydown", |e: web_sys::KeyboardEvent| on_key_down(e));
    dom::on_capture(dom::document().as_ref(), "keyup", |e: web_sys::KeyboardEvent| on_key_up(e));
    dom::on_click("wb-btn", |_| {
        if card().is_some_and(|c| dom::has_class(&c, "hidden")) {
            open_board();
        } else {
            close_board();
        }
    });
    if let Some(stage) = dom::qs("#wb-card .wb-stage") {
        let cb = Closure::<dyn FnMut()>::new(resize);
        if let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            ro.observe(&stage);
        }
        cb.forget();
    }
    if let Some(c) = card() {
        // Entering/leaving focus changes the frame; the bottom-bar button
        // state follows the card itself (closeAllCards hides it from outside).
        let cb = Closure::<dyn FnMut()>::new(|| {
            let focused = is_focused_card();
            w(|b| {
                b.auto_fit = !focused;
                b.canvas_rect = None;
            });
            dom::class_id("wb-btn", "wb-open", card().is_some_and(|c| !dom::has_class(&c, "hidden")));
            request_render();
        });
        if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
            let init = web_sys::MutationObserverInit::new();
            init.set_attributes(true);
            init.set_attribute_filter(&js_sys::Array::of1(&"class".into()));
            let _ = mo.observe_with_options(&c, &init);
        }
        cb.forget();
    }
    dom::set_interval(2000, sweep_live);
}

fn build_swatches() {
    let Some(host) = el("wb-swatches") else { return };
    host.set_inner_html(
        &SWATCHES
            .iter()
            .map(|c| {
                if *c == "ink" {
                    r#"<button type="button" class="wb-swatch wb-swatch-ink" data-color="ink" aria-label="Zemin karşıtı"></button>"#.to_string()
                } else {
                    format!(r#"<button type="button" class="wb-swatch" data-color="{c}" style="background:{c}" aria-label="{c}"></button>"#)
                }
            })
            .collect::<String>(),
    );
    dom::on_el(&host, "click", |e| {
        if let Some(sw) = dom::closest(&e, ".wb-swatch") {
            set_color(&dom::data(&sw, "color").unwrap_or_else(|| "ink".into()));
        }
    });
}

pub fn init() {
    if w(|b| b.inited) {
        return;
    }
    let (Some(c), Some(canvas)) = (card(), dom::by_id_as::<HtmlCanvasElement>("wb-canvas")) else { return };
    let Some(ctx) = canvas.get_context("2d").ok().flatten().and_then(|x| x.dyn_into::<Ctx>().ok()) else { return };
    w(|b| {
        b.inited = true;
        b.ctx = Some(ctx);
        b.canvas = Some(canvas);
    });
    build_swatches();
    bind_ui();
    let (paper, size, grid) = w(|b| (b.paper.clone(), b.size, b.grid));
    set_paper(&paper, false);
    set_tool("pen");
    set_color("ink");
    set_size(size);
    dom::class_id("wb-grid", "active", grid);
    update_history_buttons();
    focus::make_card_focusable(&c);
    resize();
}

pub fn set_joined(v: bool) {
    w(|b| b.joined = v);
}

/// Leaving the room: a board belongs to its room.
pub fn reset() {
    if !w(|b| b.inited) {
        return;
    }
    let editor = w(|b| {
        b.draft = None;
        b.drag = None;
        b.undo.clear();
        b.redo.clear();
        b.static_key.clear();
        b.static_cam = None;
        b.static_paint_version = -1;
        b.cam_busy = false;
        dom::clear_timeout(b.cam_busy_timer);
        b.grid_key.clear();
        b.canvas_rect = None;
        for c in b.cursors.values() {
            c.el.remove();
        }
        b.cursors.clear();
        b.images.clear();
        b.image_parts.clear();
        b.joined = false;
        b.drawing = false;
        b.auto_fit = true;
        b.view = (0.0, 0.0);
        b.editor.take()
    });
    if let Some(e) = editor {
        e.el.remove();
    }
    clear_local();
    update_history_buttons();
}
