//! One-time import of the 1.x data (native half; `ui/src/migration.rs` is the
//! other one).
//!
//! 1.x (Electron) kept localStorage and IndexedDB in the profile folder itself
//! under the origin `file://`; WebView2 uses its own folder and the origin
//! `http://tauri.localhost`. The old databases are copied to a temporary
//! WebView2 profile, a hidden `file://` page reads them there with ordinary
//! browser APIs, and the main page writes them into the new profile before the
//! app starts. The originals are only read. The completion mark lives in the
//! new localStorage, written after everything else.

use crate::{keyscan, paths, wins};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const LABEL: &str = "import-1x";
const FOLDER: &str = "WebView2-import";
/// No new data for this long: the export has failed.
const STALL: Duration = Duration::from_secs(30);
const READ_MAX: usize = 4 << 20;

static EXPORT: Mutex<Option<BufReader<fs::File>>> = Mutex::new(None);
static BUSY: Mutex<bool> = Mutex::new(false);

fn temp_dir() -> PathBuf {
    paths::get().file(FOLDER)
}

/// Is there a 1.x profile here? Separate copies (`--new-instance`) start empty.
fn has_old_data() -> bool {
    let p = paths::get();
    p.owns_base() && p.file("Local Storage").join("leveldb").join("CURRENT").exists()
}

fn log(text: &str) {
    eprintln!("1.x import: {text}");
    let line = format!("{} {text}\n", crate::identity::iso8601(std::time::SystemTime::now()));
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(paths::get().file("migration.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Removes the temporary copy; WebView2 needs a moment to let go of it.
fn remove_temp() {
    std::thread::spawn(|| {
        let dir = temp_dir();
        for _ in 0..60 {
            if *BUSY.lock() || !dir.exists() || fs::remove_dir_all(&dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        eprintln!("1.x import: the temporary copy is removed at the next start");
    });
}

/// Leftovers of an import that was cut off.
pub fn init() {
    if paths::get().owns_base() && temp_dir().exists() {
        remove_temp();
    }
}

fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir).into_iter().flatten().flatten().fold(0, |n, e| match e.file_type() {
        Ok(t) if t.is_dir() => n + dir_size(&e.path()),
        Ok(t) if t.is_file() => n + e.metadata().map(|m| m.len()).unwrap_or(0),
        _ => n,
    })
}

/// Size of the data files of a LevelDB folder.
fn table_bytes(dir: &Path) -> u64 {
    let data = |p: &Path| p.extension().is_some_and(|x| x == "log" || x == "ldb" || x == "sst");
    fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| data(&e.path())).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let kind = e.file_type()?;
        if kind.is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()))?;
        } else if kind.is_file() && e.file_name() != "LOCK" {
            fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use windows::core::HSTRING;
    let mut free = 0u64;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None).ok()? };
    Some(free)
}

#[cfg(not(windows))]
fn free_space(_dir: &Path) -> Option<u64> {
    None
}

const DATABASES: [&str; 2] = ["file__0.indexeddb.leveldb", "file__0.indexeddb.blob"];

/// Copies the old databases into a fresh WebView2 folder; returns their size.
fn copy_old_data(base: &Path, tmp: &Path) -> Result<u64, String> {
    let profile = tmp.join("EBWebView").join("Default");
    let mut parts = vec![(base.join("Local Storage").join("leveldb"), profile.join("Local Storage").join("leveldb"))];
    for name in DATABASES {
        let from = base.join("IndexedDB").join(name);
        if from.is_dir() {
            parts.push((from, profile.join("IndexedDB").join(name)));
        }
    }
    let size = parts.iter().map(|(from, _)| dir_size(from)).sum::<u64>();
    // Kopya + dışa aktarım dosyası (base64) + yeni profildeki veri.
    if let Some(free) = free_space(base) {
        let need = size.saturating_mul(4) + (200 << 20);
        if free < need {
            return Err(format!("not enough disk space: {} MB needed, {} MB free", need >> 20, free >> 20));
        }
    }
    for (from, to) in &parts {
        copy_dir(from, to).map_err(|e| format!("copying {}: {e}", from.file_name().unwrap_or_default().to_string_lossy()))?;
    }
    Ok(size)
}

