//! System-wide keyboard/mouse hooks (replaces `globalShortcut` and
//! `uiohook-napi`).
//!
//! * Push-to-talk: the first press emits `ptt-trigger`, the release
//!   `ptt-release`, both with `{source: "hook"}` and also while the app is in
//!   the background. Unlike `globalShortcut` the key is observed, not
//!   swallowed, so typing in other apps keeps working. Keys are matched by
//!   position (`KeyboardEvent.code`); extra modifiers do not matter, so
//!   talking works while running or crouching in a game.
//! * Remote-control kill switch: Ctrl+X twice within 1.5 s ends a session.
//! * Local mouse activity during a remote-control session hands control back
//!   to the person sharing (see `remote`).
//!
//! Both hooks share one thread and are installed only while needed. Their
//! callbacks only look at the event; everything else happens on a worker
//! thread, because Windows silently removes a hook that answers too slowly.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use tauri::AppHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Accel {
    pub vk: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// Parses an Electron accelerator ("CommandOrControl+Shift+K", "Space", "F13", "num5").
pub fn parse_accelerator(s: &str) -> Option<Accel> {
    let mut a = Accel::default();
    let parts: Vec<&str> = s.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    // "+" itself as a key ("Shift++") is not produced by the UI; ignore it.
    let (key, mods) = parts.split_last()?;
    for m in mods {
        match m.to_ascii_lowercase().as_str() {
            "commandorcontrol" | "cmdorctrl" | "control" | "ctrl" | "command" | "cmd" => a.ctrl = true,
            "alt" | "option" | "altgr" => a.alt = true,
            "shift" => a.shift = true,
            "super" | "meta" => a.win = true,
            _ => return None,
        }
    }
    a.vk = key_vk(key)?;
    Some(a)
}

fn key_vk(key: &str) -> Option<u32> {
    let k = key.to_ascii_lowercase();
    if key.len() == 1 {
        let c = key.chars().next()?.to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            return Some(c as u32);
        }
        return Some(match c {
            '-' => 0xBD,
            '=' => 0xBB,
            '[' => 0xDB,
            ']' => 0xDD,
            '\\' => 0xDC,
            ';' => 0xBA,
            '\'' => 0xDE,
            ',' => 0xBC,
            '.' => 0xBE,
            '/' => 0xBF,
            '`' => 0xC0,
            _ => return None,
        });
    }
    if let Some(n) = k.strip_prefix("num") {
        if let Ok(d) = n.parse::<u32>() {
            if d <= 9 {
                return Some(0x60 + d);
            }
        }
    }
    if let Some(n) = k.strip_prefix('f') {
        if let Ok(d) = n.parse::<u32>() {
            if (1..=24).contains(&d) {
                return Some(0x70 + d - 1);
            }
        }
    }
    Some(match k.as_str() {
        "space" => 0x20,
        "escape" | "esc" => 0x1B,
        "return" | "enter" => 0x0D,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "capslock" => 0x14,
        _ => return None,
    })
}

