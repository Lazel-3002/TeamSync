//! "Playing …" game activity (port of js/activity.js). Detection runs
//! natively (`activity` module of the app); this side keeps the current
//! game, publishes it in presence and renders Settings → Activity.

use crate::i18n::{t, tv};
use crate::shell::ui::{esc, game_art_html, icon, since_html, GAMEPAD_SVG};
use crate::{bridge, dom};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use web_sys::{HtmlOptionElement, HtmlSelectElement};

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub source: String,
    pub steam_app_id: i64,
    pub started_at: f64,
    pub icon: String,
}

#[derive(Default)]
struct S {
    current: Option<Game>,
    enabled: bool,
    last_state: Option<Value>,
    injected: bool,
    running_loaded: bool,
}

thread_local! {
    static ST: RefCell<S> = RefCell::new(S { enabled: true, ..Default::default() });
}

fn sanitize(a: &Value) -> Option<Game> {
    let name = a["name"].as_str().map(str::trim).filter(|n| !n.is_empty())?;
    let now = dom::now();
    let started = a["startedAt"].as_f64().filter(|s| *s > 0.0 && *s <= now + 60_000.0).unwrap_or(now);
    Some(Game {
        id: a["id"].as_str().map(str::to_string).unwrap_or_else(|| name.to_string()),
        name: name.chars().take(80).collect(),
        source: a["source"].as_str().unwrap_or("custom").to_string(),
        steam_app_id: a["steamAppId"].as_i64().filter(|v| *v > 0).unwrap_or(0),
        started_at: started,
        icon: a["icon"].as_str().filter(|i| i.starts_with("data:image/png;base64,")).unwrap_or("").to_string(),
    })
}

fn key_of(g: &Option<Game>) -> String {
    g.as_ref().map(|g| format!("{}|{}", g.id, g.started_at)).unwrap_or_default()
}

fn set_current(a: &Value) {
    let next = sanitize(a);
    let same = ST.with(|s| key_of(&s.borrow().current) == key_of(&next));
    if same {
        return;
    }
    ST.with(|s| s.borrow_mut().current = next);
    crate::presence::publish_presence();
    crate::shell::tiles::update("self");
    dom::dispatch(dom::document().as_ref(), "ts:activity");
    if is_settings_open() {
        dom::spawn(render_settings());
    }
}

/// Presence field `{k:'play', n, el, sid?}`.
pub fn presence_field() -> Option<Value> {
    ST.with(|s| {
        let s = s.borrow();
        let g = s.current.as_ref().filter(|_| s.enabled)?;
        let mut out = json!({ "k": "play", "n": g.name, "el": (dom::now() - g.started_at).max(0.0) });
        if g.steam_app_id > 0 {
            out["sid"] = json!(g.steam_app_id);
        }
        Some(out)
    })
}

/// My own activity for tiles/profile: (name, steam id, start, icon).
pub fn mine() -> Option<Game> {
    ST.with(|s| {
        let s = s.borrow();
        s.current.clone().filter(|_| s.enabled)
    })
}

pub fn is_enabled() -> bool {
    ST.with(|s| s.borrow().enabled)
}

pub async fn refresh_state() -> Option<Value> {
    let s = bridge::activity_get_state().await;
    if !s.is_object() {
        return None;
    }
    let injected = ST.with(|st| {
        let mut st = st.borrow_mut();
        st.last_state = Some(s.clone());
        st.enabled = s["enabled"] != json!(false);
        st.injected
    });
    if !injected {
        set_current(&s["current"]);
    }
    Some(s)
}

/// Test hook (E2E): pretend a game is running.
pub fn inject(fake: Option<Value>) {
    ST.with(|s| s.borrow_mut().injected = fake.is_some());
    match fake {
        Some(mut f) => {
            let name = f["name"].as_str().unwrap_or("").to_string();
            f["id"] = json!(format!("test:{name}"));
            if f["source"].is_null() {
                f["source"] = json!("custom");
            }
            set_current(&f)
        }
        None => set_current(&Value::Null),
    }
}

fn is_settings_open() -> bool {
    let panel = dom::qs("[data-settings-content=\"activity\"]");
    let modal = dom::by_id("settings-modal");
    panel.is_some_and(|p| dom::has_class(&p, "active")) && modal.is_some_and(|m| !dom::has_class(&m, "hidden"))
}

