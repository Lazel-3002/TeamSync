//! Remote control of the shared desktop (replaces robotjs + the cursor
//! overlay logic of the old main.js).
//!
//! Ownership model: while a session is active either the person sharing
//! ("host") or the controller ("remote") drives the real cursor. The other
//! side is drawn as a virtual cursor on a click-through overlay that is
//! excluded from screen capture. Any physical mouse click by the host takes
//! control back immediately.

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pt {
    x: f64,
    y: f64,
}

#[derive(Clone, Debug)]
struct Participant {
    point: Pt,
    label: String,
    avatar: String,
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct State {
    active: bool,
    owner_remote: bool,
    participant: Option<Participant>,
    host_point: Option<Pt>,
    injection_until: Option<Instant>,
    move_guard: Option<(Pt, Instant)>,
    bounds: Option<Bounds>,
}

static STATE: Mutex<State> = Mutex::new(State {
    active: false,
    owner_remote: false,
    participant: None,
    host_point: None,
    injection_until: None,
    move_guard: None,
    bounds: None,
});
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);
static INPUT: Mutex<Option<mpsc::Sender<Input>>> = Mutex::new(None);

enum Input {
    Move(i32, i32),
    Button(Button, Direction),
    Key(Key, Direction),
    Scroll(i32, i32),
}

pub fn init(app: AppHandle) {
    *APP.lock() = Some(app);
    let (tx, rx) = mpsc::channel::<Input>();
    *INPUT.lock() = Some(tx);
    let _ = std::thread::Builder::new().name("remote-input".into()).spawn(move || {
        let mut enigo = match Enigo::new(&Settings::default()) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("input injection unavailable, remote control will not work: {e}");
                return;
            }
        };
        for cmd in rx {
            let r = match cmd {
                Input::Move(x, y) => enigo.move_mouse(x, y, Coordinate::Abs),
                Input::Button(b, d) => enigo.button(b, d),
                Input::Key(k, d) => enigo.key(k, d),
                Input::Scroll(dx, dy) => {
                    let r1 = if dx != 0 { enigo.scroll(dx, Axis::Horizontal) } else { Ok(()) };
                    let r2 = if dy != 0 { enigo.scroll(dy, Axis::Vertical) } else { Ok(()) };
                    r1.and(r2)
                }
            };
            if let Err(e) = r {
                eprintln!("input error: {e}");
            }
        }
    });
}

fn inject(i: Input) {
    if let Some(tx) = INPUT.lock().as_ref() {
        let _ = tx.send(i);
    }
}

fn primary_bounds() -> Bounds {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        return Bounds { x: 0, y: 0, w: GetSystemMetrics(SM_CXSCREEN).max(1), h: GetSystemMetrics(SM_CYSCREEN).max(1) };
    }
    #[allow(unreachable_code)]
    Bounds { x: 0, y: 0, w: 1920, h: 1080 }
}

fn bounds(st: &State) -> Bounds {
    st.bounds.unwrap_or_else(primary_bounds)
}

fn cursor_pos() -> (i32, i32) {
    #[cfg(windows)]
    unsafe {
        let mut p = windows::Win32::Foundation::POINT::default();
        if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p).is_ok() {
            return (p.x, p.y);
        }
    }
    (0, 0)
}

fn normalized_cursor(b: Bounds) -> Pt {
    let (cx, cy) = cursor_pos();
    Pt {
        x: ((cx - b.x) as f64 / b.w as f64).clamp(0.0, 1.0),
        y: ((cy - b.y) as f64 / b.h as f64).clamp(0.0, 1.0),
    }
}

fn valid_point(v: &Value) -> Option<Pt> {
    let x = v.get("x")?.as_f64()?;
    let y = v.get("y")?.as_f64()?;
    (x.is_finite() && y.is_finite()).then(|| Pt { x: x.clamp(0.0, 1.0), y: y.clamp(0.0, 1.0) })
}

fn safe_avatar(v: &str) -> String {
    let l = v.to_ascii_lowercase();
    if v.len() <= 2_000_000 && (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("data:image/")) {
        v.to_string()
    } else {
        String::new()
    }
}

