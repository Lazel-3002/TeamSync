//! Remote control of the shared desktop (replaces robotjs + the cursor
//! overlay logic of the old main.js).
//!
//! Ownership model: while a session is active either the person sharing
//! ("host") or the controller ("remote") drives the real cursor. The other
//! side is drawn as a virtual cursor on a click-through overlay that is
//! excluded from screen capture. Any physical mouse click by the host takes
//! control back immediately; whatever the controller still holds down is
//! released then, or Shift would stay stuck on the host's machine.
//!
//! All coordinates are physical pixels (the process is per-monitor DPI
//! aware), so Windows scaling does not shift clicks. Control is refused while
//! only a window or a tab is shared: the clicks would land on the whole
//! screen, which the controller cannot see.

use enigo::{Axis, Button, Direction, Enigo, Key, Keyboard, Mouse, Settings};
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

#[derive(Clone, Copy, Debug, PartialEq)]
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
    /// The shared monitor; `None` = not known, the primary one is used.
    bounds: Option<Bounds>,
    /// A window or a browser tab is shared.
    window_share: bool,
    held_keys: Vec<Key>,
    held_buttons: Vec<Button>,
}

static STATE: Mutex<State> = Mutex::new(State {
    active: false,
    owner_remote: false,
    participant: None,
    host_point: None,
    injection_until: None,
    move_guard: None,
    bounds: None,
    window_share: false,
    held_keys: Vec::new(),
    held_buttons: Vec::new(),
});
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);
static INPUT: Mutex<Option<mpsc::Sender<Input>>> = Mutex::new(None);

