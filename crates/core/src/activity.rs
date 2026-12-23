//! Pure helpers of the "Playing" game detector (port of
//! electron/activity-parsers.js): Valve KeyValues parsing, Steam library and
//! app manifests, Epic manifests, and process → game matching.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A parsed Valve KeyValues node.
#[derive(Debug, Clone, PartialEq)]
pub enum Vdf {
    Str(String),
    Obj(BTreeMap<String, Vdf>),
}

impl Vdf {
    pub fn get(&self, k: &str) -> Option<&Vdf> {
        match self {
            Vdf::Obj(m) => m.get(k),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Vdf::Str(s) => Some(s),
            _ => None,
        }
    }
}

pub fn parse_vdf(text: &str) -> Vdf {
    let src: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    // Stack of (key-in-parent, map).
    let mut stack: Vec<(Option<String>, BTreeMap<String, Vdf>)> = vec![(None, BTreeMap::new())];
    let mut pending: Option<String> = None;
    let read_string = |i: &mut usize| -> String {
        let mut out = String::new();
        *i += 1;
        while *i < src.len() {
            let ch = src[*i];
            if ch == '\\' && *i + 1 < src.len() {
                let next = src[*i + 1];
                out.push(match next {
                    'n' => '\n',
                    't' => '\t',
                    c => c,
                });
                *i += 2;
                continue;
            }
            if ch == '"' {
                *i += 1;
                break;
            }
            out.push(ch);
            *i += 1;
        }
        out
    };
    while i < src.len() {
        let ch = src[i];
        if ch == '"' {
            let token = read_string(&mut i);
            match pending.take() {
                None => pending = Some(token),
                Some(k) => {
                    stack.last_mut().unwrap().1.insert(k, Vdf::Str(token));
                }
            }
        } else if ch == '{' {
            stack.push((pending.take(), BTreeMap::new()));
            i += 1;
        } else if ch == '}' {
            if stack.len() > 1 {
                let (key, map) = stack.pop().unwrap();
                if let Some(k) = key {
                    stack.last_mut().unwrap().1.insert(k, Vdf::Obj(map));
                }
            }
            pending = None;
            i += 1;
        } else if ch == '/' && src.get(i + 1) == Some(&'/') {
            while i < src.len() && src[i] != '\n' {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    // Unclosed objects are attached to their parents.
    while stack.len() > 1 {
        let (key, map) = stack.pop().unwrap();
        if let Some(k) = key {
            stack.last_mut().unwrap().1.insert(k, Vdf::Obj(map));
        }
    }
    Vdf::Obj(stack.pop().unwrap().1)
}

// --- Windows path helpers (Node's path.win32 semantics, enough for our use) ---

pub fn win_normalize(p: &str) -> String {
    let s = p.replace('/', "\\");
    let (prefix, rest) = if let Some(r) = s.strip_prefix("\\\\") {
        ("\\\\".to_string(), r.to_string())
    } else if s.len() >= 2 && s.as_bytes()[1] == b':' {
        let drive = s[..2].to_uppercase();
        let r = s[2..].to_string();
        if r.starts_with('\\') {
            (format!("{drive}\\"), r[1..].to_string())
        } else {
            (drive, r)
        }
    } else if let Some(r) = s.strip_prefix('\\') {
        ("\\".to_string(), r.to_string())
    } else {
        (String::new(), s.clone())
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if prefix.is_empty() {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let trailing = rest.ends_with('\\') && !parts.is_empty();
    let mut out = prefix + &parts.join("\\");
    if trailing {
        out.push('\\');
    }
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

pub fn win_join(a: &str, b: &str) -> String {
    if a.is_empty() {
        return win_normalize(b);
    }
    win_normalize(&format!("{a}\\{b}"))
}

pub fn win_basename(p: &str) -> &str {
    let p = p.trim_end_matches(['\\', '/']);
    match p.rfind(['\\', '/']) {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// libraryfolders.vdf → library folders (old and new format), de-duplicated
/// case-insensitively, the Steam install folder first.
pub fn library_paths_from_vdf(text: &str, steam_path: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut keys: HashSet<String> = HashSet::new();
    let mut add = |p: &str| {
        let n = win_normalize(p);
        let k = n.to_lowercase().trim_end_matches(['\\', '/']).to_string();
        if keys.insert(k) {
            out.push(n);
        }
    };
    if let Some(sp) = steam_path {
        add(sp);
    }
    let data = parse_vdf(text);
    let root = data.get("libraryfolders").or_else(|| data.get("LibraryFolders"));
    if let Some(Vdf::Obj(m)) = root {
        let mut numeric: Vec<(&String, &Vdf)> = m.iter().filter(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())).collect();
        numeric.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
        for (_, entry) in numeric {
            match entry {
                Vdf::Str(s) => add(s),
                Vdf::Obj(_) => {
                    if let Some(p) = entry.get("path").and_then(|v| v.as_str()) {
                        add(p);
                    }
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acf {
    pub appid: u64,
    pub name: String,
    pub installdir: String,
}

pub fn parse_acf(text: &str) -> Option<Acf> {
    let data = parse_vdf(text);
    let app = data.get("AppState").or_else(|| data.get("appstate"))?;
    let appid: u64 = app.get("appid")?.as_str()?.trim().parse().ok()?;
    let name = app.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let installdir = app.get("installdir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if appid == 0 || name.is_empty() || installdir.is_empty() {
        return None;
    }
    Some(Acf { appid, name, installdir })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpicApp {
    pub name: String,
    pub app_name: String,
    pub exe_path: String,
    pub exe: String,
}

pub fn parse_epic_item(text: &str) -> Option<EpicApp> {
    let data: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = data.as_object()?;
    let s = |k: &str| obj.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = s("DisplayName").trim().to_string();
    let install = s("InstallLocation");
    let launch = s("LaunchExecutable");
    if name.is_empty() || install.is_empty() || launch.is_empty() {
        return None;
    }
    if let Some(cats) = obj.get("AppCategories").and_then(|v| v.as_array()) {
        if !cats.is_empty() && !cats.iter().any(|c| c.as_str() == Some("games")) {
            return None;
        }
    }
    let app_name = obj.get("AppName").and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| name.clone());
    Some(EpicApp {
        exe_path: win_join(&install, &launch),
        exe: win_basename(&launch).to_string(),
        name,
        app_name,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub exe: String,
    pub pid: u32,
}

/// `tasklist /fo csv /nh` output → processes (kept for parity/tests).
pub fn parse_tasklist_csv(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix('"')?;
            let end = rest.find('"')?;
            let exe = &rest[..end];
            let after = rest[end..].strip_prefix("\",\"")?;
            let pend = after.find('"')?;
            let pid: u32 = after[..pend].parse().ok()?;
            if exe.is_empty() {
                return None;
            }
            Some(Process { exe: exe.to_string(), pid })
        })
        .collect()
}

pub const DEFAULT_IGNORE: &[&str] = &[
    "steam.exe", "steamwebhelper.exe", "steamservice.exe", "gameoverlayui.exe", "epicgameslauncher.exe",
    "epicwebhelper.exe", "riotclientservices.exe", "riotclientux.exe", "riotclientuxrender.exe", "battle.net.exe",
    "agent.exe", "origin.exe", "eadesktop.exe", "upc.exe", "ubisoftconnect.exe", "galaxyclient.exe",
    "unitycrashhandler64.exe", "unitycrashhandler32.exe", "crashreportclient.exe", "crashpad_handler.exe",
    "easyanticheat.exe", "easyanticheat_eos.exe", "easyanticheat_setup.exe", "beservice.exe", "battleye.exe",
    "unins000.exe", "unins001.exe", "uninstall.exe", "setup.exe", "installer.exe", "vcredist_x64.exe",
    "vcredist_x86.exe", "vc_redist.x64.exe", "vc_redist.x86.exe", "dxsetup.exe", "dotnetfx.exe",
    "launcher.exe", "game.exe", "start.exe", "play.exe", "config.exe", "settings.exe", "updater.exe",
    "update.exe", "crashreporter.exe", "bugreporter.exe", "reporter.exe", "helper.exe", "server.exe",
    "electron.exe", "teamsync.exe", "node.exe", "cmd.exe", "conhost.exe", "explorer.exe", "python.exe",
    "pythonw.exe", "java.exe", "discord.exe", "chrome.exe", "msedge.exe", "firefox.exe", "code.exe",
    "msedgewebview2.exe",
];

const SKIP_DIRS: &[&str] = &[
    "_commonredist", "redist", "redistributables", "directx", "vcredist", "dotnet", "support", "installers",
    "__installer", "easyanticheat", "battleye", "engine", "tools", "prereqs",
];

pub fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name.to_lowercase().as_str())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeRef {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamApp {
    pub appid: u64,
    pub name: String,
    #[serde(default)]
    pub installdir: String,
    #[serde(default)]
    pub exes: Vec<ExeRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownGame {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub exe: Vec<String>,
    #[serde(default)]
    pub steam: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomGame {
    pub id: String,
    pub exe: String,
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub steam: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    pub name: String,
    pub source: String,
    pub steam_app_id: u64,
    #[serde(default)]
    pub path: String,
    pub priority: u8,
}

#[derive(Default)]
pub struct IndexInput<'a> {
    pub steam_apps: &'a [SteamApp],
    pub epic_apps: &'a [EpicApp],
    pub known: &'a [KnownGame],
    pub custom: &'a [CustomGame],
    pub ignore: &'a [String],
}

/// exe (lower-case) → game. Priority: custom > Epic > Steam > known list.
/// Generic names only match when added by hand.
pub fn build_exe_index(input: IndexInput) -> HashMap<String, Game> {
    let ignore: HashSet<String> = DEFAULT_IGNORE
        .iter()
        .map(|s| s.to_string())
        .chain(input.ignore.iter().map(|s| s.to_lowercase()))
        .collect();
    let mut index: HashMap<String, Game> = HashMap::new();
    let mut put = |exe: &str, game: Game, force: bool| {
        let key = exe.to_lowercase();
        if !key.ends_with(".exe") {
            return;
        }
        if !force && ignore.contains(&key) {
            return;
        }
        if !force {
            if let Some(existing) = index.get(&key) {
                if existing.priority >= game.priority {
                    return;
                }
            }
        }
        index.insert(key, game);
    };
    for g in input.known {
        for exe in &g.exe {
            put(exe, Game { id: format!("known:{}", g.id), name: g.name.clone(), source: "known".into(), steam_app_id: g.steam, path: String::new(), priority: 1 }, false);
        }
    }
    for app in input.steam_apps {
        for exe in &app.exes {
            put(&exe.name, Game { id: format!("steam:{}", app.appid), name: app.name.clone(), source: "steam".into(), steam_app_id: app.appid, path: exe.path.clone(), priority: 2 }, false);
        }
    }
    for app in input.epic_apps {
        put(&app.exe, Game { id: format!("epic:{}", app.app_name), name: app.name.clone(), source: "epic".into(), steam_app_id: 0, path: app.exe_path.clone(), priority: 3 }, false);
    }
    for g in input.custom {
        put(&g.exe, Game { id: format!("custom:{}", g.id), name: g.name.clone(), source: "custom".into(), steam_app_id: g.steam, path: g.path.clone(), priority: 4 }, true);
    }
    index
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub game: Game,
    pub pid: u32,
    pub exe: String,
}

/// Picks the game being played from the running processes.
pub fn match_processes(
    processes: &[Process],
    index: &HashMap<String, Game>,
    hidden: &[String],
    running_app_id: u64,
    previous_id: Option<&str>,
) -> Option<Match> {
    let mut candidates: Vec<Match> = processes
        .iter()
        .filter_map(|p| {
            let game = index.get(&p.exe.to_lowercase())?;
            if hidden.iter().any(|h| h == &game.id) {
                return None;
            }
            Some(Match { game: game.clone(), pid: p.pid, exe: p.exe.clone() })
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    if running_app_id != 0 {
        if let Some(m) = candidates.iter().find(|c| c.game.steam_app_id == running_app_id && c.game.source == "steam") {
            return Some(m.clone());
        }
    }
    if let Some(prev) = previous_id {
        if let Some(m) = candidates.iter().find(|c| c.game.id == prev) {
            return Some(m.clone());
        }
    }
    // Stable sort by descending priority (same order as Array.prototype.sort).
    candidates.sort_by(|a, b| b.game.priority.cmp(&a.game.priority));
    candidates.into_iter().next()
}

/// A game the user hides from others. Stored with its name so that the
/// settings can list it after it was uninstalled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiddenGame {
    pub id: String,
    pub name: String,
    pub steam_app_id: u64,
}

/// Reads both formats of `hidden` in activity.json: a list of ids (up to
/// 1.0.19) and a list of `{id, name, steamAppId}`.
pub fn normalize_hidden_list(raw: &serde_json::Value, limit: usize) -> Vec<HiddenGame> {
    let mut out: Vec<HiddenGame> = Vec::new();
    for item in raw.as_array().into_iter().flatten() {
        let Some(id) = item.as_str().or_else(|| item["id"].as_str()).map(str::trim) else { continue };
        if id.is_empty() || id.chars().count() > 200 || out.iter().any(|h| h.id == id) {
            continue;
        }
        let name = item["name"].as_str().unwrap_or("").replace(['\r', '\n'], " ").trim().chars().take(80).collect();
        out.push(HiddenGame { id: id.to_string(), name, steam_app_id: item["steamAppId"].as_u64().unwrap_or(0) });
    }
    out.truncate(limit);
    out
}

/// Name and Steam appid of a game id: games added by hand, then the exe index.
pub fn resolve_game_name(id: &str, index: &HashMap<String, Game>, custom: &[CustomGame]) -> Option<(String, u64)> {
    if let Some(cid) = id.strip_prefix("custom:") {
        return custom.iter().find(|c| c.id == cid).map(|c| (c.name.clone(), c.steam));
    }
    if let Some(g) = index.values().find(|g| g.id == id) {
        return Some((g.name.clone(), g.steam_app_id));
    }
    // An uninstalled Steam game: the known-games list may have the same appid.
    let sid: u64 = id.strip_prefix("steam:")?.parse().ok()?;
    index.values().find(|g| g.steam_app_id == sid).map(|g| (g.name.clone(), sid))
}

pub fn is_valid_exe_name(s: &str) -> bool {
    let len = s.chars().count();
    if !(5..=104).contains(&len) || !s.to_lowercase().ends_with(".exe") {
        return false;
    }
    let stem = &s[..s.len() - 4];
    !stem.is_empty()
        && stem.chars().count() <= 100
        && stem.chars().all(|c| c.is_alphanumeric() || c == '_' || " .()+'&!,-".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY_VDF: &str = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"1229490\"\t\t\"3886368657\"\n\t\t}\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}";
    const ACF: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"1229490\"\n\t\"name\"\t\t\"ULTRAKILL\"\n\t\"installdir\"\t\t\"ULTRAKILL\"\n\t\"StateFlags\"\t\t\"4\"\n}";

    #[test]
    fn parses_steam_and_epic() {
        let libs = library_paths_from_vdf(LIBRARY_VDF, Some("c:/program files (x86)/steam"));
        assert_eq!(libs.len(), 2, "{libs:?}");
        assert!(libs.iter().any(|l| l.to_lowercase().ends_with("steamlibrary")));
        assert_eq!(parse_acf(ACF), Some(Acf { appid: 1229490, name: "ULTRAKILL".into(), installdir: "ULTRAKILL".into() }));
        assert_eq!(parse_acf("\"Other\" { }"), None);

        let epic_item = r#"{"DisplayName":"Celeste","InstallLocation":"C:\\Program Files\\Epic Games\\Celeste","LaunchExecutable":"Celeste.exe","AppName":"Salt","AppCategories":["public","games","applications"]}"#;
        let epic = parse_epic_item(epic_item).unwrap();
        assert_eq!(epic.name, "Celeste");
        assert_eq!(epic.exe, "Celeste.exe");
        assert_eq!(epic.exe_path, "C:\\Program Files\\Epic Games\\Celeste\\Celeste.exe");
        assert_eq!(parse_epic_item(r#"{"DisplayName":"Unreal Engine","InstallLocation":"C:\\UE","LaunchExecutable":"UnrealEditor.exe","AppName":"UE","AppCategories":["engines"]}"#), None);
        assert_eq!(parse_epic_item("not json"), None);
    }

    #[test]
    fn matches_games() {
        let tasklist = [
            "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"",
            "\"chrome.exe\",\"1200\",\"Console\",\"1\",\"250.000 K\"",
            "\"UnityCrashHandler64.exe\",\"4410\",\"Console\",\"1\",\"60.000 K\"",
            "\"ULTRAKILL.exe\",\"4400\",\"Console\",\"1\",\"1.200.000 K\"",
            "\"Liar's Bar.exe\",\"5000\",\"Console\",\"1\",\"900.000 K\"",
        ]
        .join("\r\n");
        let procs = parse_tasklist_csv(&tasklist);
        assert_eq!(procs.len(), 5);
        assert_eq!(procs[3], Process { exe: "ULTRAKILL.exe".into(), pid: 4400 });
        assert_eq!(procs[4].exe, "Liar's Bar.exe");

        let epic = parse_epic_item(r#"{"DisplayName":"Celeste","InstallLocation":"C:\\Epic\\Celeste","LaunchExecutable":"Celeste.exe","AppName":"Salt"}"#).unwrap();
        let known = vec![
            KnownGame { id: "liarsbar".into(), name: "Liar's Bar".into(), exe: vec!["Liar's Bar.exe".into()], steam: 3097560 },
            KnownGame { id: "x".into(), name: "Known ULTRAKILL".into(), exe: vec!["ULTRAKILL.exe".into()], steam: 0 },
        ];
        let steam = vec![SteamApp {
            appid: 1229490,
            name: "ULTRAKILL".into(),
            installdir: String::new(),
            exes: vec![
                ExeRef { name: "ULTRAKILL.exe".into(), path: "C:\\g\\ULTRAKILL.exe".into() },
                ExeRef { name: "UnityCrashHandler64.exe".into(), path: "C:\\g\\UnityCrashHandler64.exe".into() },
            ],
        }];
        let custom = vec![CustomGame { id: "launcher.exe".into(), exe: "launcher.exe".into(), name: "Benim Oyunum".into(), path: String::new(), steam: 0 }];
        let epics = vec![epic];
        let index = build_exe_index(IndexInput { steam_apps: &steam, epic_apps: &epics, known: &known, custom: &custom, ignore: &[] });
        assert_eq!(index["ultrakill.exe"].source, "steam");
        assert!(!index.contains_key("unitycrashhandler64.exe"));
        assert_eq!(index["celeste.exe"].source, "epic");
        assert_eq!(index["launcher.exe"].name, "Benim Oyunum");

        let both = match_processes(&procs, &index, &[], 1229490, None).unwrap();
        assert_eq!(both.game.id, "steam:1229490");
        assert_eq!(both.pid, 4400);
        let hidden = match_processes(&procs, &index, &["steam:1229490".into()], 0, None).unwrap();
        assert_eq!(hidden.game.id, "known:liarsbar");
        let stay = match_processes(&procs, &index, &[], 0, Some("known:liarsbar")).unwrap();
        assert_eq!(stay.game.id, "known:liarsbar");
        assert!(match_processes(&[Process { exe: "chrome.exe".into(), pid: 1 }], &index, &[], 0, None).is_none());
    }

    #[test]
    fn hidden_games() {
        use serde_json::json;
        let long = "x".repeat(201);
        let list = normalize_hidden_list(
            &json!(["steam:730", " custom:x.exe ", { "id": "steam:730", "name": "twice" }, { "id": "epic:a", "name": " A\nB ", "steamAppId": 5 }, 7, null, "", long, { "id": "e", "steamAppId": -1 }]),
            500,
        );
        let ids: Vec<&str> = list.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["steam:730", "custom:x.exe", "epic:a", "e"]);
        assert_eq!(list[2], HiddenGame { id: "epic:a".into(), name: "A B".into(), steam_app_id: 5 });
        assert_eq!(list[3].steam_app_id, 0);
        assert!(normalize_hidden_list(&json!({ "a": 1 }), 5).is_empty());
        assert_eq!(normalize_hidden_list(&serde_json::to_value(&list).unwrap(), 2), list[..2]);

        let custom = [CustomGame { id: "x.exe".into(), exe: "x.exe".into(), name: "Mine".into(), path: String::new(), steam: 0 }];
        let known = [KnownGame { id: "cs2".into(), name: "CS 2".into(), exe: vec!["cs2.exe".into()], steam: 730 }];
        let index = build_exe_index(IndexInput { known: &known, custom: &custom, ..Default::default() });
        assert_eq!(resolve_game_name("custom:x.exe", &index, &custom), Some(("Mine".into(), 0)));
        assert_eq!(resolve_game_name("custom:y.exe", &index, &custom), None);
        assert_eq!(resolve_game_name("steam:730", &index, &custom), Some(("CS 2".into(), 730)));
        assert_eq!(resolve_game_name("steam:1", &index, &custom), None);
    }

    #[test]
    fn known_games_list_is_valid() {
        let text = include_str!("../../../resources/activity/known-games.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let games: Vec<KnownGame> = serde_json::from_value(v["games"].clone()).unwrap();
        assert!(games.len() > 100);
        for g in games {
            assert!(!g.id.is_empty() && !g.name.is_empty() && !g.exe.is_empty(), "{g:?}");
            assert!(g.exe.iter().all(|e| e.to_lowercase().ends_with(".exe")));
        }
    }

    #[test]
    fn paths() {
        assert_eq!(win_normalize("c:/a//b/./c/../d\\"), "C:\\a\\b\\d\\");
        assert_eq!(win_basename("C:\\x\\y.exe"), "y.exe");
        assert!(is_valid_exe_name("Liar's Bar.exe"));
        assert!(!is_valid_exe_name("evil<.exe"));
    }
}
