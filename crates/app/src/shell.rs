//! Opening URLs and files with the OS (Electron's `shell`).

#[cfg(windows)]
fn shell_execute(verb: &str, file: &str, params: Option<&str>) {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = HSTRING::from(verb);
    let file = HSTRING::from(file);
    let params = params.map(HSTRING::from);
    unsafe {
        let _ = ShellExecuteW(
            None,
            &verb,
            &file,
            params.as_ref().map(|p| windows::core::PCWSTR(p.as_ptr())).unwrap_or(windows::core::PCWSTR::null()),
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Opens an http(s)/mailto URL in the default browser. Anything else is refused.
pub fn open(url: &str) {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")) {
        return;
    }
    #[cfg(windows)]
    shell_execute("open", url, None);
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Shows an existing file selected in Explorer.
pub fn show_in_folder(path: &str) {
    if !std::path::Path::new(path).exists() {
        return;
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{path}")).spawn();
    }
    #[cfg(not(windows))]
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}
