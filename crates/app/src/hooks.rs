//! System-wide keyboard/mouse hooks (replaces `globalShortcut` and
//! `uiohook-napi`).
//!
//! * Push-to-talk: the configured accelerator fires `ptt-trigger` on press
//!   (and auto-repeat) and `ptt-release` on release — release now also works
//!   while the app is in the background. Unlike `globalShortcut` the key is
//!   observed, not swallowed, so typing in other apps keeps working.
//! * Remote-control kill switch: Ctrl+X twice within 1.5 s ends a session.
//! * Local mouse activity during a remote-control session hands control back
//!   to the person sharing (see `remote`).

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

static APP: Mutex<Option<AppHandle>> = Mutex::new(None);
static PTT: Mutex<Option<Accel>> = Mutex::new(None);
static PTT_DOWN: AtomicBool = AtomicBool::new(false);
static KILL_ARMED: AtomicBool = AtomicBool::new(false);
static KILL_LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static MOUSE_WANTED: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

pub fn init(app: AppHandle) {
    *APP.lock() = Some(app);
    #[cfg(windows)]
    imp::start_thread();
}

fn emit(event: &str) {
    if let Some(app) = APP.lock().as_ref() {
        crate::wins::emit_main(app, event, ());
    }
}

/// Registers the push-to-talk key; an invalid accelerator falls back to Space.
pub fn register_ptt(accel: &str) {
    let parsed = parse_accelerator(accel).or_else(|| {
        eprintln!("PTT shortcut could not be registered, using Space: {accel}");
        parse_accelerator("Space")
    });
    *PTT.lock() = parsed;
    PTT_DOWN.store(false, Ordering::SeqCst);
}

pub fn unregister_ptt() {
    *PTT.lock() = None;
    if PTT_DOWN.swap(false, Ordering::SeqCst) {
        emit("ptt-release");
    }
}

pub fn set_kill_switch(armed: bool) {
    KILL_ARMED.store(armed, Ordering::SeqCst);
    *KILL_LAST.lock() = None;
}

/// Turns the low-level mouse hook on only while it is needed (it sits in the
/// path of every mouse event on the system).
pub fn set_mouse_hook(on: bool) {
    MOUSE_WANTED.store(on, Ordering::SeqCst);
    #[cfg(windows)]
    imp::wake();
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_APP_SYNC: u32 = WM_APP + 1;

    fn down(vk: u16) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let info = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let msg = wp.0 as u32;
            let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let vk = info.vkCode;
            let ctrl = down(VK_CONTROL.0);
            let alt = down(VK_MENU.0);
            let shift = down(VK_SHIFT.0);
            let win = down(VK_LWIN.0) || down(VK_RWIN.0);

            if let Some(p) = *PTT.lock() {
                if vk == p.vk {
                    if is_down && ctrl == p.ctrl && alt == p.alt && shift == p.shift && win == p.win {
                        PTT_DOWN.store(true, Ordering::SeqCst);
                        emit("ptt-trigger");
                    } else if is_up && PTT_DOWN.swap(false, Ordering::SeqCst) {
                        emit("ptt-release");
                    }
                }
            }

            // Ctrl+X twice (kill switch) — injected keys count too, which
            // errs on the safe side: the controller can only end the session.
            if is_down && vk == 'X' as u32 && ctrl && KILL_ARMED.load(Ordering::SeqCst) {
                let now = std::time::Instant::now();
                let mut last = KILL_LAST.lock();
                if last.is_some_and(|t| now.duration_since(t).as_millis() <= 1500) {
                    *last = None;
                    drop(last);
                    eprintln!("remote control: closed with the Ctrl+X x2 kill switch");
                    crate::remote::kill();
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
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => crate::remote::local_mouse_down(),
                    WM_MOUSEMOVE => crate::remote::local_mouse_move(),
                    _ => {}
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }

    pub fn start_thread() {
        let _ = std::thread::Builder::new().name("input-hooks".into()).spawn(|| unsafe {
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0).ok();
            if kb.is_none() {
                eprintln!("keyboard hook could not be installed; push-to-talk works only while focused");
            }
            let mut mouse: Option<HHOOK> = None;
            let mut msg = MSG::default();
            loop {
                let want = MOUSE_WANTED.load(Ordering::SeqCst);
                if want && mouse.is_none() {
                    mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0).ok();
                } else if !want {
                    if let Some(h) = mouse.take() {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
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
}
