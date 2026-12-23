//! "Playing" detector (port of electron/activity-detector.js).
//!
//! Sources, by priority: games added by hand > Epic manifests > Steam library
//! (appmanifest_*.acf) > resources/activity/known-games.json. Steam's
//! `HKCU\Software\Valve\Steam\RunningAppID` is a definite signal.
//!
//! Privacy: the process list never leaves this process; the UI only receives
//! the matched game's name/appid, and only that is published to the network.

use crate::{paths, power, store, wins};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::AppHandle;
use teamsync_core::activity::{self as P, CustomGame, EpicApp, ExeRef, Game, HiddenGame, KnownGame, Process, SteamApp};

const INDEX_VERSION: u32 = 2;
const INDEX_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;
const POLL: Duration = Duration::from_secs(15);
const POLL_BATTERY: Duration = Duration::from_secs(30);

/// activity.json: `{enabled, custom: [...], hidden: [{id, name, steamAppId}]}`.
#[derive(Serialize, Clone)]
struct Settings {
    enabled: bool,
    custom: Vec<CustomGame>,
    hidden: Vec<HiddenGame>,
}

impl Settings {
    /// Entry by entry: one unknown field must not reset everything.
    fn from_json(v: &Value) -> Self {
        let custom = v["custom"].as_array().into_iter().flatten().filter_map(|g| serde_json::from_value::<CustomGame>(g.clone()).ok());
        Settings {
            enabled: v["enabled"].as_bool() != Some(false),
            custom: custom.filter(|g| P::is_valid_exe_name(&g.exe)).take(200).collect(),
            hidden: P::normalize_hidden_list(&v["hidden"], 500),
        }
    }

    fn hidden_ids(&self) -> Vec<String> {
        self.hidden.iter().map(|h| h.id.clone()).collect()
    }

    /// Drops hidden entries of hand-added games that no longer exist.
    fn clean_hidden(&mut self) {
        let custom = &self.custom;
        self.hidden.retain(|h| h.id.strip_prefix("custom:").is_none_or(|id| custom.iter().any(|g| g.id == id)));
    }

    /// Names entries that were stored as a bare id.
    fn resolve_hidden_names(&mut self, lookup: &HashMap<String, Game>) -> bool {
        let mut changed = false;
        for h in &mut self.hidden {
            let steam = h.id.strip_prefix("steam:").map(|s| s.parse::<u64>().unwrap_or(0));
            if !h.name.is_empty() && (h.steam_app_id != 0 || steam.is_none()) {
                continue;
            }
            let before = h.clone();
            if let Some((name, sid)) = P::resolve_game_name(&h.id, lookup, &self.custom) {
                if h.name.is_empty() {
                    h.name = name;
                }
                if h.steam_app_id == 0 {
                    h.steam_app_id = sid;
                }
            }
            if h.steam_app_id == 0 {
                h.steam_app_id = steam.unwrap_or(0);
            }
            changed |= *h != before;
        }
        changed
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct Index {
    version: u32,
    built_at: u64,
    steam_path: Option<String>,
    steam_apps: Vec<SteamApp>,
    epic_apps: Vec<EpicApp>,
}

#[derive(Clone, Debug)]
struct Current {
    id: String,
    name: String,
    source: String,
    steam_app_id: u64,
    pid: u32,
    started_at: u64,
    icon: String,
}

impl Current {
    fn public(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "source": self.source,
            "steamAppId": self.steam_app_id, "startedAt": self.started_at, "icon": self.icon,
        })
    }
}

struct Detector {
    settings: Settings,
    index: Option<Index>,
    lookup: HashMap<String, Game>,
    known: Vec<KnownGame>,
    known_ignore: Vec<String>,
    current: Option<Current>,
    /// A hidden game that is running: never published, only shown to the user
    /// as "hidden" in the settings.
    hidden_current: Option<Current>,
    miss_count: u32,
    app: Option<AppHandle>,
    wake: Option<tokio::sync::mpsc::UnboundedSender<u64>>,
    scanning: bool,
}

static DET: Mutex<Option<Detector>> = Mutex::new(None);

fn settings_file() -> PathBuf {
    paths::get().file("activity.json")
}
fn index_file() -> PathBuf {
    paths::get().file("activity-index.json")
}

