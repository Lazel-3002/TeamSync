//! System tray icon. Left or right click opens the custom tray menu window
//! (tray-menu.html: "Show app" / "Quit completely").

use tauri::image::Image;
use tauri::tray::{MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::AppHandle;

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let icon = Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("TeamSync")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { rect, button_state: MouseButtonState::Up, .. } = event {
                crate::wins::show_tray_menu(tray.app_handle(), Some(rect));
            }
        })
        .build(app)?;
    Ok(())
}

pub fn strings(lang: &str) -> serde_json::Value {
    if lang == "tr" {
        serde_json::json!({ "show": "Uygulamayı Göster", "quit": "Tamamen Çıkış Yap" })
    } else {
        serde_json::json!({ "show": "Show App", "quit": "Quit Completely" })
    }
}