/// Scan code (set 1) of a `KeyboardEvent.code`; true = extended key.
fn code_scan(code: &str) -> Option<(u32, bool)> {
    const LETTERS: [u32; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11,
        0x2D, 0x15, 0x2C,
    ];
    const NUMPAD: [u32; 10] = [0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49];
    let one = |prefix: &str| code.strip_prefix(prefix).filter(|r| r.len() == 1).and_then(|r| r.bytes().next());
    if let Some(c @ b'A'..=b'Z') = one("Key") {
        return Some((LETTERS[(c - b'A') as usize], false));
    }
    if let Some(d @ b'0'..=b'9') = one("Digit") {
        return Some((if d == b'0' { 0x0B } else { (d - b'0') as u32 + 1 }, false));
    }
    if let Some(d @ b'0'..=b'9') = one("Numpad") {
        return Some((NUMPAD[(d - b'0') as usize], false));
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return Some((
            match n {
                1..=10 => 0x3A + n,
                11 | 12 => 0x57 + n - 11,
                13..=23 => 0x64 + n - 13,
                24 => 0x76,
                _ => return None,
            },
            false,
        ));
    }
    Some(match code {
        "Space" => (0x39, false),
        "Enter" => (0x1C, false),
        "NumpadEnter" => (0x1C, true),
        "Tab" => (0x0F, false),
        "Backspace" => (0x0E, false),
        "Escape" => (0x01, false),
        "Delete" => (0x53, true),
        "Insert" => (0x52, true),
        "Home" => (0x47, true),
        "End" => (0x4F, true),
        "PageUp" => (0x49, true),
        "PageDown" => (0x51, true),
        "ArrowUp" => (0x48, true),
        "ArrowDown" => (0x50, true),
        "ArrowLeft" => (0x4B, true),
        "ArrowRight" => (0x4D, true),
        "Minus" => (0x0C, false),
        "Equal" => (0x0D, false),
        "BracketLeft" => (0x1A, false),
        "BracketRight" => (0x1B, false),
        "Backslash" => (0x2B, false),
        "IntlBackslash" => (0x56, false),
        "Semicolon" => (0x27, false),
        "Quote" => (0x28, false),
        "Comma" => (0x33, false),
        "Period" => (0x34, false),
        "Slash" => (0x35, false),
        "Backquote" => (0x29, false),
        "CapsLock" => (0x3A, false),
        "NumLock" => (0x45, true),
        "ScrollLock" => (0x46, false),
        "PrintScreen" => (0x37, true),
        "NumpadMultiply" => (0x37, false),
        "NumpadAdd" => (0x4E, false),
        "NumpadSubtract" => (0x4A, false),
        "NumpadDecimal" => (0x53, false),
        "NumpadDivide" => (0x35, true),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Scan(u32, bool),
    Vk(u32),
}

/// A keyboard event as the hook sees it.
#[derive(Clone, Copy, Debug, Default)]
struct KeyEvent {
    vk: u32,
    scan: u32,
    extended: bool,
    down: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
}

#[derive(Clone, Copy, Debug)]
struct Ptt {
    trigger: Trigger,
    need: Accel,
    /// Virtual key while held, 0 otherwise.
    held_vk: u32,
}

impl Ptt {
    fn new(accel: &str, binding: Option<&Value>) -> Option<Self> {
        if let Some(b) = binding {
            if let Some((scan, ext)) = b["code"].as_str().and_then(code_scan) {
                let on = |k: &str| b[k].as_bool().unwrap_or(false);
                let need = Accel { vk: 0, ctrl: on("ctrl"), alt: on("alt"), shift: on("shift"), win: false };
                return Some(Ptt { trigger: Trigger::Scan(scan, ext), need, held_vk: 0 });
            }
        }
        let need = parse_accelerator(accel)?;
        Some(Ptt { trigger: Trigger::Vk(need.vk), need, held_vk: 0 })
    }

    /// `Some(true)` = pressed, `Some(false)` = released, `None` = nothing new
    /// (another key, auto-repeat, a required modifier is missing).
    fn on_key(&mut self, e: &KeyEvent) -> Option<bool> {
        let hit = match self.trigger {
            Trigger::Scan(s, x) => e.scan == s && e.extended == x,
            Trigger::Vk(v) => e.vk == v,
        };
        if !hit {
            return None;
        }
        if !e.down {
            return (std::mem::replace(&mut self.held_vk, 0) != 0).then_some(false);
        }
        let n = self.need;
        // Fazladan basılı değiştirici engel değil: oyunda Shift ile koşarken de konuşulur.
        if self.held_vk != 0 || (n.ctrl && !e.ctrl) || (n.alt && !e.alt) || (n.shift && !e.shift) || (n.win && !e.win) {
            return None;
        }
        self.held_vk = e.vk.max(1);
        Some(true)
    }
}

enum Event {
    Ptt(bool),
    Kill,
    MouseDown,
    MouseMove,
}

static PTT: Mutex<Option<Ptt>> = Mutex::new(None);
static KILL_ARMED: AtomicBool = AtomicBool::new(false);
static KILL_LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static MOUSE_WANTED: AtomicBool = AtomicBool::new(false);
static MOVE_QUEUED: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static EVENTS: Mutex<Option<mpsc::Sender<Event>>> = Mutex::new(None);

pub fn init(app: AppHandle) {
    let (tx, rx) = mpsc::channel();
    *EVENTS.lock() = Some(tx);
    let _ = std::thread::Builder::new().name("input-events".into()).spawn(move || run_events(app, rx));
    #[cfg(windows)]
    imp::start_thread();
}

fn post(e: Event) {
    if let Some(tx) = EVENTS.lock().as_ref() {
        let _ = tx.send(e);
    }
}

fn run_events(app: AppHandle, rx: mpsc::Receiver<Event>) {
    let emit = |down: bool| {
        crate::wins::emit_main(&app, if down { "ptt-trigger" } else { "ptt-release" }, json!({ "source": "hook" }));
    };
    let mut talking = false;
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(400)) {
            Ok(Event::Ptt(down)) => {
                talking = down;
                emit(down);
            }
            Ok(Event::Kill) => {
                eprintln!("remote control: closed with the Ctrl+X x2 kill switch");
                crate::remote::kill();
            }
            Ok(Event::MouseDown) => crate::remote::local_mouse_down(),
            Ok(Event::MouseMove) => {
                MOVE_QUEUED.store(false, Ordering::SeqCst);
                crate::remote::local_mouse_move();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        // Kilit ekranı ya da UAC penceresi "bırakma" olayını yutabilir; mikrofon açık kalmasın.
        if talking && key_up_missed() {
            talking = false;
            emit(false);
        }
    }
}

fn key_up_missed() -> bool {
    let mut guard = PTT.lock();
    let Some(p) = guard.as_mut().filter(|p| p.held_vk != 0) else { return false };
    #[cfg(windows)]
    let held = imp::down(p.held_vk as u16);
    #[cfg(not(windows))]
    let held = true;
    if !held {
        p.held_vk = 0;
    }
    !held
}

fn replace_ptt(next: Option<Ptt>) {
    let old = std::mem::replace(&mut *PTT.lock(), next);
    if old.is_some_and(|p| p.held_vk != 0) {
        post(Event::Ptt(false));
    }
    sync();
}

/// Registers the push-to-talk key: `binding` is `{code, ctrl, alt, shift}`; a
/// key without a known position uses the accelerator, an invalid one Space.
pub fn register_ptt(accel: &str, binding: Option<&Value>) {
    let ptt = Ptt::new(accel, binding).or_else(|| {
        eprintln!("PTT shortcut could not be registered, using Space: {accel}");
        Ptt::new("Space", None)
    });
    replace_ptt(ptt);
}

pub fn unregister_ptt() {
    replace_ptt(None);
}

pub fn set_kill_switch(armed: bool) {
    KILL_ARMED.store(armed, Ordering::SeqCst);
    *KILL_LAST.lock() = None;
    sync();
}

/// The mouse hook sits in the path of every mouse event on the system.
pub fn set_mouse_hook(on: bool) {
    MOUSE_WANTED.store(on, Ordering::SeqCst);
    sync();
}

fn sync() {
    #[cfg(windows)]
    imp::wake();
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MapVirtualKeyW, MAPVK_VK_TO_VSC_EX, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_APP_SYNC: u32 = WM_APP + 1;

    pub fn down(vk: u16) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let info = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let msg = wp.0 as u32;
            let mut e = KeyEvent {
                vk: info.vkCode,
                scan: info.scanCode & 0xFF,
                extended: info.flags.contains(LLKHF_EXTENDED),
                down: msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN,
                ctrl: down(VK_CONTROL.0),
                alt: down(VK_MENU.0),
                shift: down(VK_SHIFT.0),
                win: down(VK_LWIN.0) || down(VK_RWIN.0),
            };
            // Programs that inject keys often leave the scan code empty.
            if e.scan == 0 {
                let vsc = MapVirtualKeyW(e.vk, MAPVK_VK_TO_VSC_EX);
                e.scan = vsc & 0xFF;
                e.extended = vsc & 0xFF00 != 0;
            }
            let change = PTT.lock().as_mut().and_then(|p| p.on_key(&e));
            if let Some(pressed) = change {
                post(Event::Ptt(pressed));
            }

            // Ctrl+X twice (kill switch) — injected keys count too, which
            // errs on the safe side: the controller can only end the session.
            if e.down && e.vk == 'X' as u32 && e.ctrl && KILL_ARMED.load(Ordering::SeqCst) {
                let now = std::time::Instant::now();
                let mut last = KILL_LAST.lock();
                if last.is_some_and(|t| now.duration_since(t).as_millis() <= 1500) {
                    *last = None;
                    post(Event::Kill);
                } else {
                    *last = Some(now);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }

    unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
            // Ignore events injected by the remote controller.
            if info.flags & LLMHF_INJECTED == 0 {
                match wp.0 as u32 {
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => post(Event::MouseDown),
                    WM_MOUSEMOVE if !MOVE_QUEUED.swap(true, Ordering::SeqCst) => post(Event::MouseMove),
                    _ => {}
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }

    fn install(want: bool, hook: &mut Option<HHOOK>, id: WINDOWS_HOOK_ID, proc: HOOKPROC) {
        if want && hook.is_none() {
            *hook = unsafe { SetWindowsHookExW(id, proc, None, 0) }.ok();
            if hook.is_none() {
                eprintln!("input hook could not be installed; push-to-talk works only while focused");
            }
        } else if !want {
            if let Some(h) = hook.take() {
                let _ = unsafe { UnhookWindowsHookEx(h) };
            }
        }
    }

    pub fn start_thread() {
        let _ = std::thread::Builder::new().name("input-hooks".into()).spawn(|| unsafe {
            let mut msg = MSG::default();
            // İleti kuyruğu ilk çağrıda oluşur; wake() ondan önce bir şey gönderemez.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let (mut kb, mut mouse) = (None, None);
            loop {
                let keys = PTT.lock().is_some() || KILL_ARMED.load(Ordering::SeqCst);
                install(keys, &mut kb, WH_KEYBOARD_LL, Some(kb_proc));
                install(MOUSE_WANTED.load(Ordering::SeqCst), &mut mouse, WH_MOUSE_LL, Some(mouse_proc));
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    break;
                }
                if msg.message == WM_APP_SYNC {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    pub fn wake() {
        let tid = HOOK_THREAD.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_APP_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accelerators() {
        assert_eq!(parse_accelerator("Space").unwrap().vk, 0x20);
        let a = parse_accelerator("CommandOrControl+Shift+K").unwrap();
        assert!(a.ctrl && a.shift && !a.alt && a.vk == 'K' as u32);
        assert_eq!(parse_accelerator("F13").unwrap().vk, 0x7C);
        assert_eq!(parse_accelerator("num5").unwrap().vk, 0x65);
        assert!(parse_accelerator("Hyper+Q").is_none());
    }

    fn key(scan: u32, down: bool) -> KeyEvent {
        KeyEvent { vk: 0x41, scan, down, ..Default::default() }
    }

    #[test]
    fn ptt_press_and_release() {
        let mut p = Ptt::new("K", Some(&json!({ "code": "KeyV", "ctrl": false, "alt": false, "shift": false }))).unwrap();
        assert_eq!(p.on_key(&key(0x30, true)), None, "another key");
        // Shift, Ctrl, Alt may be held for the game.
        let held = KeyEvent { shift: true, ctrl: true, alt: true, ..key(0x2F, true) };
        assert_eq!(p.on_key(&held), Some(true));
        assert_eq!(p.on_key(&held), None, "auto-repeat");
        assert_eq!(p.on_key(&key(0x2F, false)), Some(false));
        assert_eq!(p.on_key(&key(0x2F, false)), None);
    }

    #[test]
    fn ptt_required_modifiers_and_positions() {
        let mut p = Ptt::new("", Some(&json!({ "code": "NumpadEnter", "ctrl": true }))).unwrap();
        assert_eq!(p.on_key(&KeyEvent { extended: true, ..key(0x1C, true) }), None, "Ctrl is missing");
        assert_eq!(p.on_key(&KeyEvent { ctrl: true, ..key(0x1C, true) }), None, "the main Enter key");
        assert_eq!(p.on_key(&KeyEvent { ctrl: true, extended: true, ..key(0x1C, true) }), Some(true));
        // Ctrl is released first: the key release still ends talking.
        assert_eq!(p.on_key(&KeyEvent { extended: true, ..key(0x1C, false) }), Some(false));
        // Unknown position: accelerator; invalid accelerator: nothing (caller uses Space).
        assert_eq!(Ptt::new("Shift+K", Some(&json!({ "code": "Lang1" }))).unwrap().trigger, Trigger::Vk('K' as u32));
        assert!(Ptt::new("Hyper+Q", None).is_none());
    }

    #[test]
    fn positions_are_unique() {
        let mut seen = std::collections::HashSet::new();
        let mut names: Vec<String> = ('A'..='Z').map(|c| format!("Key{c}")).collect();
        names.extend((0..10).flat_map(|d| [format!("Digit{d}"), format!("Numpad{d}")]));
        names.extend((1..=24).map(|n| format!("F{n}")));
        names.extend(
            "Space Enter NumpadEnter Tab Backspace Escape Delete Insert Home End PageUp PageDown ArrowUp ArrowDown ArrowLeft ArrowRight Minus Equal BracketLeft BracketRight Backslash IntlBackslash Semicolon Quote Comma Period Slash Backquote CapsLock NumLock ScrollLock PrintScreen NumpadMultiply NumpadAdd NumpadSubtract NumpadDecimal NumpadDivide"
                .split(' ')
                .map(str::to_string),
        );
        for n in names {
            assert!(seen.insert(code_scan(&n).unwrap_or_else(|| panic!("{n}"))), "{n}");
        }
        assert_eq!(code_scan("F25"), None);
        assert_eq!(code_scan("KeyAB"), None);
    }
}