use store::now_ms;

fn with<R>(f: impl FnOnce(&mut Detector) -> R) -> Option<R> {
    DET.lock().as_mut().map(f)
}

impl Detector {
    fn rebuild_lookup(&mut self) {
        let empty_s: Vec<SteamApp> = Vec::new();
        let empty_e: Vec<EpicApp> = Vec::new();
        let (s, e) = match &self.index {
            Some(i) => (&i.steam_apps, &i.epic_apps),
            None => (&empty_s, &empty_e),
        };
        self.lookup = P::build_exe_index(P::IndexInput {
            steam_apps: s,
            epic_apps: e,
            known: &self.known,
            custom: &self.settings.custom,
            ignore: &self.known_ignore,
        });
        if self.settings.resolve_hidden_names(&self.lookup) {
            self.save_settings();
        }
    }

    fn game_count(&self) -> usize {
        let ids: std::collections::HashSet<&String> = self.lookup.values().map(|g| &g.id).collect();
        ids.len()
    }

    fn public_current(&self) -> Value {
        self.current.as_ref().map(Current::public).unwrap_or(Value::Null)
    }

    fn state(&self) -> Value {
        json!({
            "available": true,
            "enabled": self.settings.enabled,
            "current": self.public_current(),
            "custom": self.settings.custom,
            "hidden": self.settings.hidden_ids(),
            "hiddenGames": self.settings.hidden,
            "hiddenCurrent": self.hidden_current.as_ref().map(Current::public),
            "gameCount": self.game_count(),
            "lastScan": self.index.as_ref().map(|i| i.built_at).unwrap_or(0),
        })
    }

    fn save_settings(&self) {
        if let Ok(t) = serde_json::to_string(&self.settings) {
            if let Err(e) = store::save_json(&settings_file(), &t, Value::is_object) {
                eprintln!("activity.json could not be written: {e}");
            }
        }
    }

    fn emit(&self) {
        if let Some(app) = &self.app {
            wins::emit_main(app, "activity-changed", self.public_current());
        }
    }

    /// Redraws the open settings page when a hidden game starts or ends.
    fn emit_state(&self) {
        if let Some(app) = &self.app {
            wins::emit_main(app, "activity-state-changed", self.state());
        }
    }

    fn schedule(&self, ms: u64) {
        if let Some(w) = &self.wake {
            let _ = w.send(ms);
        }
    }
}

fn load_known(app: &AppHandle) -> (Vec<KnownGame>, Vec<String>) {
    let file = paths::resource_dir(app).join("resources").join("activity").join("known-games.json");
    let Ok(text) = std::fs::read_to_string(file) else { return (Vec::new(), Vec::new()) };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return (Vec::new(), Vec::new()) };
    let games = serde_json::from_value(v["games"].clone()).unwrap_or_default();
    let ignore = serde_json::from_value(v["ignore"].clone()).unwrap_or_default();
    (games, ignore)
}

#[cfg(windows)]
fn reg_steam(value: &str) -> Option<RegValue> {
    use winreg::enums::HKEY_CURRENT_USER;
    let key = winreg::RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam").ok()?;
    if let Ok(s) = key.get_value::<String, _>(value) {
        return Some(RegValue::Str(s));
    }
    key.get_value::<u32, _>(value).ok().map(RegValue::Num)
}
#[cfg(not(windows))]
fn reg_steam(_value: &str) -> Option<RegValue> {
    None
}

enum RegValue {
    Str(String),
    Num(u32),
}

fn find_exes(root: &Path) -> Vec<ExeRef> {
    let mut out = Vec::new();
    fn walk(dir: &Path, level: u32, out: &mut Vec<ExeRef>) {
        if out.len() >= 40 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            if out.len() >= 40 {
                return;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_file() && name.to_lowercase().ends_with(".exe") {
                out.push(ExeRef { name, path: entry.path().to_string_lossy().to_string() });
            } else if ft.is_dir() && level < 2 && !P::should_skip_dir(&name) {
                walk(&entry.path(), level + 1, out);
            }
        }
    }
    walk(root, 0, &mut out);
    out
}