fn source_label(source: &str) -> String {
    t(match source {
        "steam" => "activity.sourceSteam",
        "epic" => "activity.sourceEpic",
        "known" => "activity.sourceKnown",
        _ => "activity.sourceCustom",
    })
}

/// Gizle / göster düğmesi: yön düğmenin kendisinde durur (`data-action`).
fn toggle_btn(id: &str, is_hidden: bool, name: &str) -> String {
    format!(
        r#"<button type="button" class="btn-sec btn-sm act-toggle-hidden" data-hid="{}" data-action="{}" data-name="{}">{}</button>"#,
        esc(id),
        if is_hidden { "show" } else { "hide" },
        esc(name),
        esc(&t(if is_hidden { "activity.show" } else { "activity.hide" }))
    )
}

pub async fn render_settings() {
    let Some(root) = dom::by_id("settings-activity-root") else { return };
    // Her açılışta taze durum okunur: eski önbellekle (ya da hiç durum yokken)
    // gizle/göster yanlış yöne çevriliyordu.
    let s = match refresh_state().await {
        Some(s) => s,
        None => ST.with(|s| s.borrow().last_state.clone()).unwrap_or_else(|| json!({ "enabled": true, "custom": [], "hidden": [], "hiddenGames": [] })),
    };
    let cur = ST.with(|st| st.borrow().current.clone());
    let hidden: HashSet<String> = s["hidden"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    // Eski kabuk yalnızca kimlik dizisi verir.
    let hidden_games: Vec<Value> = match s["hiddenGames"].as_array() {
        Some(list) => list.clone(),
        None => s["hidden"].as_array().into_iter().flatten().map(|id| json!({ "id": id, "name": "", "steamAppId": 0 })).collect(),
    };
    let hidden_cur = Some(s["hiddenCurrent"].clone()).filter(|h| cur.is_none() && h.is_object());
    let custom_rows: String = s["custom"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            let id = g["id"].as_str().unwrap_or("");
            let hid = format!("custom:{id}");
            format!(
                r#"
      <div class="act-game-row" data-id="{id}">
        <span class="act-game-icon">{GAMEPAD_SVG}</span>
        <div class="act-game-copy"><strong>{}</strong><small>{}{}</small></div>
        {}
        <button type="button" class="btn-sec btn-sm act-remove" data-id="{id}">{}</button>
      </div>"#,
                esc(g["name"].as_str().unwrap_or("")),
                esc(g["exe"].as_str().unwrap_or("")),
                if hidden.contains(&hid) { format!(" · {}", esc(&t("activity.hiddenBadge"))) } else { String::new() },
                toggle_btn(&hid, hidden.contains(&hid), g["name"].as_str().unwrap_or("")),
                esc(&t("activity.removeGame")),
                id = esc(id),
            )
        })
        .collect();
    let hidden_rows: String = hidden_games
        .iter()
        .map(|h| {
            let id = h["id"].as_str().unwrap_or("");
            let name = h["name"].as_str().unwrap_or("");
            let source = ["steam", "epic", "known", "custom"].iter().find(|p| id.strip_prefix(**p).is_some_and(|r| r.starts_with(':'))).copied().unwrap_or("custom");
            format!(
                r#"
      <div class="act-game-row act-hidden-row" data-hidden-id="{}">
        {}
        <div class="act-game-copy">
          <strong>{}</strong>
          <small>{}{}</small>
        </div>
        {}
      </div>"#,
                esc(id),
                game_art_html(h["steamAppId"].as_i64().unwrap_or(0), None, 36),
                esc(&if name.is_empty() { t("activity.hiddenUnknown") } else { name.to_string() }),
                esc(&source_label(source)),
                if name.is_empty() { format!(" · {}", esc(&tv("activity.hiddenIdLabel", &[("id", &id)]))) } else { String::new() },
                toggle_btn(id, true, name)
            )
        })
        .collect();
    let current_html = match (&cur, &hidden_cur) {
        (None, Some(h)) => format!(
            r#"
          {}
          <div class="act-current-copy">
            <strong>{}</strong>
            <small>{}</small>
            <span class="act-hidden-pill">{} {}</span>
          </div>
          {}
        "#,
            game_art_html(h["steamAppId"].as_i64().unwrap_or(0), h["icon"].as_str(), 64),
            esc(h["name"].as_str().unwrap_or("")),
            esc(&t("activity.hiddenRunning")),
            icon("eyeOff", 13),
            esc(&t("activity.hiddenBadge")),
            toggle_btn(h["id"].as_str().unwrap_or(""), true, h["name"].as_str().unwrap_or(""))
        ),
        (Some(g), _) => format!(
            r#"
          {}
          <div class="act-current-copy">
            <strong>{}</strong>
            <small>{}</small>
            <span class="act-current-time">{GAMEPAD_SVG} {}</span>
          </div>
          {}
        "#,
            game_art_html(g.steam_app_id, Some(&g.icon), 64),
            esc(&g.name),
            esc(&source_label(&g.source)),
            since_html(g.started_at, ""),
            toggle_btn(&g.id, false, &g.name)
        ),
        (None, None) => format!(
            r#"
          <span class="ts-game-art" style="--gs:64px"><span class="ts-game-fallback">{GAMEPAD_SVG}</span></span>
          <div class="act-current-copy"><strong>{}</strong><small>{}</small></div>
        "#,
            esc(&t("activity.none")),
            esc(&t("activity.noneDesc"))
        ),
    };
    let or_empty = |rows: String, key: &str| if rows.is_empty() { format!(r#"<p class="muted">{}</p>"#, esc(&t(key))) } else { rows };
    let list = or_empty(custom_rows, "activity.registeredEmpty");
    let hidden_list = or_empty(hidden_rows, "activity.hiddenEmpty");
    let count = s["gameCount"].as_u64().unwrap_or(0);
    root.set_inner_html(&format!(
        r#"
      <div class="settings-card settings-row">
        <div>
          <strong>{}</strong>
          <p>{}</p>
        </div>
        <label class="switch"><input type="checkbox" id="act-enabled" {}><span class="slider round"></span></label>
      </div>
      <h3 class="settings-section-title">{}</h3>
      <div class="settings-card act-current {}">{current_html}</div>
      <h3 class="settings-section-title">{}</h3>
      <div class="settings-card act-add">
        <select id="act-add-pick"><option value="">{}</option></select>
        <input id="act-add-name" type="text" maxlength="80" placeholder="{}" />
        <button type="button" class="btn-pri" id="act-add-btn">{}</button>
      </div>
      <h3 class="settings-section-title">{}</h3>
      <div class="settings-card act-list">{list}</div>
      <h3 class="settings-section-title">{}</h3>
      <div class="settings-card act-list act-hidden-list" id="act-hidden-list">{hidden_list}</div>
      <div class="act-footer">
        <button type="button" class="btn-sec" id="act-rescan">{}</button>
        <span class="muted" id="act-rescan-status">{}</span>
      </div>"#,
        esc(&t("activity.enable")),
        esc(&t("activity.enableDesc")),
        if s["enabled"] != json!(false) { "checked" } else { "" },
        esc(&t("activity.current")),
        if cur.is_some() { "has-game" } else { "" },
        esc(&t("activity.addTitle")),
        esc(&t("activity.addPick")),
        esc(&t("activity.addName")),
        esc(&t("activity.add")),
        esc(&t("activity.registered")),
        esc(&t("activity.hiddenTitle")),
        esc(&t("activity.rescan")),
        if count > 0 { esc(&tv("activity.rescanDone", &[("n", &count)])) } else { String::new() },
    ));
    bind_settings(&root);
}

fn store_state(next: Value) {
    if next.is_object() {
        ST.with(|s| s.borrow_mut().last_state = Some(next));
    }
}

fn bind_settings(root: &web_sys::HtmlElement) {
    ST.with(|s| s.borrow_mut().running_loaded = false);
    if let Some(cb) = dom::qs_in(root, "#act-enabled") {
        let c2 = cb.clone();
        dom::on_el(&cb, "change", move |_| {
            let on = crate::js::get_bool(c2.as_ref(), "checked").unwrap_or(true);
            dom::spawn(async move {
                let next = bridge::activity_set_enabled(on).await;
                let enabled = next["enabled"] != json!(false);
                if next.is_object() {
                    ST.with(|s| s.borrow_mut().enabled = enabled);
                    store_state(next);
                }
                if !enabled {
                    set_current(&Value::Null);
                }
                crate::presence::publish_presence();
                dom::dispatch(dom::document().as_ref(), "ts:activity");
            });
        });
    }
    for b in dom::qsa_in(root, ".act-toggle-hidden") {
        let id = dom::data(&b, "hid").unwrap_or_default();
        let name = dom::data(&b, "name").unwrap_or_default();
        let hide = dom::data(&b, "action").as_deref() == Some("hide");
        let b2 = b.clone();
        dom::on_el(&b, "click", move |_| {
            dom::set_attr(&b2, "disabled", "");
            let (id, name) = (id.clone(), name.clone());
            dom::spawn(async move {
                let next = bridge::activity_set_hidden(&id, hide, Some(&name)).await;
                store_state(next);
                render_settings().await;
            });
        });
    }
    for b in dom::qsa_in(root, ".act-remove") {
        let id = dom::data(&b, "id").unwrap_or_default();
        dom::on_el(&b, "click", move |_| {
            let id = id.clone();
            dom::spawn(async move {
                store_state(bridge::activity_remove_custom(&id).await);
                render_settings().await;
            });
        });
    }
    if let Some(b) = dom::qs_in(root, "#act-rescan") {
        dom::on_el(&b, "click", |_| {
            dom::set_text_id("act-rescan-status", &t("activity.rescanning"));
            dom::spawn(async {
                let next = bridge::activity_rescan().await;
                if next.is_object() {
                    let n = next["gameCount"].as_u64().unwrap_or(0);
                    store_state(next);
                    dom::set_text_id("act-rescan-status", &tv("activity.rescanDone", &[("n", &n)]));
                }
            });
        });
    }
    let Some(pick) = dom::by_id_as::<HtmlSelectElement>("act-add-pick") else { return };
    let p2 = pick.clone();
    dom::on_el(&pick, "focus", move |_| {
        if ST.with(|s| std::mem::replace(&mut s.borrow_mut().running_loaded, true)) {
            return;
        }
        let p3 = p2.clone();
        dom::spawn(async move {
            let running = bridge::activity_list_running().await;
            for r in running.as_array().into_iter().flatten() {
                let exe = r["exe"].as_str().unwrap_or("");
                let title = r["title"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| {
                    exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe).to_string()
                });
                let o: HtmlOptionElement = dom::create("option").unchecked_into();
                o.set_value(exe);
                o.set_text_content(Some(&format!("{} — {exe}", r["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(exe))));
                dom::set_attr(&o, "data-title", &title);
                dom::set_attr(&o, "data-path", r["path"].as_str().unwrap_or(""));
                let _ = p3.append_child(&o);
            }
        });
    });
    let p4 = pick.clone();
    dom::on_el(&pick, "change", move |_| {
        if let (Some(o), Some(n)) = (p4.selected_options().item(0), dom::input("act-add-name")) {
            let v = crate::js::get_str(o.as_ref(), "value").unwrap_or_default();
            if !v.is_empty() && n.value().trim().is_empty() {
                n.set_value(&dom::attr(&o, "data-title").unwrap_or_default());
            }
        }
    });
    if let Some(b) = dom::qs_in(root, "#act-add-btn") {
        dom::on_el(&b, "click", move |_| {
            let Some(o) = pick.selected_options().item(0) else { return };
            let exe = crate::js::get_str(o.as_ref(), "value").unwrap_or_default();
            if exe.is_empty() {
                return;
            }
            let title = dom::attr(&o, "data-title").unwrap_or_default();
            let typed = dom::input("act-add-name").map(|i| i.value().trim().to_string()).unwrap_or_default();
            let name = [typed, title].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| exe.clone());
            let path = dom::attr(&o, "data-path").unwrap_or_default();
            dom::spawn(async move {
                store_state(bridge::activity_add_custom(&json!({ "exe": exe, "name": name, "path": path })).await);
                render_settings().await;
            });
        });
    }
}

pub fn init() {
    bridge::listen_json::<Value, _>("activity-changed", |a| {
        if !ST.with(|s| s.borrow().injected) {
            set_current(&a);
        }
    });
    // Gizli oyun başlayınca/kapanınca Ayarlar sayfası güncel kalsın.
    bridge::listen_json::<Value, _>("activity-state-changed", |s| {
        if s.is_object() {
            store_state(s);
            if is_settings_open() {
                dom::spawn(render_settings());
            }
        }
    });
    dom::set_timeout(1500, || {
        dom::spawn(async {
            refresh_state().await;
        })
    });
}
