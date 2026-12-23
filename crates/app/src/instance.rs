//! One running copy per profile.
//!
//! 1.x opened every further start in an empty `TeamSync-<pid>` profile, also
//! when `teamsync.lock` was stale and its PID belonged to another program. That
//! copy could not decrypt the shared device identity and replaced it: the
//! account was lost. Now the first instance holds a named mutex (it vanishes
//! with the process, so it cannot go stale); a further start brings that
//! window to the front, hands over its `teamsync://` link and exits.
//!
//! `teamsync.lock` is still written for 1.x, and read to notice a running 1.x:
//! only a live PID whose program is ours counts.

use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Claim {
    /// This process owns the profile.
    Primary,
    /// The running instance took over (window shown, link delivered).
    HandedOver,
    /// An instance holds the profile but does not answer.
    Stuck,
}

/// Short, stable name for a profile folder (pipe and mutex names).
pub fn profile_tag(base: &Path) -> String {
    use sha2::{Digest, Sha256};
    let norm = base.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    hex::encode(Sha256::digest(norm.as_bytes()))[..16].to_string()
}

pub fn read_lock(base: &Path) -> Option<u32> {
    std::fs::read_to_string(base.join("teamsync.lock")).ok()?.trim().parse().ok()
}

/// Programs that may own the lock: the installed app and `npm start` of 1.x.
fn is_our_image(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "teamsync.exe" | "electron.exe" | "skybuddi.exe")
}

/// The 1.x instance named in the lock file, if it is really running.
fn legacy_pid(base: &Path) -> Option<u32> {
    let pid = read_lock(base).filter(|p| *p != 0 && *p != std::process::id())?;
    imp::image_name(pid).filter(|n| is_our_image(n)).map(|_| pid)
}

#[cfg(windows)]
pub use imp::claim;

#[cfg(not(windows))]
pub fn claim(_base: &Path, _pipe: &str, _link: Option<&str>, _limit: std::time::Duration) -> Claim {
    Claim::Primary
}

#[cfg(not(windows))]
mod imp {
    pub fn image_name(_pid: u32) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    use windows::core::{BOOL, HSTRING, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, E_ACCESSDENIED, HANDLE, HWND, LPARAM, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        CreateMutexW, GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindowAsync, SW_RESTORE, SW_SHOW,
    };

    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    enum Lock {
        Mine(Option<Guard>),
        Taken,
    }

    fn lock(base: &Path) -> Lock {
        let name = HSTRING::from(format!("Local\\TeamSync-{}", profile_tag(base)));
        unsafe {
            match CreateMutexW(None, false, &name) {
                Ok(h) => {
                    let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                    let guard = Guard(h);
                    if exists {
                        Lock::Taken
                    } else {
                        Lock::Mine(Some(guard))
                    }
                }
                // Held by an instance running as administrator.
                Err(e) if e.code() == E_ACCESSDENIED => Lock::Taken,
                Err(_) => Lock::Mine(None),
            }
        }
    }