fn scan_steam() -> (Option<String>, Vec<SteamApp>) {
    let Some(RegValue::Str(steam_path)) = reg_steam("SteamPath") else { return (None, Vec::new()) };
    let normalized = P::win_normalize(&steam_path);
    let libs = std::fs::read_to_string(Path::new(&normalized).join("steamapps").join("libraryfolders.vdf"))
        .map(|vdf| P::library_paths_from_vdf(&vdf, Some(&normalized)))
        .unwrap_or_else(|_| vec![normalized.clone()]);
    let mut apps = Vec::new();
    for lib in libs {
        let steamapps = Path::new(&lib).join("steamapps");
        let Ok(rd) = std::fs::read_dir(&steamapps) else { continue };
        for entry in rd.flatten() {
            let file = entry.file_name().to_string_lossy().to_lowercase();
            if !(file.starts_with("appmanifest_") && file.ends_with(".acf")) {
                continue;
            }
            let Some(acf) = std::fs::read_to_string(entry.path()).ok().and_then(|t| P::parse_acf(&t)) else { continue };
            // Steamworks Common Redistributables is not a game.
            if acf.appid == 228980 {
                continue;
            }
            let dir = steamapps.join("common").join(&acf.installdir);
            let exes = find_exes(&dir);
            apps.push(SteamApp { appid: acf.appid, name: acf.name, installdir: acf.installdir, exes });
        }
    }
    (Some(normalized), apps)
}

fn scan_epic() -> Vec<EpicApp> {
    let base = std::env::var("PROGRAMDATA").unwrap_or_else(|_| "C:\\ProgramData".into());
    let dir = Path::new(&base).join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().ends_with(".item"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| P::parse_epic_item(&t))
        .collect()
}

fn build_index() -> usize {
    if with(|d| std::mem::replace(&mut d.scanning, true)).unwrap_or(true) {
        return with(|d| d.game_count()).unwrap_or(0);
    }
    let (steam_path, steam_apps) = scan_steam();
    let epic_apps = scan_epic();
    let index = Index { version: INDEX_VERSION, built_at: now_ms(), steam_path, steam_apps, epic_apps };
    if let Ok(t) = serde_json::to_string(&index) {
        let _ = store::write_atomic(&index_file(), t.as_bytes(), false);
    }
    with(|d| {
        d.index = Some(index);
        d.rebuild_lookup();
        d.scanning = false;
        d.game_count()
    })
    .unwrap_or(0)
}

fn running_app_id() -> u64 {
    let installed: Vec<u64> = with(|d| {
        d.index.as_ref().filter(|i| i.steam_path.is_some()).map(|i| i.steam_apps.iter().map(|a| a.appid).collect()).unwrap_or_default()
    })
    .unwrap_or_default();
    if installed.is_empty() {
        return 0;
    }
    let id = match reg_steam("RunningAppID") {
        Some(RegValue::Num(n)) => n as u64,
        Some(RegValue::Str(s)) => {
            let s = s.trim();
            s.strip_prefix("0x").map(|h| u64::from_str_radix(h, 16).unwrap_or(0)).unwrap_or_else(|| s.parse().unwrap_or(0))
        }
        None => 0,
    };
    // Only trust it for an installed game (the value can go stale after a crash).
    if id > 0 && installed.contains(&id) {
        id
    } else {
        0
    }
}

struct ProcInfo {
    exe: String,
    pid: u32,
    start_ms: u64,
    path: String,
}

fn processes() -> Vec<ProcInfo> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut sys) = System::new() else { return Vec::new() };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory().with_exe(UpdateKind::OnlyIfNotSet),
    );
    sys.processes()
        .iter()
        // Nothing under 40 MB is a game; also keeps the scan cheap.
        .filter(|(_, p)| p.memory() > 40_000 * 1024)
        .map(|(pid, p)| ProcInfo {
            exe: p.name().to_string_lossy().to_string(),
            pid: pid.as_u32(),
            start_ms: p.start_time() * 1000,
            path: p.exe().map(|e| e.to_string_lossy().to_string()).unwrap_or_default(),
        })
        .collect()
}

