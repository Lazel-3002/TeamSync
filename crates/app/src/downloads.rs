//! Downloads land in the user's Downloads folder with a unique name (browser
//! behaviour) and the UI is told where (`download-done`). Without this the
//! whiteboard PNGs, chat files and recordings silently went nowhere.

use std::path::{Path, PathBuf};
use tauri::webview::DownloadEvent;
use tauri::AppHandle;

fn download_dir() -> PathBuf {
    dirs::download_dir().unwrap_or_else(std::env::temp_dir)
}

pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_matches('.').to_string();
    let clean = if clean.is_empty() { "dosya".to_string() } else { clean };
    let p = Path::new(&clean);
    let stem = p.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("dosya").to_string();
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    let mut candidate = dir.join(format!("{stem}{ext}"));
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

pub fn handle(app: &AppHandle, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            let suggested = destination
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .or_else(|| url.path_segments().and_then(|mut s| s.next_back().map(str::to_string)))
                .unwrap_or_else(|| "dosya".into());
            *destination = unique_path(&download_dir(), &suggested);
            true
        }
        DownloadEvent::Finished { path, success, .. } => {
            let path = path.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let name = Path::new(&path).file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
            crate::wins::emit_main(app, "download-done", serde_json::json!({ "ok": success, "path": path, "name": name }));
            true
        }
        _ => true,
    }
}
