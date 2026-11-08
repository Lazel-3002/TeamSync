//! Power management for voice sessions, idle time and lock/sleep events.
//!
//! While a voice session is active the system is kept from suspending the
//! app (the old `powerSaveBlocker` "prevent-app-suspension") and the app's own
//! process plus WebView2's renderer/audio processes run at above-normal
//! priority, so Windows 11 EcoQoS does not starve audio after alt+tab.

use parking_lot::Mutex;
use tauri::AppHandle;

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Power::*;
    use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub struct Blocker(pub HANDLE);
    unsafe impl Send for Blocker {}

    pub static REQUEST: Mutex<Option<Blocker>> = Mutex::new(None);
    pub static RAISED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    pub fn block_suspension(on: bool) {
        unsafe {
            let mut guard = REQUEST.lock();
            if on {
                if guard.is_some() {
                    return;
                }
                let reason = REASON_CONTEXT {
                    Version: 0, // POWER_REQUEST_CONTEXT_VERSION
                    Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                    Reason: REASON_CONTEXT_0 {
                        SimpleReasonString: windows::core::PWSTR(w!("TeamSync voice session").as_ptr() as *mut _),
                    },
                };
                if let Ok(h) = PowerCreateRequest(&reason) {
                    let _ = PowerSetRequest(h, PowerRequestSystemRequired);
                    let _ = PowerSetRequest(h, PowerRequestExecutionRequired);
                    *guard = Some(Blocker(h));
                }
            } else if let Some(Blocker(h)) = guard.take() {
                let _ = PowerClearRequest(h, PowerRequestSystemRequired);
                let _ = PowerClearRequest(h, PowerRequestExecutionRequired);
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
    }

    fn set_priority(pid: u32, raise: bool) -> bool {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION, false, pid) else { return false };
            let class = if raise { ABOVE_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
            let ok = SetPriorityClass(h, class).is_ok();
            let _ = windows::Win32::Foundation::CloseHandle(h);
            ok
        }
    }

    /// Our process + WebView2 browser, renderer and audio-service processes.
    pub fn raise_priorities(raise: bool) {
        let mut raised = RAISED.lock();
        if raise {
            raised.clear();
            let me = std::process::id();
            if set_priority(me, true) {
                raised.push(me);
            }
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
            let Ok(mut sys) = System::new() else { return };
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
            );
            let is_ours = |mut pid: sysinfo::Pid| {
                for _ in 0..4 {
                    match sys.process(pid).and_then(|p| p.parent()) {
                        Some(parent) if parent.as_u32() == me => return true,
                        Some(parent) => pid = parent,
                        None => return false,
                    }
                }
                false
            };
            for (pid, p) in sys.processes() {
                if !p.name().to_string_lossy().eq_ignore_ascii_case("msedgewebview2.exe") || !is_ours(*pid) {
                    continue;
                }
                let cmd = p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" ");
                let wanted = cmd.contains("--type=renderer")
                    || (cmd.contains("--type=utility") && cmd.to_lowercase().contains("audio"))
                    || !cmd.contains("--type=");
                if wanted && set_priority(pid.as_u32(), true) {
                    raised.push(pid.as_u32());
                }
            }
        } else {
            for pid in raised.drain(..) {
                set_priority(pid, false);
            }
        }
    }

    pub fn idle_seconds() -> u64 {
        unsafe {
            let mut lii = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            if GetLastInputInfo(&mut lii).as_bool() {
                (GetTickCount().wrapping_sub(lii.dwTime) / 1000) as u64
            } else {
                0
            }
        }
    }

    pub fn on_battery() -> bool {
        unsafe {
            let mut s = SYSTEM_POWER_STATUS::default();
            GetSystemPowerStatus(&mut s).is_ok() && s.ACLineStatus == 0
        }
    }

    static APP: Mutex<Option<AppHandle>> = Mutex::new(None);

    fn forward(name: &str) {
        if let Some(app) = APP.lock().as_ref() {
            crate::wins::emit_main(app, "power-event", name.to_string());
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        const WTS_SESSION_LOCK: usize = 7;
        const WTS_SESSION_UNLOCK: usize = 8;
        match msg {
            WM_WTSSESSION_CHANGE => match wp.0 {
                WTS_SESSION_LOCK => forward("lock-screen"),
                WTS_SESSION_UNLOCK => forward("unlock-screen"),
                _ => {}
            },
            WM_POWERBROADCAST => match wp.0 as u32 {
                PBT_APMSUSPEND => forward("suspend"),
                PBT_APMRESUMEAUTOMATIC => forward("resume"),
                _ => {}
            },
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    /// A hidden top-level window receives session (lock) and power broadcasts.
    pub fn start_event_window(app: AppHandle) {
        *APP.lock() = Some(app);
        let _ = std::thread::Builder::new().name("power-events".into()).spawn(|| unsafe {
            let class = w!("TeamSyncPowerEvents");
            let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
            let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                return;
            };
            let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn block_suspension(_on: bool) {}
    pub fn raise_priorities(_raise: bool) {}
    pub fn idle_seconds() -> u64 {
        0
    }
    pub fn on_battery() -> bool {
        false
    }
    pub fn start_event_window(_app: AppHandle) {}
}

static ACTIVE: Mutex<bool> = Mutex::new(false);

pub fn set_voice_session(active: bool) {
    let mut cur = ACTIVE.lock();
    if *cur == active {
        return;
    }
    *cur = active;
    imp::block_suspension(active);
    // Enumerating processes takes a moment; keep it off the IPC thread.
    std::thread::spawn(move || imp::raise_priorities(active));
    eprintln!(
        "voice session {}",
        if active { "active: suspension blocked, priority raised" } else { "ended" }
    );
}

pub fn idle_seconds() -> u64 {
    imp::idle_seconds()
}

pub fn on_battery() -> bool {
    imp::on_battery()
}

pub fn start(app: AppHandle) {
    imp::start_event_window(app);
}