fn poll() {
    let enabled = with(|d| d.settings.enabled).unwrap_or(false);
    if !enabled {
        return;
    }
    let procs = processes();
    if procs.is_empty() {
        return;
    }
    let app_id = running_app_id();
    let list: Vec<Process> = procs.iter().map(|p| Process { exe: p.exe.clone(), pid: p.pid }).collect();
    let (m, changed) = match with(|d| {
        let prev = d.current.as_ref().map(|c| c.id.clone());
        let hidden = d.settings.hidden_ids();
        let m = P::match_processes(&list, &d.lookup, &hidden, app_id, prev.as_deref());
        let hidden_run = if m.is_some() { None } else { P::match_processes(&list, &d.lookup, &[], app_id, None) };
        let hidden_run = hidden_run.filter(|h| hidden.contains(&h.game.id));
        if hidden_run.as_ref().map(|h| &h.game.id) != d.hidden_current.as_ref().map(|c| &c.id) {
            d.hidden_current = hidden_run.map(|h| Current {
                id: h.game.id,
                name: h.game.name,
                source: h.game.source,
                steam_app_id: h.game.steam_app_id,
                pid: h.pid,
                started_at: now_ms(),
                icon: String::new(),
            });
            d.emit_state();
        }
        let changed = match (&m, &d.current) {
            (Some(m), Some(c)) => c.id != m.game.id || c.pid != m.pid,
            (Some(_), None) => true,
            _ => false,
        };
        (m, changed)
    }) {
        Some(v) => v,
        None => return,
    };
    match m {
        Some(m) => {
            with(|d| d.miss_count = 0);
            if changed {
                let info = procs.iter().find(|p| p.pid == m.pid);
                let same_game = with(|d| d.current.as_ref().is_some_and(|c| c.id == m.game.id)).unwrap_or(false);
                let (started_at, icon) = if same_game {
                    with(|d| d.current.as_ref().map(|c| (c.started_at, c.icon.clone()))).flatten().unwrap_or((now_ms(), String::new()))
                } else {
                    let start = info.map(|p| p.start_ms).filter(|&s| s > 0 && s <= now_ms()).unwrap_or_else(now_ms);
                    let path = if !m.game.path.is_empty() { m.game.path.clone() } else { info.map(|p| p.path.clone()).unwrap_or_default() };
                    (start, icon_data_url(&path))
                };
                with(|d| {
                    d.current = Some(Current {
                        id: m.game.id.clone(),
                        name: m.game.name.clone(),
                        source: m.game.source.clone(),
                        steam_app_id: m.game.steam_app_id,
                        pid: m.pid,
                        started_at,
                        icon,
                    });
                    d.emit();
                });
            }
        }
        None => {
            with(|d| {
                if d.current.is_some() {
                    d.miss_count += 1;
                    if d.miss_count >= 2 {
                        d.current = None;
                        d.miss_count = 0;
                        d.emit();
                    }
                }
            });
        }
    }
}

pub fn init(app: AppHandle) {
    let saved = store::load_json(&settings_file(), Value::is_object).good().unwrap_or(Value::Null);
    let mut settings = Settings::from_json(&saved);
    settings.clean_hidden();
    let cached: Option<Index> = std::fs::read_to_string(index_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Index>(&t).ok())
        .filter(|i| i.version == INDEX_VERSION);
    let (known, known_ignore) = load_known(&app);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
    let has_index = cached.is_some();
    let stale = cached.as_ref().is_none_or(|i| now_ms().saturating_sub(i.built_at) > INDEX_MAX_AGE_MS);
    let mut det = Detector {
        settings,
        index: cached,
        lookup: HashMap::new(),
        known,
        known_ignore,
        current: None,
        hidden_current: None,
        miss_count: 0,
        app: Some(app),
        wake: Some(tx),
        scanning: false,
    };
    det.rebuild_lookup();
    *DET.lock() = Some(det);

    // Library scan in the background so start-up is not slowed down.
    if stale {
        let delay = if has_index { 20_000 } else { 3_000 };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay));
            build_index();
        });
    }
    // Poll loop: a message on `rx` re-schedules the next poll sooner.
    tauri::async_runtime::spawn(async move {
        let mut next = Duration::from_millis(if has_index { 4_000 } else { 25_000 });
        loop {
            tokio::select! {
                _ = tokio::time::sleep(next) => {
                    let _ = tauri::async_runtime::spawn_blocking(poll).await;
                    next = if power::on_battery() { POLL_BATTERY } else { POLL };
                }
                msg = rx.recv() => match msg {
                    Some(ms) => next = Duration::from_millis(ms),
                    None => break,
                }
            }
        }
    });
}