fn profile(label: &str, avatar: &str) -> Value {
    let label = label.trim();
    match label.chars().next() {
        None => Value::Null,
        Some(c) => {
            let initial: String = match c {
                'i' => "İ".into(),
                'ı' => "I".into(),
                c => c.to_uppercase().collect(),
            };
            json!({ "avatar": safe_avatar(avatar), "initial": initial })
        }
    }
}

fn host_point_json(st: &State) -> Value {
    match st.host_point {
        Some(p) => json!({ "x": p.x, "y": p.y }),
        None => Value::Null,
    }
}

fn overlay_hide() {
    let Some(app) = APP.lock().clone() else { return };
    if let Some(w) = app.get_webview_window(crate::wins::CURSOR) {
        let _ = w.emit("cursor-overlay-update", json!({ "visible": false }));
        let _ = w.hide();
    }
}

fn overlay_show(b: Bounds, update: Value) {
    let Some(app) = APP.lock().clone() else { return };
    let app2 = app.clone();
    // Window creation must happen on the main thread.
    let _ = app.run_on_main_thread(move || {
        let Ok(w) = crate::wins::create_cursor_overlay(&app2, b.x, b.y, b.w as u32, b.h as u32) else { return };
        if let Ok(pos) = w.outer_position() {
            if pos.x != b.x || pos.y != b.y {
                let _ = w.set_position(tauri::PhysicalPosition::new(b.x, b.y));
                let _ = w.set_size(tauri::PhysicalSize::new(b.w as u32, b.h as u32));
            }
        }
        let _ = w.emit("cursor-overlay-update", update);
        crate::wins::show_inactive(&w);
    });
}

fn render(st: &State) {
    if !st.active {
        overlay_hide();
        return;
    }
    let b = bounds(st);
    let (point, label, prof, active_profile) = if st.owner_remote {
        // The controller moves the real cursor; draw the host's passive pointer.
        let ap = st.participant.as_ref().map(|p| {
            let mut v = profile(&p.label, &p.avatar);
            if let Some(o) = v.as_object_mut() {
                o.insert("x".into(), json!((p.point.x * b.w as f64).round() as i64));
                o.insert("y".into(), json!((p.point.y * b.h as f64).round() as i64));
            }
            v
        });
        (st.host_point, "Paylaşan".to_string(), Value::Null, ap.unwrap_or(Value::Null))
    } else {
        match &st.participant {
            Some(p) => (Some(p.point), p.label.clone(), profile(&p.label, &p.avatar), Value::Null),
            None => (None, String::new(), Value::Null, Value::Null),
        }
    };
    match point {
        None => overlay_hide(),
        Some(pt) => overlay_show(
            b,
            json!({
                "visible": true,
                "x": (pt.x * b.w as f64).round() as i64,
                "y": (pt.y * b.h as f64).round() as i64,
                "label": label,
                "profile": prof,
                "activeProfile": active_profile,
            }),
        ),
    }
}

pub fn set_enabled(active: bool) {
    let mut st = STATE.lock();
    st.active = active;
    st.owner_remote = false;
    st.participant = None;
    let b = bounds(&st);
    st.host_point = Some(normalized_cursor(b));
    crate::hooks::set_mouse_hook(active);
    crate::hooks::set_kill_switch(active);
    if !active {
        st.bounds = None;
        overlay_hide();
    }
}

pub fn kill() {
    set_enabled(false);
    if let Some(app) = APP.lock().clone() {
        crate::wins::emit_main(&app, "remote-control-killed", ());
    }
}

pub fn update_pointer(data: &Value) {
    let mut st = STATE.lock();
    if !st.active {
        return;
    }
    let Some(point) = valid_point(data) else { return };
    st.participant = Some(Participant {
        point,
        label: data["label"].as_str().unwrap_or("Kontrol eden").chars().take(40).collect(),
        avatar: safe_avatar(data["avatar"].as_str().unwrap_or("")),
    });
    if !st.owner_remote {
        render(&st);
    }
}

pub fn set_owner(requested: &str) -> Value {
    let mut st = STATE.lock();
    let b = bounds(&st);
    if !st.active {
        return json!({ "owner": "host", "hostPoint": json!({ "x": normalized_cursor(b).x, "y": normalized_cursor(b).y }) });
    }
    if requested == "remote" {
        st.host_point = Some(normalized_cursor(b));
        st.owner_remote = true;
    } else {
        st.owner_remote = false;
    }
    render(&st);
    json!({ "owner": if st.owner_remote { "remote" } else { "host" }, "hostPoint": host_point_json(&st) })
}

