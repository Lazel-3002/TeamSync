//! Shared browser: a native child webview laid over the activity card (the
//! old Electron `<webview id="sb-webview">`). The page reports the card's
//! rectangle; navigation, history, scripts with results and muting are
//! commands; navigations and DOM-ready come back as events. Network ads are
//! blocked with the `adblock` engine (EasyList + EasyPrivacy, cached on disk),
//! like the old `@ghostery/adblocker-electron` session blocker.

use crate::{paths, state::AppState, wins};
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Webview, WebviewBuilder, WebviewUrl};

pub const LABEL: &str = "shared-browser";

static ENGINE: RwLock<Option<Arc<adblock::Engine>>> = RwLock::new(None);
static USER_NAV: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);

const LISTS: [(&str, &str); 2] = [("easylist.txt", "https://easylist.to/easylist/easylist.txt"), ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt")];
const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(4 * 24 * 3600);

fn cache_path(name: &str) -> std::path::PathBuf {
    paths::get().file(&format!("adblock-{name}"))
}

fn build_engine(texts: &[String]) -> Option<adblock::Engine> {
    if texts.iter().all(|t| t.trim().is_empty()) {
        return None;
    }
    let mut set = adblock::lists::FilterSet::new(false);
    for t in texts {
        set.add_filter_list(t.clone(), adblock::lists::ParseOptions::default());
    }
    Some(adblock::Engine::new_with_filter_set(set))
}

/// Loads cached lists, then refreshes stale ones in the background.
pub fn init() {
    tauri::async_runtime::spawn(async {
        let cached: Vec<String> = LISTS.iter().map(|(n, _)| std::fs::read_to_string(cache_path(n)).unwrap_or_default()).collect();
        if let Some(e) = tauri::async_runtime::spawn_blocking(move || build_engine(&cached)).await.ok().flatten() {
            *ENGINE.write() = Some(Arc::new(e));
        }
        let stale = LISTS.iter().any(|(n, _)| {
            std::fs::metadata(cache_path(n)).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age > MAX_AGE)
        });
        if !stale {
            return;
        }
        let Ok(client) = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build() else { return };
        let mut texts = Vec::new();
        for (name, url) in LISTS {
            let fresh = match client.get(url).send().await {
                Ok(r) if r.status().is_success() => r.text().await.ok(),
                _ => None,
            };
            match fresh {
                Some(t) if t.len() > 1000 => {
                    let _ = std::fs::write(cache_path(name), &t);
                    texts.push(t);
                }
                _ => texts.push(std::fs::read_to_string(cache_path(name)).unwrap_or_default()),
            }
        }
        if let Some(e) = tauri::async_runtime::spawn_blocking(move || build_engine(&texts)).await.ok().flatten() {
            *ENGINE.write() = Some(Arc::new(e));
        }
    });
}

fn should_block(url: &str, source: &str, kind: &str) -> bool {
    let Some(engine) = ENGINE.read().clone() else { return false };
    match adblock::request::Request::new(url, source, kind, "GET") {
        Ok(req) => engine.check_network_request(&req).should_block(),
        Err(_) => false,
    }
}

pub fn get(app: &AppHandle) -> Option<Webview> {
    app.get_webview(LABEL)
}

fn emit_main(app: &AppHandle, event: &str, payload: Value) {
    wins::emit_main(app, event, payload);
}

/// Blocks clicks/keys inside the page for users without permission.
const LOCK_JS: &str = r#"(() => { try {
  const id = '__sb_lock';
  let el = document.getElementById(id);
  if (window.__sbLocked) {
    if (!el) {
      el = document.createElement('div');
      el.id = id;
      el.style.cssText = 'position:fixed;inset:0;z-index:2147483647;cursor:not-allowed;background:transparent';
      (document.body || document.documentElement).appendChild(el);
    }
    if (!window.__sbKeyGuard) {
      window.__sbKeyGuard = e => { if (window.__sbLocked) { e.stopImmediatePropagation(); e.preventDefault(); } };
      ['keydown', 'keypress', 'keyup', 'wheel'].forEach(t => window.addEventListener(t, window.__sbKeyGuard, { capture: true, passive: false }));
    }
  } else if (el) { el.remove(); }
} catch (e) {} })()"#;