pub fn state() -> Value {
    with(|d| d.state()).unwrap_or(json!({ "available": false }))
}

pub fn set_enabled(enabled: bool) -> Value {
    with(|d| {
        d.settings.enabled = enabled;
        d.save_settings();
        if enabled {
            d.schedule(500);
        } else if d.current.take().is_some() {
            d.miss_count = 0;
            d.emit();
        }
        d.state()
    })
    .unwrap_or(Value::Null)
}

pub fn add_custom(game: &Value) -> Value {
    with(|d| {
        let exe = game["exe"].as_str().unwrap_or("").trim().to_string();
        let name: String = game["name"].as_str().unwrap_or("").replace(['\r', '\n'], " ").trim().chars().take(80).collect();
        if !P::is_valid_exe_name(&exe) || name.is_empty() {
            return d.state();
        }
        let id = exe.to_lowercase();
        d.settings.custom.retain(|g| g.id != id);
        d.settings.custom.push(CustomGame {
            id: id.clone(),
            exe,
            name,
            path: game["path"].as_str().map(|p| p.chars().take(400).collect()).unwrap_or_default(),
            steam: 0,
        });
        let hid = format!("custom:{id}");
        d.settings.hidden.retain(|h| h.id != hid);
        d.save_settings();
        d.rebuild_lookup();
        d.schedule(300);
        d.state()
    })
    .unwrap_or(Value::Null)
}

pub fn remove_custom(id: &str) -> Value {
    with(|d| {
        d.settings.custom.retain(|g| g.id != id);
        d.settings.clean_hidden();
        if d.hidden_current.as_ref().is_some_and(|c| c.id == format!("custom:{id}")) {
            d.hidden_current = None;
        }
        d.save_settings();
        d.rebuild_lookup();
        if d.current.as_ref().is_some_and(|c| c.id == format!("custom:{id}")) {
            d.current = None;
            d.emit();
        }
        d.state()
    })
    .unwrap_or(Value::Null)
}

pub fn set_hidden(id: &str, hidden: bool, name: Option<&str>) -> Value {
    with(|d| {
        if id.is_empty() || id.len() > 200 {
            return d.state();
        }
        d.settings.hidden.retain(|h| h.id != id);
        let running = d.current.as_ref().is_some_and(|c| c.id == id);
        if hidden {
            let known = match &d.current {
                Some(c) if running => Some((c.name.clone(), c.steam_app_id)),
                _ => P::resolve_game_name(id, &d.lookup, &d.settings.custom),
            };
            let (name, sid) = known.filter(|(n, _)| !n.is_empty()).unwrap_or_else(|| (name.unwrap_or("").to_string(), 0));
            d.settings.hidden.extend(P::normalize_hidden_list(&json!([{ "id": id, "name": name, "steamAppId": sid }]), 1));
            if running {
                d.hidden_current = d.current.take();
                d.miss_count = 0;
                d.emit();
            }
        } else if d.hidden_current.as_ref().is_some_and(|c| c.id == id) {
            d.hidden_current = None;
        }
        let lookup = std::mem::take(&mut d.lookup);
        d.settings.resolve_hidden_names(&lookup);
        d.lookup = lookup;
        d.save_settings();
        // A game shown again is detected at once and published.
        if !running {
            d.schedule(300);
        }
        d.state()
    })
    .unwrap_or(Value::Null)
}

pub fn rescan() -> Value {
    with(|d| d.scanning = false);
    build_index();
    with(|d| {
        d.schedule(300);
        d.state()
    })
    .unwrap_or(Value::Null)
}

/// Windows with a title, for the "add a game" picker.
pub fn list_running() -> Value {
    let me = std::env::current_exe().ok().and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Value> = Vec::new();
    for (title, path) in windows_with_titles() {
        let exe = P::win_basename(&path).to_string();
        let key = exe.to_lowercase();
        if !P::is_valid_exe_name(&exe) || key == me || P::DEFAULT_IGNORE.contains(&key.as_str()) {
            continue;
        }
        if path.to_lowercase().contains("\\windows\\") || !seen.insert(key) {
            continue;
        }
        out.push(json!({ "exe": exe, "title": title.chars().take(100).collect::<String>(), "path": path }));
    }
    out.sort_by(|a, b| a["title"].as_str().unwrap_or("").to_lowercase().cmp(&b["title"].as_str().unwrap_or("").to_lowercase()));
    out.truncate(60);
    Value::Array(out)
}