    /// File name of a running process; `None` when it has ended.
    pub fn image_name(pid: u32) -> Option<String> {
        unsafe {
            let h = Guard(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
            let mut code = 0u32;
            if GetExitCodeProcess(h.0, &mut code).is_ok() && code != STILL_ACTIVE.0 as u32 {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit(['\\', '/']).next().map(str::to_string)
        }
    }

    /// Decides who owns the profile. Waits while another instance is starting
    /// or shutting down (restart after an update), at most `limit`.
    pub fn claim(base: &Path, pipe: &str, link: Option<&str>, limit: Duration) -> Claim {
        let end = Instant::now() + limit;
        loop {
            match lock(base) {
                Lock::Mine(guard) => match legacy_pid(base) {
                    None => {
                        // Süreç bitene kadar açık kalır; bilerek bırakılmıyor.
                        std::mem::forget(guard);
                        return Claim::Primary;
                    }
                    Some(pid) => {
                        drop(guard);
                        let delivered = link.is_some_and(|l| tell_legacy(pipe, l));
                        if raise_window(pid) || delivered {
                            return Claim::HandedOver;
                        }
                    }
                },
                Lock::Taken => {
                    if tell(pipe, link) {
                        return Claim::HandedOver;
                    }
                }
            }
            if Instant::now() >= end {
                return Claim::Stuck;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Asks the running instance to show its window. True = it did.
    fn tell(pipe: &str, link: Option<&str>) -> bool {
        let Ok(mut f) = std::fs::OpenOptions::new().read(true).write(true).open(pipe) else { return false };
        unsafe {
            let _ = AllowSetForegroundWindow(u32::MAX);
        }
        if f.write_all(format!("{}\n", link.unwrap_or("show")).as_bytes()).is_err() {
            return false;
        }
        // Eşzamanlı okumanın zaman aşımı yok; yanıt vermeyen örnek için ayrı iş parçacığı.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 16];
            let n = f.read(&mut buf).unwrap_or(0);
            let _ = tx.send(buf[..n].starts_with(b"ok"));
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap_or(false)
    }

    /// 1.x reads until the other side closes and never answers.
    fn tell_legacy(pipe: &str, link: &str) -> bool {
        std::fs::OpenOptions::new().write(true).open(pipe).is_ok_and(|mut f| f.write_all(format!("{link}\n").as_bytes()).is_ok())
    }

    struct Search {
        pid: u32,
        found: Option<HWND>,
    }

    unsafe extern "system" fn on_window(hwnd: HWND, param: LPARAM) -> BOOL {
        let s = unsafe { &mut *(param.0 as *mut Search) };
        let mut pid = 0u32;
        let mut title = [0u16; 128];
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != s.pid {
            return true.into();
        }
        let n = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
        if String::from_utf16_lossy(&title[..n]).ends_with(" - P2P") {
            s.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }

    /// 1.x knows no "show" message: its window is raised from here.
    fn raise_window(pid: u32) -> bool {
        let mut s = Search { pid, found: None };
        unsafe {
            let _ = EnumWindows(Some(on_window), LPARAM(&mut s as *mut Search as isize));
            let Some(hwnd) = s.found else { return false };
            let _ = ShowWindowAsync(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(hwnd);
        }
        true
    }
}

/// Tells the user why nothing opens (an instance hangs).
pub fn report_stuck(turkish: bool) {
    let (title, text) = if turkish {
        ("Kankord", "Kankord zaten çalışıyor ama yanıt vermiyor. Görev Yöneticisi'nden TeamSync.exe'yi kapatıp yeniden deneyin.")
    } else {
        ("Kankord", "Kankord is already running but does not respond. End TeamSync.exe in the Task Manager and try again.")
    };
    eprintln!("{title}: {text}");
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND};
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;
    use std::time::Duration;

    #[test]
    fn stale_lock_of_another_program_is_ignored() {
        let d = TempDir::new("stale");
        // Bizim olmayan, gerçekten çalışan bir süreç: PID'in yeniden kullanılmış hâli.
        let mut other = std::process::Command::new("ping.exe").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::fs::write(d.0.join("teamsync.lock"), other.id().to_string()).unwrap();
        assert_eq!(imp::image_name(other.id()).unwrap().to_ascii_lowercase(), "ping.exe");
        assert_eq!(legacy_pid(&d.0), None);
        let claimed = claim(&d.0, r"\\.\pipe\teamsync-test-stale", None, Duration::from_millis(300));
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(claimed, Claim::Primary);
        assert_eq!(imp::image_name(other.id()), None);
    }

    #[test]
    fn second_claim_never_becomes_primary() {
        let d = TempDir::new("twice");
        let pipe = format!(r"\\.\pipe\teamsync-test-{}", profile_tag(&d.0));
        assert_eq!(claim(&d.0, &pipe, None, Duration::ZERO), Claim::Primary);
        // The holder does not answer: no second profile, no takeover.
        assert_eq!(claim(&d.0, &pipe, None, Duration::from_millis(300)), Claim::Stuck);
        // It answers: the start is handed over, a link reaches it.
        let got = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let g = got.clone();
        crate::deeplink::listen(pipe.clone(), move |m| {
            g.lock().push(m);
            true
        });
        assert_eq!(claim(&d.0, &pipe, None, Duration::from_secs(10)), Claim::HandedOver);
        let link = "teamsync://invite/ABCDE-FGH23";
        assert_eq!(claim(&d.0, &pipe, Some(link), Duration::from_secs(10)), Claim::HandedOver);
        use crate::deeplink::Message;
        assert_eq!(*got.lock(), [Message::Show, Message::Link(link.into())]);
        // The way 1.x hands over a link: write, close, no answer read.
        std::fs::OpenOptions::new().write(true).open(&pipe).map(|mut f| std::io::Write::write_all(&mut f, format!("{link}\n").as_bytes())).unwrap().unwrap();
        for _ in 0..50 {
            if got.lock().len() == 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(got.lock().len(), 3);
    }

    #[test]
    fn tags() {
        assert_eq!(profile_tag(Path::new("C:/A/TeamSync")), profile_tag(Path::new(r"c:\a\teamsync\")));
        assert_ne!(profile_tag(Path::new("C:/A/TeamSync")), profile_tag(Path::new("C:/A/TeamSync-1")));
        assert!(is_our_image("TeamSync.exe") && !is_our_image("chrome.exe"));
    }
}