struct Writer {
    file: BufWriter<fs::File>,
    bytes: u64,
}

impl Writer {
    fn frame(&mut self, text: &str) -> Result<(), String> {
        let n = u32::try_from(text.len()).map_err(|e| e.to_string())?;
        self.file.write_all(&n.to_le_bytes()).and_then(|_| self.file.write_all(text.as_bytes())).map_err(|e| format!("writing the export: {e}"))?;
        self.bytes += text.len() as u64 + 4;
        Ok(())
    }
}

fn open_page(app: &AppHandle, tmp: &Path) -> Result<WebviewWindow, String> {
    let page = tmp.join("export.html");
    let html = format!("<!doctype html><meta charset=\"utf-8\"><title>import</title><script>{}</script>", include_str!("export_1x.js"));
    fs::write(&page, html).map_err(|e| e.to_string())?;
    let url = tauri::Url::from_file_path(&page).map_err(|_| "invalid profile path".to_string())?;
    let only = url.clone();
    WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url))
        .title("import")
        .visible(false)
        .skip_taskbar(true)
        .focused(false)
        .data_directory(tmp.to_path_buf())
        .on_navigation(move |u| *u == only)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()
        .map_err(|e| format!("hidden page: {e}"))
}

async fn take(win: &WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    win.eval_with_callback("window.__tsTake ? window.__tsTake() : null", move |s| {
        if let Some(tx) = tx.lock().take() {
            let _ = tx.send(s);
        }
    })
    .map_err(|e| e.to_string())?;
    let text = tokio::time::timeout(STALL, rx).await.map_err(|_| "the hidden page does not respond")?.map_err(|_| "the hidden page was closed")?;
    serde_json::from_str(&text).map_err(|e| format!("unexpected answer: {e}"))
}

