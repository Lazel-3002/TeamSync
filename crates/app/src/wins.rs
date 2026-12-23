//! Window creation: the main app window and the three helper windows
//! (custom tray menu, bottom-right notification toast, remote-control
//! cursor overlay). Replaces the `BrowserWindow`s of the old main.js.

use crate::{paths, settings, state::AppState, wv2};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

pub const MAIN: &str = "main";
pub const TRAY_MENU: &str = "tray-menu";
pub const NOTIFICATION: &str = "notification";
pub const CURSOR: &str = "cursor-overlay";

fn color(hex: &str) -> tauri::window::Color {
    let (r, g, b) = settings::parse_hex(hex);
    tauri::window::Color(r, g, b, 255)
}

fn configure_webview(win: &WebviewWindow, grant_media: bool, app_region: bool, youtube: bool) {
    #[cfg(windows)]
    {
        let _ = win.with_webview(move |wv| {
            let controller = wv.controller();
            if let Err(e) = wv2::imp::configure(
                &controller,
                wv2::imp::Options { grant_media, app_region, youtube_headers: youtube, lock_down: true },
            ) {
                eprintln!("WebView2 configuration failed: {e}");
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (win, grant_media, app_region, youtube);
    }
}

fn base_builder<'a>(app: &'a AppHandle, label: &'a str, url: &str) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let st = app.state::<AppState>();
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title("Kankord")
        .additional_browser_args(&st.browser_args)
        .data_directory(paths::get().webview_data())
        .disable_drag_drop_handler()
}

fn open_external(url: &str) {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        crate::shell::open(url);
    }
}

pub fn create_main(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let bg = settings::window_bg();
    let handle = app.clone();
    let win = base_builder(app, MAIN, "index.html")
        .title("Kankord - P2P")
        .inner_size(1280.0, 820.0)
        .min_inner_size(850.0, 600.0)
        .decorations(false)
        .background_color(color(&bg))
        .zoom_hotkeys_enabled(false)
        .on_navigation(|url| {
            // Only the app itself may be shown in the main window.
            matches!(url.scheme(), "tauri" | "http" | "https")
                && url.host_str().is_some_and(|h| h == "tauri.localhost" || h == "localhost")
        })
        .on_new_window(|url, _features| {
            open_external(url.as_str());
            tauri::webview::NewWindowResponse::Deny
        })
        .on_download(move |_webview, event| crate::downloads::handle(&handle, event))
        .build()?;
    configure_webview(&win, true, true, true);

    let w2 = win.clone();
    let app2 = app.clone();
    win.on_window_event(move |ev| match ev {
        WindowEvent::CloseRequested { api, .. } => {
            let st = app2.state::<AppState>();
            if !st.is_quitting() {
                api.prevent_close();
                let _ = w2.hide();
                let _ = w2.emit("window-visibility", false);
                if !st.hide_notified.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let lang = st.language();
                    let (t, b) = if lang == "tr" {
                        ("Kankord Arka Planda", "Uygulama tamamen kapatılmadı. Sağ alt köşedeki simgeye sağ tıklayarak çıkış yapabilirsiniz.")
                    } else {
                        ("Kankord is running in the background", "The app was not fully closed. Right-click the tray icon to quit completely.")
                    };
                    crate::notify::show(&app2, t, b);
                }
            }
        }
        WindowEvent::Focused(focused) => {
            let _ = w2.emit("window-ui-active", *focused);
        }
        WindowEvent::Resized(_) => {
            if w2.is_minimized().unwrap_or(false) {
                let _ = w2.emit("window-ui-active", false);
            }
        }
        _ => {}
    });
    Ok(win)
}

// The main window is looked up with `get_window` / `get_webview`: while the
// shared browser's child webview exists it holds two webviews, and
// `get_webview_window(MAIN)` returns None.
pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_window(MAIN) {
        if w.is_minimized().unwrap_or(false) {
            let _ = w.unminimize();
        }
        let was_hidden = !w.is_visible().unwrap_or(true);
        let _ = w.show();
        let _ = w.set_focus();
        if was_hidden {
            let _ = w.emit("window-visibility", true);
        }
    }
}