pub fn local_mouse_down() {
    let mut st = STATE.lock();
    if !st.active || !st.owner_remote {
        return;
    }
    if st.injection_until.is_some_and(|t| Instant::now() <= t) {
        return;
    }
    st.owner_remote = false;
    let b = bounds(&st);
    st.host_point = Some(normalized_cursor(b));
    render(&st);
    let payload = json!({ "owner": "host", "hostPoint": host_point_json(&st) });
    drop(st);
    if let Some(app) = APP.lock().clone() {
        crate::wins::emit_main(&app, "local-control-takeover", payload);
    }
}

pub fn local_mouse_move() {
    let mut st = STATE.lock();
    if !st.active || !st.owner_remote {
        return;
    }
    let p = normalized_cursor(bounds(&st));
    if let Some((g, until)) = st.move_guard {
        if Instant::now() <= until && (p.x - g.x).abs() < 0.004 && (p.y - g.y).abs() < 0.004 {
            return;
        }
    }
    st.host_point = Some(p);
    render(&st);
}

fn map_button(b: i64) -> Button {
    match b {
        2 => Button::Right,
        1 => Button::Middle,
        _ => Button::Left,
    }
}

fn map_key(key: &str) -> Option<Key> {
    Some(match key {
        "Enter" => Key::Return,
        "Backspace" => Key::Backspace,
        "Tab" => Key::Tab,
        "Escape" => Key::Escape,
        " " | "Space" => Key::Space,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        "Shift" => Key::Shift,
        "Control" => Key::Control,
        "Alt" => Key::Alt,
        "Meta" => Key::Meta,
        "CapsLock" => Key::CapsLock,
        "Delete" => Key::Delete,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        k if k.chars().count() == 1 => Key::Unicode(k.chars().next()?.to_lowercase().next()?),
        _ => return None,
    })
}

pub fn input(data: &Value) {
    let mut st = STATE.lock();
    if !st.active || !st.owner_remote {
        return;
    }
    let Some(kind) = data["type"].as_str() else { return };
    let b = bounds(&st);
    match kind {
        "mousemove" | "mousedown" | "mouseup" | "click" => {
            let Some(p) = valid_point(data) else { return };
            let button = map_button(data["button"].as_i64().unwrap_or(0));
            let x = b.x + ((p.x * b.w as f64).round() as i32).clamp(0, b.w - 1);
            let y = b.y + ((p.y * b.h as f64).round() as i32).clamp(0, b.h - 1);
            st.move_guard = Some((p, Instant::now() + Duration::from_millis(90)));
            inject(Input::Move(x, y));
            match kind {
                "mousedown" => {
                    st.injection_until = Some(Instant::now() + Duration::from_millis(180));
                    inject(Input::Button(button, Direction::Press));
                }
                "mouseup" => inject(Input::Button(button, Direction::Release)),
                "click" => {
                    st.injection_until = Some(Instant::now() + Duration::from_millis(180));
                    inject(Input::Button(button, Direction::Click));
                }
                _ => {}
            }
        }
        "keydown" | "keyup" => {
            let Some(key) = data["key"].as_str().filter(|k| k.chars().count() <= 32) else { return };
            if let Some(k) = map_key(key) {
                inject(Input::Key(k, if kind == "keydown" { Direction::Press } else { Direction::Release }));
            }
        }
        "scroll" => {
            let dx = data["deltaX"].as_f64().unwrap_or(0.0).clamp(-1000.0, 1000.0);
            let dy = data["deltaY"].as_f64().unwrap_or(0.0).clamp(-1000.0, 1000.0);
            // Wheel deltas arrive in pixels (~100 per notch); enigo scrolls in notches.
            let to_notch = |d: f64| {
                if d == 0.0 {
                    0
                } else if d > 0.0 {
                    ((d / 100.0).round() as i32).clamp(1, 10)
                } else {
                    -((-d / 100.0).round() as i32).clamp(1, 10)
                }
            };
            inject(Input::Scroll(to_notch(dx), to_notch(dy)));
        }
        _ => {}
    }
}