async fn drain(win: &WebviewWindow, out: &mut Writer) -> Result<(), String> {
    let mut last = Instant::now();
    loop {
        let v = take(win).await?;
        let frames = v["frames"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        for f in frames {
            out.frame(f.as_str().unwrap_or("null"))?;
        }
        if let Some(e) = v["error"].as_str() {
            return Err(format!("export: {e}"));
        }
        if v["done"].as_bool() == Some(true) {
            return Ok(());
        }
        if !frames.is_empty() {
            last = Instant::now();
        } else if last.elapsed() > STALL {
            return Err("the export stopped".into());
        } else {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn export(app: &AppHandle) -> Result<u64, String> {
    let base = paths::get().base.clone();
    let tmp = temp_dir();
    let (b, t) = (base, tmp.clone());
    // Kopyalama arayüzü bekletmesin diye ayrı iş parçacığında.
    let begun = Instant::now();
    let (size, settings, databases, keys) = tauri::async_runtime::spawn_blocking(move || {
        if t.exists() {
            fs::remove_dir_all(&t).map_err(|e| format!("old temporary copy: {e}"))?;
        }
        let size = copy_old_data(&b, &t)?;
        let profile = t.join("EBWebView").join("Default");
        let db = profile.join("IndexedDB").join(DATABASES[0]);
        Ok::<_, String>((size, table_bytes(&profile.join("Local Storage").join("leveldb")), table_bytes(&db), keyscan::scan_dir(&db)))
    })
    .await
    .map_err(|e| e.to_string())??;

    let file = tmp.join("export.bin");
    let mut out = Writer { file: BufWriter::new(fs::File::create(&file).map_err(|e| e.to_string())?), bytes: 0 };
    let list: Vec<Value> = keys.iter().map(|(point, pk8)| json!([STANDARD.encode(point), STANDARD.encode(pk8)])).collect();
    // Chromium replaces a database it considers damaged by an empty one without
    // an error: the importer compares what arrives with what must be there.
    out.frame(&json!({ "t": "keys", "v": list, "settings": settings > 4096, "databases": databases > 0 }).to_string())?;
    let copied = begun.elapsed();

    let win = open_page(app, &tmp)?;
    let result = drain(&win, &mut out).await;
    let _ = win.destroy();
    result?;
    out.file.flush().map_err(|e| e.to_string())?;
    *EXPORT.lock() = Some(BufReader::new(fs::File::open(&file).map_err(|e| e.to_string())?));
    log(&format!("{} KB of old databases exported ({} KB; copy {} ms, export {} ms)", size >> 10, out.bytes >> 10, copied.as_millis(), (begun.elapsed() - copied).as_millis()));
    Ok(out.bytes)
}

fn is_main(w: &Webview) -> bool {
    w.label() == wins::MAIN
}

/// Quick check before anything is shown.
#[tauri::command]
pub fn migration_available(window: Webview) -> Value {
    if !is_main(&window) {
        return Value::Null;
    }
    json!({ "available": has_old_data(), "lang": crate::settings::app_language() })
}

/// Copies and exports the old data. `{ok: true, bytes}` or `{ok: false, error}`.
#[tauri::command]
pub async fn migration_prepare(window: Webview) -> Value {
    if !is_main(&window) || !has_old_data() || std::mem::replace(&mut *BUSY.lock(), true) {
        return json!({ "ok": false, "error": "not available" });
    }
    let result = export(window.app_handle()).await;
    match result {
        Ok(bytes) => json!({ "ok": true, "bytes": bytes }),
        Err(e) => {
            log(&format!("failed: {e}"));
            finish();
            json!({ "ok": false, "error": e })
        }
    }
}

/// The next frames (`u32` length, JSON text)…; empty at the end.
#[tauri::command]
pub async fn migration_read(window: Webview) -> Result<tauri::ipc::Response, String> {
    if !is_main(&window) {
        return Err("denied".into());
    }
    let mut guard = EXPORT.lock();
    let r = guard.as_mut().ok_or("no export")?;
    let mut out = Vec::new();
    while out.len() < READ_MAX {
        let mut head = [0u8; 4];
        match r.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.to_string()),
        }
        let n = u32::from_le_bytes(head) as u64;
        out.extend_from_slice(&head);
        if r.by_ref().take(n).read_to_end(&mut out).map_err(|e| e.to_string())? as u64 != n {
            return Err("truncated export".into());
        }
    }
    Ok(tauri::ipc::Response::new(out))
}

fn finish() {
    *EXPORT.lock() = None;
    *BUSY.lock() = false;
    remove_temp();
}

/// The main page is done (or has given up): `report` goes to migration.log.
#[tauri::command]
pub fn migration_finish(window: Webview, report: Value) {
    if !is_main(&window) || !*BUSY.lock() {
        return;
    }
    log(&format!("finished: {}", report.to_string().chars().take(2000).collect::<String>()));
    finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;

    #[test]
    fn copies_without_touching_the_original() {
        let d = TempDir::new("migrate");
        let ls = d.0.join("Local Storage").join("leveldb");
        fs::create_dir_all(&ls).unwrap();
        fs::write(ls.join("CURRENT"), "x").unwrap();
        fs::write(ls.join("LOCK"), "").unwrap();
        let blob = d.0.join("IndexedDB").join(DATABASES[1]).join("1").join("00");
        fs::create_dir_all(&blob).unwrap();
        fs::write(blob.join("5"), vec![1u8; 1000]).unwrap();
        fs::create_dir_all(d.0.join("IndexedDB").join("https_other_0.indexeddb.leveldb")).unwrap();
        let tmp = d.0.join(FOLDER);
        assert_eq!(copy_old_data(&d.0, &tmp).unwrap(), 1001);
        let to = tmp.join("EBWebView").join("Default");
        assert_eq!(fs::read(to.join("IndexedDB").join(DATABASES[1]).join("1").join("00").join("5")).unwrap().len(), 1000);
        assert!(to.join("Local Storage").join("leveldb").join("CURRENT").exists());
        assert!(!to.join("Local Storage").join("leveldb").join("LOCK").exists());
        assert_eq!(fs::read_dir(to.join("IndexedDB")).unwrap().count(), 1, "only the app's own origin");
        assert!(ls.join("LOCK").exists());
    }
}
