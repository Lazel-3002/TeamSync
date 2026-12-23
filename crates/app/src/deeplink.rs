//! `teamsync://invite/CODE` links (server invites).
//!
//! A link clicked in a browser starts a new process: that process forwards the
//! link over a named pipe to the running instance and exits (instance.rs);
//! with no running instance it opens the link itself. The same pipe carries
//! "show" for a plain second start. Registration is per-user (HKCU), as
//! Electron's `setAsDefaultProtocolClient` did.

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

/// The pipe of 1.x for the real profile; test profiles get their own.
pub fn pipe_name(base: &std::path::Path, isolated: bool) -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    let user: String = user.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(40).collect();
    if isolated {
        format!(r"\\.\pipe\teamsync-links-{user}-{}", crate::instance::profile_tag(base))
    } else {
        format!(r"\\.\pipe\teamsync-links-{user}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Started a second time: bring the window to the front.
    Show,
    Link(String),
}

fn parse_message(buf: &[u8]) -> Option<Message> {
    let text = String::from_utf8_lossy(buf);
    let line = text.lines().next()?.trim();
    if line == "show" {
        return Some(Message::Show);
    }
    normalize(line).map(Message::Link)
}

/// Running instance: accepts messages from later starts. `on_message` returns
/// false while the app is quitting; the other side then waits and takes over.
#[cfg(windows)]
pub fn listen(name: String, on_message: impl Fn(Message) -> bool + Send + Sync + 'static) {
    use std::time::Duration;
    use tokio::net::windows::named_pipe::ServerOptions;
    let on_message = std::sync::Arc::new(on_message);
    tauri::async_runtime::spawn(async move {
        let mut server = loop {
            match ServerOptions::new().first_pipe_instance(true).create(&name) {
                Ok(s) => break s,
                // Kapanmakta olan eski örnek adı henüz bırakmamış olabilir.
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        };
        loop {
            // An error also means "connected, wrote and closed already" (1.x).
            let _ = server.connect().await;
            let next = loop {
                match ServerOptions::new().create(&name) {
                    Ok(s) => break s,
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            };
            let client = std::mem::replace(&mut server, next);
            tauri::async_runtime::spawn(serve(client, on_message.clone()));
        }
    });
}

#[cfg(windows)]
async fn serve<F: Fn(Message) -> bool + Send + Sync + 'static>(mut client: tokio::net::windows::named_pipe::NamedPipeServer, on_message: std::sync::Arc<F>) {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = Vec::new();
    let mut chunk = [0u8; 256];
    let read = async {
        while let Ok(n) = client.read(&mut chunk).await {
            buf.extend_from_slice(&chunk[..n]);
            if n == 0 || buf.contains(&b'\n') || buf.len() > 256 {
                break;
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(5), read).await.is_err() || buf.len() > 256 {
        return;
    }
    let Some(msg) = parse_message(&buf) else { return };
    let ok = tauri::async_runtime::spawn_blocking(move || on_message(msg)).await.unwrap_or(false);
    if client.write_all(if ok { b"ok\n" } else { b"bye\n" }).await.is_ok() {
        // Karşı taraf yanıtı okuyup kapatana kadar bekle.
        let _ = tokio::time::timeout(Duration::from_secs(1), client.read(&mut chunk)).await;
    }
}

#[cfg(not(windows))]
pub fn listen(_name: String, _on_message: impl Fn(Message) -> bool + Send + Sync + 'static) {}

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
    let _ = key.set_value("", &"URL:Kankord");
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
        assert_eq!(parse_message(b"show\n"), Some(Message::Show));
        assert_eq!(parse_message(b"teamsync://invite/ABCDE-FGH23\n"), Some(Message::Link("teamsync://invite/ABCDE-FGH23".into())));
        assert_eq!(parse_message(b"quit\n"), None);
    }
}
