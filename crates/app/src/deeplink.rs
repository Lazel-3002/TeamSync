//! `teamsync://invite/CODE` links (server invites).
//!
//! The app allows several instances, so a link clicked in a browser starts a
//! new process: that process forwards the link over a named pipe to the
//! running instance and exits; with no running instance it opens the link
//! itself. Registration is per-user (HKCU), as Electron's
//! `setAsDefaultProtocolClient` did.

pub const PROTOCOL: &str = "teamsync";

fn is_code_char(c: char) -> bool {
    let c = c.to_ascii_uppercase();
    matches!(c, 'A'..='H' | 'J'..='N' | 'P'..='Z' | '2'..='9')
}

/// Accepts `teamsync://invite/XXXXX-XXXXX` (dash optional, trailing slash
/// allowed, case-insensitive), returns it without the trailing slash.
pub fn normalize(link: &str) -> Option<String> {
    let s = link.trim();
    let lower = s.to_ascii_lowercase();
    let rest = lower.strip_prefix("teamsync://invite/")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let code: Vec<char> = rest.chars().collect();
    let ok = match code.len() {
        10 => code.iter().all(|c| is_code_char(*c)),
        11 => code[5] == '-' && code.iter().enumerate().all(|(i, c)| i == 5 || is_code_char(*c)),
        _ => false,
    };
    if !ok {
        return None;
    }
    let s = s.strip_suffix('/').unwrap_or(s);
    Some(s.to_string())
}

pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Option<String> {
    args.into_iter()
        .find(|a| a.to_ascii_lowercase().starts_with("teamsync://"))
        .and_then(|a| normalize(&a))
}

fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    let user: String = user.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(40).collect();
    format!(r"\\.\pipe\teamsync-links-{user}")
}

/// Second instance: hands the link to the running instance. True = delivered.
#[cfg(windows)]
pub fn forward_to_primary(link: &str) -> bool {
    use std::io::Write;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    loop {
        match std::fs::OpenOptions::new().write(true).open(pipe_name()) {
            Ok(mut f) => return f.write_all(format!("{link}\n").as_bytes()).is_ok(),
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => return false,
        }
    }
}

#[cfg(not(windows))]
pub fn forward_to_primary(_link: &str) -> bool {
    false
}

/// Running instance: accepts links from other instances.
#[cfg(windows)]
pub fn listen(on_link: impl Fn(String) + Send + Sync + 'static) {
    use tokio::io::AsyncReadExt;
    use tokio::net::windows::named_pipe::ServerOptions;
    let on_link = std::sync::Arc::new(on_link);
    tauri::async_runtime::spawn(async move {
        let name = pipe_name();
        let mut server = match ServerOptions::new().first_pipe_instance(true).create(&name) {
            Ok(s) => s,
            Err(_) => return, // another instance already listens
        };
        loop {
            if server.connect().await.is_err() {
                continue;
            }
            let mut client = server;
            server = match ServerOptions::new().create(&name) {
                Ok(s) => s,
                Err(_) => return,
            };
            let cb = on_link.clone();
            tauri::async_runtime::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 256];
                while let Ok(n) = client.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 256 {
                        return;
                    }
                }
                if let Some(link) = normalize(&String::from_utf8_lossy(&buf)) {
                    cb(link);
                }
            });
        }
    });
}

#[cfg(not(windows))]
pub fn listen(_on_link: impl Fn(String) + Send + Sync + 'static) {}

/// Registers `teamsync://` for the current user (skipped in E2E runs).
#[cfg(windows)]
pub fn register() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    if std::env::var("TEAMSYNC_E2E_OFFLINE").as_deref() == Ok("1") {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = exe.to_string_lossy().to_string();
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let Ok((key, _)) = hkcu.create_subkey(format!("Software\\Classes\\{PROTOCOL}")) else { return false };
    let _ = key.set_value("", &"URL:TeamSync");
    let _ = key.set_value("URL Protocol", &"");
    if let Ok((icon, _)) = key.create_subkey("DefaultIcon") {
        let _ = icon.set_value("", &format!("\"{exe}\",0"));
    }
    match key.create_subkey("shell\\open\\command") {
        Ok((cmd, _)) => cmd.set_value("", &format!("\"{exe}\" \"%1\"")).is_ok(),
        Err(_) => false,
    }
}

#[cfg(not(windows))]
pub fn register() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links() {
        assert_eq!(normalize("teamsync://invite/ABCDE-FGH23/").as_deref(), Some("teamsync://invite/ABCDE-FGH23"));
        assert!(normalize("teamsync://invite/abcdefgh23").is_some());
        assert!(normalize("teamsync://invite/ABCDE-FGHI3").is_none(), "I is not a code letter");
        assert!(normalize("teamsync://invite/ABC").is_none());
        assert!(normalize("https://invite/ABCDE-FGH23").is_none());
    }
}