enum Input {
    Move(i32, i32),
    Button(Button, Direction),
    Key(Key, Direction),
    Scroll(i32, i32),
    /// Answered when everything before it has been injected.
    Flush(mpsc::Sender<()>),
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
                Input::Move(x, y) => {
                    move_cursor(&mut enigo, x, y);
                    Ok(())
                }
                Input::Button(b, d) => enigo.button(b, d),
                Input::Key(k, d) => enigo.key(k, d),
                Input::Scroll(dx, dy) => {
                    let r1 = if dx != 0 { enigo.scroll(dx, Axis::Horizontal) } else { Ok(()) };
                    let r2 = if dy != 0 { enigo.scroll(dy, Axis::Vertical) } else { Ok(()) };
                    r1.and(r2)
                }
                Input::Flush(done) => {
                    let _ = done.send(());
                    Ok(())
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

/// Releases every key and button the controller pressed but did not release.
fn release_held(st: &mut State) {
    for k in st.held_keys.drain(..) {
        inject(Input::Key(k, Direction::Release));
    }
    for b in st.held_buttons.drain(..) {
        inject(Input::Button(b, Direction::Release));
    }
}

/// Before the process exits: the releases above must have reached Windows.
pub fn shutdown() {
    set_enabled(false);
    let (tx, rx) = mpsc::channel();
    inject(Input::Flush(tx));
    let _ = rx.recv_timeout(Duration::from_millis(500));
}

/// `SendInput` coordinate (0..65536 over the virtual desktop) that Windows
/// maps back to exactly `offset`.
fn absolute(offset: i32, size: i32) -> i32 {
    let size = size.max(1) as i64;
    (((offset.clamp(0, size as i32 - 1) as i64) * 65536 + size - 1) / size) as i32
}

/// enigo only knows the primary monitor.
#[cfg(windows)]
fn move_cursor(_enigo: &mut Enigo, x: i32, y: i32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: absolute(x - vx, vw),
                    dy: absolute(y - vy, vh),
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    ..Default::default()
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn move_cursor(enigo: &mut Enigo, x: i32, y: i32) {
    let _ = enigo.move_mouse(x, y, enigo::Coordinate::Abs);
}

/// Monitors in the order screen capture numbers them (`screen:<n>:0`).
#[cfg(windows)]
fn monitors() -> Vec<(u32, Bounds)> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::*;
    let mut out = Vec::new();
    for i in 0..32 {
        let mut dev = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe {
            if !EnumDisplayDevicesW(PCWSTR::null(), i, &mut dev, 0).as_bool() {
                break;
            }
            if !dev.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) {
                continue;
            }
            if !EnumDisplaySettingsExW(PCWSTR(dev.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode, ENUM_DISPLAY_SETTINGS_FLAGS(0)).as_bool() {
                continue;
            }
            let pos = mode.Anonymous1.Anonymous2.dmPosition;
            out.push((i, Bounds { x: pos.x, y: pos.y, w: mode.dmPelsWidth.max(1) as i32, h: mode.dmPelsHeight.max(1) as i32 }));
        }
    }
    out
}

#[cfg(not(windows))]
fn monitors() -> Vec<(u32, Bounds)> {
    Vec::new()
}

/// The monitor behind a capture track: by its number, else by its size when
/// only one monitor has it.
fn shared_monitor(list: &[(u32, Bounds)], label: &str, w: f64, h: f64) -> Option<Bounds> {
    let number = label.strip_prefix("screen:").and_then(|r| r.split(':').next()).and_then(|n| n.parse::<u32>().ok());
    if let Some((_, b)) = number.and_then(|n| list.iter().find(|(i, _)| *i == n)) {
        return Some(*b);
    }
    let mut same = list.iter().filter(|(_, b)| b.w as f64 == w && b.h as f64 == h);
    match (same.next(), same.next()) {
        (Some((_, b)), None) => Some(*b),
        _ => None,
    }
}

/// What is being shared right now: `monitor`, `window` or `browser` with the
/// capture track's label and size; anything else = nothing is shared.
/// True = a whole screen, remote control is allowed.
pub fn set_share_target(surface: &str, label: &str, w: f64, h: f64) -> bool {
    let whole = surface == "monitor";
    let was_active = {
        let mut st = STATE.lock();
        st.window_share = matches!(surface, "window" | "browser");
        st.bounds = if whole { shared_monitor(&monitors(), label, w, h) } else { None };
        st.window_share && st.active
    };
    if was_active {
        kill();
    }
    whole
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

/// The virtual cursor. `active` is the controller's badge next to the real one.
fn overlay_show(b: Bounds, point: Pt, label: String, profile: Value, active: Option<(Pt, Value)>) {
    let Some(app) = APP.lock().clone() else { return };
    let app2 = app.clone();
    // Window creation must happen on the main thread.
    let _ = app.run_on_main_thread(move || {
        let fresh = app2.get_webview_window(crate::wins::CURSOR).is_none();
        let Ok(w) = crate::wins::create_cursor_overlay(&app2, b.x, b.y, b.w as u32, b.h as u32) else { return };
        let moved = w.outer_position().is_ok_and(|p| p.x != b.x || p.y != b.y);
        let resized = w.outer_size().is_ok_and(|s| s.width != b.w as u32 || s.height != b.h as u32);
        if moved || resized {
            let _ = w.set_position(tauri::PhysicalPosition::new(b.x, b.y));
            let _ = w.set_size(tauri::PhysicalSize::new(b.w as u32, b.h as u32));
        }
        // The page draws in CSS pixels: physical pixels divided by the monitor's scaling.
        let scale = w.scale_factor().unwrap_or(1.0).max(0.1);
        let css = |p: Pt| ((p.x * b.w as f64 / scale).round() as i64, (p.y * b.h as f64 / scale).round() as i64);
        let (x, y) = css(point);
        let badge = active.map(|(p, mut v)| {
            let (ax, ay) = css(p);
            if let Some(o) = v.as_object_mut() {
                o.insert("x".into(), json!(ax));
                o.insert("y".into(), json!(ay));
            }
            v
        });
        let _ = w.emit("cursor-overlay-update", json!({ "visible": true, "x": x, "y": y, "label": label, "profile": profile, "activeProfile": badge }));
        crate::wins::show_inactive(&w);
        if fresh {
            // Sayfa henüz yüklenmedi, ilk konum kaybolur: yüklenince yeniden çiz.
            std::thread::spawn(|| {
                for ms in [400, 1200] {
                    std::thread::sleep(Duration::from_millis(ms));
                    render(&STATE.lock());
                }
            });
        }
    });
}

fn render(st: &State) {
    if !st.active {
        overlay_hide();
        return;
    }
    let b = bounds(st);
    if st.owner_remote {
        // The controller moves the real cursor; draw the host's passive pointer.
        let active = st.participant.as_ref().map(|p| (p.point, profile(&p.label, &p.avatar)));
        match st.host_point {
            Some(p) => overlay_show(b, p, "Paylaşan".into(), Value::Null, active),
            None => overlay_hide(),
        }
    } else {
        match &st.participant {
            Some(p) => overlay_show(b, p.point, p.label.clone(), profile(&p.label, &p.avatar), None),
            None => overlay_hide(),
        }
    }
}

/// Returns whether a session is active now (refused for a window share).
pub fn set_enabled(active: bool) -> bool {
    let mut st = STATE.lock();
    release_held(&mut st);
    let active = active && !st.window_share;
    st.active = active;
    st.owner_remote = false;
    st.participant = None;
    let b = bounds(&st);
    st.host_point = Some(normalized_cursor(b));
    crate::hooks::set_mouse_hook(active);
    crate::hooks::set_kill_switch(active);
    if !active {
        overlay_hide();
    }
    active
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
        release_held(&mut st);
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
    release_held(&mut st);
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
        "Insert" => Key::Insert,
        "PrintScreen" => Key::PrintScr,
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
                    if !st.held_buttons.contains(&button) {
                        st.held_buttons.push(button);
                    }
                }
                "mouseup" => {
                    inject(Input::Button(button, Direction::Release));
                    st.held_buttons.retain(|b| *b != button);
                }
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
                st.held_keys.retain(|h| *h != k);
                if kind == "keydown" {
                    st.held_keys.push(k);
                    inject(Input::Key(k, Direction::Press));
                } else {
                    inject(Input::Key(k, Direction::Release));
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_coordinates_are_exact() {
        for size in [1366, 1920, 2560, 3840, 5760, 7680] {
            for x in [0, 1, 2, 683, size / 2, size - 2, size - 1] {
                let n = absolute(x, size) as i64;
                assert!(n < 65536);
                assert_eq!(n * size as i64 / 65536, x as i64, "{x} of {size}");
            }
        }
    }

    #[test]
    fn shared_monitor_by_number_or_size() {
        let a = Bounds { x: 0, y: 0, w: 1920, h: 1080 };
        let b = Bounds { x: -2560, y: 0, w: 2560, h: 1440 };
        let list = [(0, a), (3, b)];
        assert_eq!(shared_monitor(&list, "screen:3:0", 1280.0, 720.0), Some(b));
        assert_eq!(shared_monitor(&list, "Screen 2", 2560.0, 1440.0), Some(b));
        assert_eq!(shared_monitor(&list, "screen:7:0", 1280.0, 720.0), None);
        assert_eq!(shared_monitor(&[(0, a), (1, a)], "", 1920.0, 1080.0), None, "ambiguous");
    }

    /// Runs against the global state but injects nothing: no input thread.
    #[test]
    fn held_input_and_window_shares() {
        let (tx, rx) = mpsc::channel();
        *INPUT.lock() = Some(tx);
        let drain = || rx.try_iter().map(|i| match i {
            Input::Key(k, d) => format!("{k:?} {d:?}"),
            Input::Button(b, d) => format!("{b:?} {d:?}"),
            Input::Move(..) => "move".into(),
            _ => "?".into(),
        }).collect::<Vec<String>>();
        assert!(set_enabled(true));
        set_owner("remote");
        input(&json!({ "type": "keydown", "key": "Shift" }));
        input(&json!({ "type": "keydown", "key": "a" }));
        input(&json!({ "type": "keyup", "key": "a" }));
        input(&json!({ "type": "mousedown", "x": 0.5, "y": 0.5, "button": 0 }));
        assert_eq!(drain(), ["Shift Press", "Unicode('a') Press", "Unicode('a') Release", "move", "Left Press"]);
        set_owner("host");
        assert_eq!(drain(), ["Shift Release", "Left Release"]);
        // Nothing is injected while the host has control.
        input(&json!({ "type": "keydown", "key": "b" }));
        assert!(drain().is_empty());
        // Ends with the session as well.
        set_owner("remote");
        input(&json!({ "type": "keydown", "key": "Insert" }));
        assert!(!set_enabled(false));
        assert_eq!(drain(), ["Insert Press", "Insert Release"]);
        // A window share refuses control and ends a running session.
        assert!(set_enabled(true));
        assert!(!set_share_target("window", "window:123:0", 800.0, 600.0));
        assert!(!STATE.lock().active);
        assert!(!set_enabled(true));
        assert!(set_share_target("monitor", "screen:0:0", 1.0, 1.0));
        assert!(set_enabled(true));
        set_share_target("", "", 0.0, 0.0);
        set_enabled(false);
        *INPUT.lock() = None;
    }
}