#[cfg(windows)]
fn windows_with_titles() -> Vec<(String, String)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<(String, String)>);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return true.into();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, &mut buf);
        let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut pbuf = vec![0u16; 1024];
            let mut size = pbuf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(pbuf.as_mut_ptr()), &mut size).is_ok() {
                out.push((title, String::from_utf16_lossy(&pbuf[..size as usize])));
            }
            let _ = CloseHandle(h);
        }
        true.into()
    }
    let mut out: Vec<(String, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

#[cfg(not(windows))]
fn windows_with_titles() -> Vec<(String, String)> {
    Vec::new()
}

/// The exe's 32×32 shell icon as a PNG data URL (Electron's `app.getFileIcon`).
#[cfg(windows)]
pub fn icon_data_url(exe_path: &str) -> String {
    use base64::Engine;
    use windows::core::HSTRING;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
    if exe_path.is_empty() || !Path::new(exe_path).exists() {
        return String::new();
    }
    unsafe {
        let mut info = SHFILEINFOW::default();
        let path = HSTRING::from(exe_path);
        let r = SHGetFileInfoW(&path, FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
        if r == 0 || info.hIcon.is_invalid() {
            return String::new();
        }
        let hicon = info.hIcon;
        let mut ii = ICONINFO::default();
        let mut result = String::new();
        if GetIconInfo(hicon, &mut ii).is_ok() {
            let hdc = CreateCompatibleDC(None);
            let mut bmp = BITMAP::default();
            GetObjectW(ii.hbmColor.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bmp as *mut _ as *mut _));
            let (w, h) = (bmp.bmWidth.max(1), bmp.bmHeight.max(1));
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(hdc, ii.hbmColor, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            if lines > 0 {
                // BGRA → RGBA; icons without alpha get an opaque alpha channel.
                let has_alpha = px.chunks(4).any(|c| c[3] != 0);
                for c in px.chunks_mut(4) {
                    c.swap(0, 2);
                    if !has_alpha {
                        c[3] = 255;
                    }
                }
                let mut png_bytes = Vec::new();
                {
                    let mut enc = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    if let Ok(mut wr) = enc.write_header() {
                        let _ = wr.write_image_data(&px);
                    }
                }
                if !png_bytes.is_empty() {
                    result = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png_bytes));
                }
            }
            let _ = DeleteDC(hdc);
            let _ = DeleteObject(ii.hbmColor.into());
            let _ = DeleteObject(ii.hbmMask.into());
        }
        let _ = DestroyIcon(hicon);
        result
    }
}

#[cfg(not(windows))]
pub fn icon_data_url(_exe_path: &str) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_settings_formats() {
        let old = Settings::from_json(&json!({ "enabled": false, "custom": [{ "id": "a.exe", "exe": "a.exe", "name": "A" }, { "exe": 5 }], "hidden": ["steam:730", "custom:gone.exe"] }));
        assert!(!old.enabled);
        assert_eq!(old.custom.len(), 1);
        assert_eq!(old.hidden_ids(), ["steam:730", "custom:gone.exe"]);
        let mut next = Settings::from_json(&json!({ "hidden": [{ "id": "steam:730", "name": "CS", "steamAppId": 730 }, { "id": "custom:gone.exe", "name": "x" }, "steam:42"] }));
        assert!(next.enabled);
        next.clean_hidden();
        assert!(next.resolve_hidden_names(&HashMap::new()));
        assert!(!next.resolve_hidden_names(&HashMap::new()), "stable");
        assert_eq!(
            serde_json::to_value(&next).unwrap(),
            json!({ "enabled": true, "custom": [], "hidden": [{ "id": "steam:730", "name": "CS", "steamAppId": 730 }, { "id": "steam:42", "name": "", "steamAppId": 42 }] })
        );
        assert!(Settings::from_json(&Value::Null).enabled);
    }
}