fn apply_lock(wv: &Webview) {
    let locked = LOCKED.load(Ordering::SeqCst);
    let _ = wv.eval(format!("window.__sbLocked = {locked}; {LOCK_JS}"));
}

fn create(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) -> tauri::Result<Webview> {
    // `get_window`, not `get_webview_window`: once the child exists the main
    // window holds two webviews and is no longer a "webview window".
    let main = app.get_window(wins::MAIN).ok_or(tauri::Error::WindowNotFound)?;
    let st = app.state::<AppState>();
    let nav_app = app.clone();
    let load_app = app.clone();
    let builder = WebviewBuilder::new(LABEL, WebviewUrl::External("about:blank".parse().expect("url")))
        .additional_browser_args(&st.browser_args)
        .data_directory(paths::get().webview_data())
        .on_navigation(|url| matches!(url.scheme(), "http" | "https" | "about"))
        .on_new_window(move |url, _features| {
            // Popups and new tabs open in the same view.
            if matches!(url.scheme(), "http" | "https") {
                if let Some(wv) = get(&nav_app) {
                    let _ = wv.navigate(url);
                }
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .on_page_load(move |wv, payload| {
            if let tauri::webview::PageLoadEvent::Finished = payload.event() {
                apply_lock(&wv);
                emit_main(&load_app, "sb-dom-ready", json!({ "url": payload.url().as_str() }));
            }
        });
    let wv = main.add_child(builder, LogicalPosition::new(x, y), LogicalSize::new(w.max(1.0), h.max(1.0)))?;
    configure(app, &wv);
    Ok(wv)
}

#[cfg(windows)]
fn configure(app: &AppHandle, wv: &Webview) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{NavigationStartingEventHandler, SourceChangedEventHandler, WebResourceRequestedEventHandler};
    use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
    let app = app.clone();
    let _ = wv.with_webview(move |pw| unsafe {
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        if let Ok(settings) = core.Settings() {
            let _ = settings.SetIsStatusBarEnabled(false.into());
        }
        // Navigations: remember whether the next one is user-initiated
        // (link click / page script — Electron's `will-navigate`).
        let h = NavigationStartingEventHandler::create(Box::new(|_s, args| {
            if let Some(a) = args.and_then(|a| a.cast::<ICoreWebView2NavigationStartingEventArgs>().ok()) {
                let mut user = windows::core::BOOL::default();
                let _ = a.IsUserInitiated(&mut user);
                USER_NAV.store(user.as_bool(), Ordering::SeqCst);
            }
            Ok(())
        }));
        let mut tok = Default::default();
        let _ = core.add_NavigationStarting(&h, &mut tok);
        // Every URL change (new document or in-page/SPA) → `sb-navigated`.
        let app2 = app.clone();
        let h = SourceChangedEventHandler::create(Box::new(move |sender, _args| {
            let Some(core) = sender else { return Ok(()) };
            let mut src = PWSTR::null();
            if core.Source(&mut src).is_ok() {
                let url = webview2_com::take_pwstr(src);
                if url.starts_with("http") {
                    let user = USER_NAV.swap(false, Ordering::SeqCst);
                    emit_main(&app2, "sb-navigated", json!({ "url": url, "user": user }));
                }
            }
            Ok(())
        }));
        let _ = core.add_SourceChanged(&h, &mut tok);
        // Network ad blocking.
        let all = HSTRING::from("*");
        let _ = core.AddWebResourceRequestedFilter(PCWSTR(all.as_ptr()), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
        let env = core.cast::<ICoreWebView2_2>().ok().and_then(|c| c.Environment().ok());
        let h = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
            let (Some(args), Some(env)) = (args, env.as_ref()) else { return Ok(()) };
            let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
            let _ = args.ResourceContext(&mut ctx);
            if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                return Ok(());
            }
            let req = args.Request()?;
            let mut uri = PWSTR::null();
            req.Uri(&mut uri)?;
            let url = webview2_com::take_pwstr(uri);
            let mut source = String::new();
            if let Some(core) = sender {
                let mut s = PWSTR::null();
                if core.Source(&mut s).is_ok() {
                    source = webview2_com::take_pwstr(s);
                }
            }
            let kind = match ctx {
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xmlhttprequest",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
                _ => "other",
            };
            if should_block(&url, &source, kind) {
                let reason = HSTRING::from("Blocked");
                let empty = HSTRING::from("");
                if let Ok(resp) = env.CreateWebResourceResponse(None, 403, PCWSTR(reason.as_ptr()), PCWSTR(empty.as_ptr())) {
                    let _ = args.SetResponse(&resp);
                }
            }
            Ok(())
        }));
        let _ = core.add_WebResourceRequested(&h, &mut tok);
    });
}

