//! The custom bottom-right notification window (notification.html).
//! It is click-through and hidden again once its card has faded out.

use crate::wins;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager};

const HIDE_MS: u64 = 3600;
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn show(app: &AppHandle, title: &str, body: &str) {
    let Some(win) = app.get_webview_window(wins::NOTIFICATION) else { return };
    let title: String = title.chars().take(200).collect();
    let body: String = body.chars().take(2000).collect();
    if title.is_empty() || body.is_empty() {
        return;
    }
    let _ = win.show();
    let _ = win.emit("show-notification", serde_json::json!({ "title": title, "body": body }));
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let win2 = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(HIDE_MS)).await;
        if GENERATION.load(Ordering::SeqCst) == gen {
            let _ = win2.hide();
        }
    });
}