pub fn create_tray_menu(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let win = base_builder(app, TRAY_MENU, "tray-menu.html")
        .inner_size(220.0, 100.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .build()?;
    configure_webview(&win, false, false, false);
    let w2 = win.clone();
    win.on_window_event(move |ev| {
        if let WindowEvent::Focused(false) = ev {
            let _ = w2.hide();
        }
    });
    Ok(win)
}

pub fn create_notification(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let win = base_builder(app, NOTIFICATION, "notification.html")
        .inner_size(350.0, 120.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .shadow(false)
        .build()?;
    configure_webview(&win, false, false, false);
    let _ = win.set_ignore_cursor_events(true);
    // Bottom-right corner of the primary work area, above the taskbar.
    if let Ok(Some(mon)) = win.primary_monitor() {
        let wa = mon.work_area();
        let scale = mon.scale_factor();
        let w = (360.0 * scale) as i32;
        let h = (130.0 * scale) as i32;
        let _ = win.set_position(Position::Physical(PhysicalPosition::new(
            wa.position.x + wa.size.width as i32 - w,
            wa.position.y + wa.size.height as i32 - h,
        )));
    }
    Ok(win)
}

pub fn create_cursor_overlay(app: &AppHandle, x: i32, y: i32, w: u32, h: u32) -> tauri::Result<WebviewWindow> {
    if let Some(win) = app.get_webview_window(CURSOR) {
        return Ok(win);
    }
    let win = base_builder(app, CURSOR, "cursor-overlay.html")
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .shadow(false)
        .content_protected(true)
        .visible_on_all_workspaces(true)
        .build()?;
    configure_webview(&win, false, false, false);
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.set_position(Position::Physical(PhysicalPosition::new(x, y)));
    let _ = win.set_size(Size::Physical(PhysicalSize::new(w, h)));
    Ok(win)
}

/// Positions the custom tray menu next to the tray icon and shows it.
pub fn show_tray_menu(app: &AppHandle, icon_rect: Option<tauri::Rect>) {
    let Some(win) = app.get_webview_window(TRAY_MENU) else { return };
    let scale = win.scale_factor().unwrap_or(1.0);
    let (mw, mh) = ((220.0 * scale) as i32, (100.0 * scale) as i32);
    let (ix, iy, iw, ih) = match icon_rect {
        Some(r) => {
            let p = r.position.to_physical::<i32>(scale);
            let s = r.size.to_physical::<i32>(scale);
            (p.x, p.y, s.width, s.height)
        }
        None => (0, 0, 0, 0),
    };
    let (sw, _sh) = win
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| (m.work_area().size.width as i32, m.work_area().size.height as i32))
        .unwrap_or((1920, 1080));
    let mut x = ix - mw / 2 + iw / 2;
    let mut y = iy - mh - (10.0 * scale) as i32;
    if x < 0 {
        x = 0;
    }
    if x + mw > sw {
        x = sw - mw;
    }
    if y < 0 {
        y = iy + ih + (10.0 * scale) as i32;
    }
    let _ = win.set_position(Position::Physical(PhysicalPosition::new(x, y)));
    let _ = win.show();
    let _ = win.set_focus();
}

/// Shows a window without activating it (Electron's `showInactive`), keeping
/// it above other windows.
pub fn show_inactive(win: &WebviewWindow) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE,
        };
        if let Ok(hwnd) = win.hwnd() {
            let hwnd = windows::Win32::Foundation::HWND(hwnd.0 as _);
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
            return;
        }
    }
    let _ = win.show();
}

pub fn set_background(app: &AppHandle, hex: &str) {
    if let Some(w) = app.get_window(MAIN) {
        let _ = w.set_background_color(Some(color(hex)));
    }
    if let Some(w) = app.get_webview(MAIN) {
        let _ = w.set_background_color(Some(color(hex)));
    }
}

pub fn emit_main<S: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    let _ = app.emit_to(MAIN, event, payload);
}