#[cfg(not(windows))]
fn configure(_app: &AppHandle, _wv: &Webview) {}

fn is_main(w: &tauri::Webview) -> bool {
    w.label() == wins::MAIN
}

/// Creates (if needed) and places the view over the card; `visible=false` hides it.
#[tauri::command]
pub async fn sb_bounds(window: tauri::Webview, app: AppHandle, x: f64, y: f64, w: f64, h: f64, visible: bool) {
    if !is_main(&window) {
        return;
    }
    let wv = match get(&app) {
        Some(wv) => wv,
        None if visible => match create(&app, x, y, w, h) {
            Ok(wv) => wv,
            Err(e) => {
                eprintln!("shared browser: {e}");
                return;
            }
        },
        None => return,
    };
    if visible && w >= 1.0 && h >= 1.0 {
        let _ = wv.set_position(LogicalPosition::new(x, y));
        let _ = wv.set_size(LogicalSize::new(w, h));
        let _ = wv.show();
    } else {
        let _ = wv.hide();
    }
}

#[tauri::command]
pub fn sb_navigate(window: tauri::Webview, app: AppHandle, url: String) {
    if !is_main(&window) {
        return;
    }
    let Ok(u) = url.parse::<tauri::Url>() else { return };
    if !matches!(u.scheme(), "http" | "https" | "about") {
        return;
    }
    if let Some(wv) = get(&app) {
        let _ = wv.navigate(u);
    }
}

#[tauri::command]
pub fn sb_url(app: AppHandle) -> String {
    get(&app).and_then(|w| w.url().ok()).map(|u| u.to_string()).unwrap_or_default()
}

#[tauri::command]
pub fn sb_history(window: tauri::Webview, app: AppHandle, action: String) {
    if !is_main(&window) {
        return;
    }
    let Some(wv) = get(&app) else { return };
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        "stop" => "window.stop()",
        _ => return,
    };
    let _ = wv.eval(js);
}

#[tauri::command]
pub fn sb_set_muted(app: AppHandle, muted: bool) {
    #[cfg(windows)]
    if let Some(wv) = get(&app) {
        let _ = wv.with_webview(move |pw| crate::wv2::imp::set_muted(&pw.controller(), muted));
    }
    #[cfg(not(windows))]
    let _ = (app, muted);
}

#[tauri::command]
pub fn sb_set_locked(app: AppHandle, locked: bool) {
    LOCKED.store(locked, Ordering::SeqCst);
    if let Some(wv) = get(&app) {
        apply_lock(&wv);
    }
}

/// Runs a script in the page and returns its JSON result (`null` on error).
#[tauri::command]
pub async fn sb_eval(window: tauri::Webview, app: AppHandle, script: String) -> Value {
    if !is_main(&window) {
        return Value::Null;
    }
    let Some(wv) = get(&app) else { return Value::Null };
    #[cfg(windows)]
    {
        use webview2_com::ExecuteScriptCompletedHandler;
        use windows::core::{HSTRING, PCWSTR};
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let tx = std::sync::Mutex::new(Some(tx));
        let ok = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            let s = HSTRING::from(script.as_str());
            let handler = ExecuteScriptCompletedHandler::create(Box::new(move |res, json| {
                if let Some(tx) = tx.lock().ok().and_then(|mut t| t.take()) {
                    let _ = tx.send(if res.is_ok() { json } else { "null".into() });
                }
                Ok(())
            }));
            let _ = core.ExecuteScript(PCWSTR(s.as_ptr()), &handler);
        });
        if ok.is_err() {
            return Value::Null;
        }
        match tokio::time::timeout(std::time::Duration::from_secs(5), rx).await {
            Ok(Ok(json)) => serde_json::from_str(&json).unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = wv.eval(script);
        Value::Null
    }
}

/// Closing the room / app: drop the view entirely.
#[tauri::command]
pub fn sb_destroy(app: AppHandle) {
    if let Some(wv) = get(&app) {
        let _ = wv.close();
    }
}
