//! Themes: built-in themes, the custom palette editor, ready presets, saved and
//! favourite palettes, simple UI (port of renderer.js L9507-10063).
//! Everything here previews live; only Save in the settings window persists.

use crate::i18n::{self, t};
use crate::settings::{mark_settings_dirty, USER_MOTION_FX_KEY, USER_SIMPLE_UI_KEY, USER_THEME_KEY};
use crate::shell::ui::icon;
use crate::{bridge, dom, storage, toast};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement};

pub const APP_THEMES: [&str; 6] = ["aurora", "black", "navy", "white", "violet", "custom"];
const CUSTOM_BG_KEY: &str = "teamsync_custom_bg";
const CUSTOM_ACCENT_KEY: &str = "teamsync_custom_accent";
const CUSTOM_BUTTON_KEY: &str = "teamsync_custom_button";
const SAVED_PALETTES_KEY: &str = "teamsync_saved_palettes";
const FAVORITE_PALETTES_KEY: &str = "teamsync_favorite_palettes";
const SAVED_PALETTES_MAX: usize = 60;

#[derive(Clone, PartialEq)]
pub struct Colors {
    pub bg: String,
    pub accent: String,
    pub button: String,
}

const DEFAULTS: (&str, &str, &str) = ("#1a1130", "#a855f7", "#8b5cf6");

/// id, Turkish fallback name, bg, accent, button.
const CUSTOM_PRESETS: [(&str, &str, &str, &str, &str); 14] = [
    ("blurple", "Blurple", "#1e1f22", "#5865f2", "#4752c4"),
    ("night", "Gece", "#2b2d31", "#7289da", "#5865f2"),
    ("light", "Açık", "#f2f3f5", "#5865f2", "#4752c4"),
    ("violetNeon", "Mor Neon", "#21152f", "#a855f7", "#8b5cf6"),
    ("berry", "Berry Glow", "#2a1628", "#eb459e", "#d9428a"),
    ("ocean", "Okyanus", "#102a43", "#00b0f4", "#3ba7ff"),
    ("mint", "Mint Status", "#102b24", "#23a55a", "#1a8a4a"),
    ("amber", "Amber Club", "#321b12", "#f0a61a", "#e87924"),
    ("rose", "Rose Quartz", "#321720", "#f23f42", "#d83b43"),
    ("graphite", "Grafit", "#18191c", "#b5bac1", "#4e5058"),
    ("lavender", "Lavanta Açık", "#f4f1fb", "#7c5cff", "#6c4df6"),
    ("aqua", "Aqua Glass", "#e9f7f6", "#00a8a8", "#0e7490"),
    ("forest", "Orman Gece", "#0d211c", "#34d399", "#059669"),
    ("sunset", "Sunset Club", "#2b1621", "#ff6b9d", "#f97316"),
];

/// id (= theme), name key, bg, accent, button. Renkler style.css içindeki
/// --bg-dark / --acc / --acc-btn ile aynı: kart ne gösteriyorsa o uygulanır.
const BUILT_IN: [(&str, &str, &str, &str, &str); 6] = [
    ("aurora", "settings.themeAurora", "#20162b", "#d05ca8", "#4f5fe0"),
    ("black", "settings.themeBlack", "#0a0a0c", "#8b8d98", "#a5a7b3"),
    ("navy", "settings.themeNavy", "#081426", "#3b82f6", "#2563eb"),
    ("white", "settings.themeWhite", "#f3f6fb", "#2563eb", "#2563eb"),
    ("violet", "settings.themeViolet", "#f6f4fc", "#8b5cf6", "#7c3aed"),
    ("custom", "settings.themeCustom", "#1a1130", "#a855f7", "#8b5cf6"),
];

/// Preset names per language, in CUSTOM_PRESETS order.
const PRESET_LABELS: [(&str, [&str; 14]); 13] = [
    ("tr", ["Blurple", "Gece", "Açık", "Mor Neon", "Berry Parıltısı", "Okyanus", "Nane", "Amber Kulüp", "Gül Kuvars", "Grafit", "Açık Lavanta", "Aqua Cam", "Orman Gecesi", "Gün Batımı"]),
    ("en", ["Blurple", "Midnight", "Light", "Neon Violet", "Berry Glow", "Ocean", "Mint", "Amber Club", "Rose Quartz", "Graphite", "Light Lavender", "Aqua Glass", "Forest Night", "Sunset Club"]),
    ("de", ["Blurple", "Nacht", "Hell", "Neon-Violett", "Beerenlicht", "Ozean", "Minze", "Bernstein", "Rosenquarz", "Graphit", "Helles Lavendel", "Aqua-Glas", "Waldnacht", "Sonnenuntergang"]),
    ("es", ["Blurple", "Noche", "Claro", "Violeta Neón", "Brillo Baya", "Océano", "Menta", "Club Ámbar", "Cuarzo Rosa", "Grafito", "Lavanda Clara", "Cristal Aqua", "Noche de Bosque", "Atardecer"]),
    ("fr", ["Blurple", "Nuit", "Clair", "Violet Néon", "Éclat Baie", "Océan", "Menthe", "Club Ambre", "Quartz Rose", "Graphite", "Lavande Claire", "Verre Aqua", "Nuit Forêt", "Coucher de soleil"]),
    ("pt-BR", ["Blurple", "Noite", "Claro", "Violeta Neon", "Brilho de Frutas", "Oceano", "Menta", "Clube Âmbar", "Quartzo Rosa", "Grafite", "Lavanda Clara", "Vidro Aqua", "Noite na Floresta", "Pôr do Sol"]),
    ("ru", ["Blurple", "Ночь", "Светлая", "Неоновый фиолетовый", "Ягодное сияние", "Океан", "Мята", "Янтарь", "Розовый кварц", "Графит", "Светлая лаванда", "Аква-стекло", "Лесная ночь", "Закат"]),
    ("ar", ["Blurple", "ليل", "فاتح", "بنفسجي نيون", "توهج التوت", "المحيط", "نعناع", "عنبر", "كوارتز وردي", "جرافيت", "لافندر فاتح", "زجاج مائي", "ليلة الغابة", "غروب الشمس"]),
    ("kk", ["Blurple", "Түн", "Ашық", "Неон күлгін", "Жидек жарқылы", "Мұхит", "Жалбыз", "Кәріптас", "Раушан кварцы", "Графит", "Ашық лаванда", "Аква шыны", "Орман түні", "Күн батуы"]),
    ("tk", ["Blurple", "Gije", "Açyk", "Neon gyrmyzy", "Miwe ýalkymy", "Okean", "Nanä", "Amber", "Gül kwarsy", "Grafit", "Açyk lawanda", "Aqua aýna", "Tokaý gijesi", "Gün ýaşmagy"]),
    ("mn", ["Blurple", "Шөнө", "Цайвар", "Неон ягаан", "Жимсний туяа", "Далай", "Гаа", "Хув", "Ягаан кварц", "Графит", "Цайвар лаванда", "Аква шил", "Ойн шөнө", "Нар жаргах"]),
    ("zh-CN", ["Blurple", "夜色", "浅色", "霓虹紫", "莓果光", "海洋", "薄荷", "琥珀", "玫瑰石英", "石墨", "浅薰衣草", "水光玻璃", "森林之夜", "日落"]),
    ("ja", ["ブループル", "ナイト", "ライト", "ネオンバイオレット", "ベリーグロー", "オーシャン", "ミント", "アンバークラブ", "ローズクォーツ", "グラファイト", "ライトラベンダー", "アクアグラス", "フォレストナイト", "サンセット"]),
];

const SWATCHES: [(&str, [&str; 8]); 3] = [
    ("bg", ["#071f1a", "#0b2a23", "#102b24", "#143b32", "#1a1130", "#21152f", "#2b1621", "#f2f3f5"]),
    ("accent", ["#10b981", "#14b8a6", "#22c55e", "#34d399", "#06b6d4", "#3b82f6", "#a855f7", "#eb459e"]),
    ("button", ["#059669", "#0d9488", "#16a34a", "#0f766e", "#0891b2", "#2563eb", "#8b5cf6", "#d946ef"]),
];

pub fn is_hex(v: &str) -> bool {
    v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn user_theme() -> String {
    storage::get(USER_THEME_KEY).filter(|s| APP_THEMES.contains(&s.as_str())).unwrap_or_else(|| "aurora".into())
}

pub fn simple_ui_enabled() -> bool {
    storage::get(USER_SIMPLE_UI_KEY).as_deref() != Some("0")
}

pub fn apply_simple_ui(enabled: bool, persist: bool) -> bool {
    let _ = dom::html().set_attribute("data-simple-ui", if enabled { "1" } else { "0" });
    if let Some(i) = dom::input("user-settings-simple-ui") {
        i.set_checked(enabled);
    }
    if persist {
        storage::set(USER_SIMPLE_UI_KEY, if enabled { "1" } else { "0" });
    }
    enabled
}

/// Hareketli süsler (ışıklar, açılış animasyonları): varsayılan KAPALI.
pub fn motion_fx_enabled() -> bool {
    storage::get(USER_MOTION_FX_KEY).as_deref() == Some("1")
}

pub fn apply_motion_fx(enabled: bool, persist: bool) {
    let v = if enabled { "1" } else { "0" };
    dom::set_attr(&dom::html(), "data-motion-fx", v);
    dom::set_checked("user-settings-motion-fx", enabled);
    if persist {
        storage::set(USER_MOTION_FX_KEY, v);
    }
}

pub fn hex_luminance(hex: &str) -> f64 {
    let c = hex.trim_start_matches('#');
    if c.len() != 6 {
        return 0.0;
    }
    let chan = |s: &str| {
        let x = u8::from_str_radix(s, 16).unwrap_or(0) as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(&c[0..2]) + 0.7152 * chan(&c[2..4]) + 0.0722 * chan(&c[4..6])
}

pub fn custom_colors() -> Colors {
    let get = |k: &str, d: &str| storage::get(k).filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string());
    Colors { bg: get(CUSTOM_BG_KEY, DEFAULTS.0), accent: get(CUSTOM_ACCENT_KEY, DEFAULTS.1), button: get(CUSTOM_BUTTON_KEY, DEFAULTS.2) }
}

fn sync_swatch_state(colors: &Colors) {
    for wrap in dom::qsa("[data-custom-swatches-for]") {
        let role = dom::data(&wrap, "customSwatchesFor").unwrap_or_default();
        let value = match role.as_str() {
            "bg" => &colors.bg,
            "accent" => &colors.accent,
            _ => &colors.button,
        }
        .to_lowercase();
        for sw in dom::qsa_in(&wrap, ".settings-theme-color-swatch") {
            dom::toggle_class(&sw, "active", dom::data(&sw, "color").unwrap_or_default().to_lowercase() == value);
        }
    }
}

fn render_swatches() {
    for wrap in dom::qsa("[data-custom-swatches-for]") {
        let role = dom::data(&wrap, "customSwatchesFor").unwrap_or_default();
        let colors = SWATCHES.iter().find(|(r, _)| *r == role).map(|(_, c)| c.to_vec()).unwrap_or_default();
        wrap.set_inner_html(
            &colors
                .iter()
                .map(|c| format!(r#"<button type="button" class="settings-theme-color-swatch" data-color="{c}" style="background-color:{c}" title="{u}" aria-label="{u}"></button>"#, u = c.to_uppercase()))
                .collect::<String>(),
        );
        let role2 = role.clone();
        dom::on_el(&wrap, "click", move |e| {
            let Some(sw) = dom::closest(&e, ".settings-theme-color-swatch") else { return };
            if let Some(input) = dom::input(&format!("settings-custom-{role2}")) {
                input.set_value(&dom::data(&sw, "color").unwrap_or_default());
                if let Ok(ev) = web_sys::Event::new_with_event_init_dict("input", &{
                    let i = web_sys::EventInit::new();
                    i.set_bubbles(true);
                    i
                }) {
                    let _ = input.dispatch_event(&ev);
                }
            }
        });
    }
    sync_swatch_state(&custom_colors());
}

/// Applies the colours to :root (preview included); `persist` writes them.
/// Text colour follows the background luminance so light backgrounds stay legible.
pub fn apply_custom_colors(c: &Colors, persist: bool) {
    let root = dom::html();
    let st = root.style();
    let _ = st.set_property("--custom-bg", &c.bg);
    let _ = st.set_property("--custom-accent", &c.accent);
    if !c.button.is_empty() {
        let _ = st.set_property("--custom-button", &c.button);
    }
    let light = hex_luminance(&c.bg) > 0.5;
    let _ = st.set_property("--custom-text-main", if light { "#172033" } else { "#f5f5f5" });
    let _ = st.set_property("--custom-text-mut", if light { "#5b6472" } else { "#b7b2c4" });
    let _ = st.set_property("--custom-status-online", if light { "#2f7d62" } else { "#91bca5" });
    sync_swatch_state(c);
    if persist {
        storage::set(CUSTOM_BG_KEY, &c.bg);
        storage::set(CUSTOM_ACCENT_KEY, &c.accent);
        if !c.button.is_empty() {
            storage::set(CUSTOM_BUTTON_KEY, &c.button);
        }
    }
}

fn active_theme() -> String {
    dom::html().get_attribute("data-theme").filter(|t| APP_THEMES.contains(&t.as_str())).unwrap_or_else(user_theme)
}

fn editor_value(id: &str) -> Option<String> {
    dom::input(id).map(|i| i.value()).filter(|v| is_hex(v))
}

fn editor_colors() -> Colors {
    let s = custom_colors();
    Colors {
        bg: editor_value("settings-custom-bg").unwrap_or(s.bg).to_lowercase(),
        accent: editor_value("settings-custom-accent").unwrap_or(s.accent).to_lowercase(),
        button: editor_value("settings-custom-button").unwrap_or(s.button).to_lowercase(),
    }
}

fn preset_label(id: &str, name_key: Option<&str>, fallback: &str) -> String {
    if let Some(k) = name_key {
        return t(k);
    }
    let idx = CUSTOM_PRESETS.iter().position(|p| p.0 == id);
    let lang = i18n::lang();
    let row = |l: &str| PRESET_LABELS.iter().find(|(x, _)| *x == l).map(|(_, v)| *v);
    idx.and_then(|i| row(&lang).or_else(|| row("en")).map(|r| r[i].to_string())).unwrap_or_else(|| fallback.to_string())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedPalette {
    id: String,
    name: String,
    bg: String,
    accent: String,
    button: String,
    #[serde(default)]
    saved_at: f64,
}

struct Card {
    id: String,
    kind: &'static str,
    theme: Option<String>,
    label: String,
    bg: String,
    accent: String,
    button: String,
}

fn read_list<T: serde::de::DeserializeOwned>(key: &str) -> Vec<T> {
    let raw: Vec<serde_json::Value> = storage::get(key).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
}

fn write_list<T: Serialize>(key: &str, list: &[T]) {
    if let Ok(s) = serde_json::to_string(list) {
        storage::try_set(key, &s);
    }
}

fn saved_palettes() -> Vec<SavedPalette> {
    read_list::<SavedPalette>(SAVED_PALETTES_KEY).into_iter().filter(|p| is_hex(&p.bg) && is_hex(&p.accent) && is_hex(&p.button)).collect()
}

fn favorites() -> Vec<String> {
    read_list(FAVORITE_PALETTES_KEY)
}

/// Favourites first (most recently starred first), others keep their order.
fn sort_by_favorite(list: Vec<Card>) -> Vec<Card> {
    let fav = favorites();
    let mut v: Vec<(usize, Card)> = list.into_iter().enumerate().collect();
    v.sort_by_key(|(i, c)| (fav.iter().position(|f| *f == c.id).unwrap_or(usize::MAX), *i));
    v.into_iter().map(|(_, c)| c).collect()
}

fn toggle_favorite(id: &str) {
    let keep_focus = dom::active_element().is_some_and(|a| {
        a.class_list().contains("settings-theme-preset-star") && dom::closest_el(&a, ".settings-theme-preset-swatch").and_then(|c| dom::data(&c, "presetId")).as_deref() == Some(id)
    });
    let mut fav = favorites();
    if let Some(i) = fav.iter().position(|f| f == id) {
        fav.remove(i);
    } else {
        fav.insert(0, id.to_string());
    }
    write_list(FAVORITE_PALETTES_KEY, &fav);
    render_saved_palettes();
    render_presets();
    if keep_focus {
        if let Some(s) = dom::qs(&format!(r#".settings-theme-preset-swatch[data-preset-id="{}"] .settings-theme-preset-star"#, crate::util::css_escape(id))) {
            let _ = s.focus();
        }
    }
}

fn save_current_palette(raw_name: &str) -> SavedPalette {
    let cur = custom_colors();
    let val = |id: &str, d: &str| dom::input(id).map(|i| i.value()).filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string());
    let list = saved_palettes();
    let trimmed: String = raw_name.trim().chars().take(24).collect();
    let name = if trimmed.is_empty() { format!("{} {}", t("settings.themePaletteFallback"), list.len() + 1) } else { trimmed };
    let now = dom::now();
    let p = SavedPalette {
        id: format!("saved-{}-{}", crate::util::to_base36(now as u64), &crate::util::rand_hex(2)),
        name,
        bg: val("settings-custom-bg", &cur.bg),
        accent: val("settings-custom-accent", &cur.accent),
        button: val("settings-custom-button", &cur.button),
        saved_at: now,
    };
    let mut next = vec![p.clone()];
    next.extend(list);
    next.truncate(SAVED_PALETTES_MAX);
    write_list(SAVED_PALETTES_KEY, &next);
    render_saved_palettes();
    p
}

fn delete_saved_palette(id: &str) {
    let list: Vec<SavedPalette> = saved_palettes().into_iter().filter(|p| p.id != id).collect();
    write_list(SAVED_PALETTES_KEY, &list);
    let fav = favorites();
    if fav.iter().any(|f| f == id) {
        write_list(FAVORITE_PALETTES_KEY, &fav.into_iter().filter(|f| f != id).collect::<Vec<_>>());
    }
    render_saved_palettes();
    render_presets();
}

pub fn set_editor(c: &Colors) {
    for (role, v) in [("bg", &c.bg), ("accent", &c.accent), ("button", &c.button)] {
        dom::set_value(&format!("settings-custom-{role}"), v);
        dom::set_value(&format!("settings-custom-{role}-hex"), &v.to_uppercase());
    }
}

/// Writes a palette into the editor, applies it and switches to the custom theme.
fn apply_palette_to_editor(c: &Colors) {
    set_editor(c);
    apply_custom_colors(c, false);
    apply_user_theme("custom", false);
}

/// In the custom theme the card whose colours match exactly is selected;
/// when none match (hand-edited colours) selection falls back to "My theme".
pub fn mark_active_preset(theme: Option<&str>) {
    let theme = theme.map(str::to_string).unwrap_or_else(active_theme);
    let colors = editor_colors();
    let cards = dom::qsa("#settings-theme-presets .settings-theme-preset-swatch, #settings-saved-palettes .settings-theme-preset-swatch");
    let matches = |c: &HtmlElement| {
        dom::data(c, "presetBg").as_deref() == Some(colors.bg.as_str()) && dom::data(c, "presetAccent").as_deref() == Some(colors.accent.as_str()) && dom::data(c, "presetButton").as_deref() == Some(colors.button.as_str())
    };
    let palette_match = if theme == "custom" { cards.iter().find(|c| dom::data(c, "presetKind").as_deref() != Some("builtin") && matches(c)).cloned() } else { None };
    for c in &cards {
        let active = if dom::data(c, "presetKind").as_deref() == Some("builtin") {
            dom::data(c, "presetTheme").as_deref() == Some(theme.as_str()) && (theme != "custom" || palette_match.is_none())
        } else {
            palette_match.as_ref().is_some_and(|m| m.is_same_node(Some(c)))
        };
        dom::toggle_class(c, "active", active);
    }
}

pub fn refresh_preset_labels() {
    render_presets();
    render_saved_palettes();
}

fn card_html(c: &Card) -> String {
    let fav = favorites().contains(&c.id);
    let badge = |cls: &str, glyph: &str, label: &str, pressed: Option<bool>, attr: &str| {
        format!(
            r#"<span class="{cls}" role="button" tabindex="0" title="{l}" aria-label="{l}"{} {attr}>{glyph}</span>"#,
            pressed.map(|p| format!(r#" aria-pressed="{p}""#)).unwrap_or_default(),
            l = dom::esc(label)
        )
    };
    format!(
        r#"<button type="button" class="settings-theme-preset-swatch" title="{l}" aria-label="{l} {}" data-preset-id="{}" data-preset-kind="{}"{} data-preset-bg="{}" data-preset-accent="{}" data-preset-button="{}"><span class="settings-theme-preset-dot" style="background:linear-gradient(135deg, {} 0 52%, {} 52% 77%, {} 77%)"></span><span class="settings-theme-preset-name">{l}</span>{}{}</button>"#,
        dom::esc(&t("settings.themeUsePalette")),
        dom::esc(&c.id),
        c.kind,
        c.theme.as_ref().map(|th| format!(r#" data-preset-theme="{}""#, dom::esc(th))).unwrap_or_default(),
        c.bg.to_lowercase(),
        c.accent.to_lowercase(),
        c.button.to_lowercase(),
        c.bg,
        c.accent,
        c.button,
        badge(&format!("settings-theme-preset-star{}", if fav { " active" } else { "" }), &icon(if fav { "starFilled" } else { "star" }, 13), &t(if fav { "settings.themeUnfavorite" } else { "settings.themeFavorite" }), Some(fav), "data-star"),
        if c.kind == "saved" { badge("settings-theme-preset-del", &icon("x", 11), &t("settings.themeDeletePalette"), None, "data-del") } else { String::new() },
        l = dom::esc(&c.label)
    )
}

fn render_presets() {
    let Some(wrap) = dom::by_id("settings-theme-presets") else { return };
    let cc = custom_colors();
    let mut cards: Vec<Card> = BUILT_IN
        .iter()
        .map(|(id, key, bg, accent, button)| {
            let (bg, accent, button) = if *id == "custom" { (cc.bg.clone(), cc.accent.clone(), cc.button.clone()) } else { (bg.to_string(), accent.to_string(), button.to_string()) };
            Card { id: id.to_string(), kind: "builtin", theme: Some(id.to_string()), label: preset_label(id, Some(key), id), bg, accent, button }
        })
        .collect();
    cards.extend(CUSTOM_PRESETS.iter().map(|(id, name, bg, accent, button)| Card {
        id: id.to_string(),
        kind: "custom",
        theme: None,
        label: preset_label(id, None, name),
        bg: bg.to_string(),
        accent: accent.to_string(),
        button: button.to_string(),
    }));
    wrap.set_inner_html(&sort_by_favorite(cards).iter().map(card_html).collect::<String>());
    mark_active_preset(None);
}

fn render_saved_palettes() {
    let Some(wrap) = dom::by_id("settings-saved-palettes") else { return };
    let cards: Vec<Card> = saved_palettes().into_iter().map(|p| Card { id: p.id, kind: "saved", theme: None, label: p.name, bg: p.bg, accent: p.accent, button: p.button }).collect();
    let empty = cards.is_empty();
    wrap.set_inner_html(&sort_by_favorite(cards).iter().map(card_html).collect::<String>());
    if let Some(block) = dom::by_id("settings-saved-block") {
        block.set_hidden(empty);
    }
    mark_active_preset(None);
}

fn bind_card_host(id: &str) {
    let Some(wrap) = dom::by_id(id) else { return };
    let activate = |e: &web_sys::Event| -> bool {
        let Some(card) = dom::closest(e, ".settings-theme-preset-swatch") else { return false };
        let pid = dom::data(&card, "presetId").unwrap_or_default();
        if dom::closest(e, "[data-star]").is_some() {
            e.prevent_default();
            e.stop_propagation();
            toggle_favorite(&pid);
            return true;
        }
        if dom::closest(e, "[data-del]").is_some() {
            e.prevent_default();
            e.stop_propagation();
            delete_saved_palette(&pid);
            return true;
        }
        false
    };
    dom::on_el(&wrap, "click", move |e| {
        if activate(&e) {
            return;
        }
        let Some(card) = dom::closest(&e, ".settings-theme-preset-swatch") else { return };
        mark_settings_dirty();
        // "Kendi Temam" kartı kayıtlı özel renkleri gösterir: yalnızca temayı
        // değiştirmek az önce önizlenen paletin renklerini bırakıyordu.
        if let Some(theme) = dom::data(&card, "presetTheme").filter(|th| th != "custom") {
            apply_user_theme(&theme, false);
            return;
        }
        let g = |k: &str| dom::data(&card, k).unwrap_or_default();
        apply_palette_to_editor(&Colors { bg: g("presetBg"), accent: g("presetAccent"), button: g("presetButton") });
    });
    dom::on_el(&wrap, "keydown", move |e| {
        let k = dom::key_of(&e);
        if (k == "Enter" || k == " ") && dom::closest(&e, "[data-star], [data-del]").is_some() {
            activate(&e);
        }
    });
}

pub fn init_editor() {
    bind_card_host("settings-theme-presets");
    bind_card_host("settings-saved-palettes");
    render_presets();
    render_saved_palettes();
    render_swatches();
    let c = custom_colors();
    set_editor(&c);
    apply_custom_colors(&c, false);
    mark_active_preset(None);
    let sync = || {
        mark_settings_dirty();
        let s = custom_colors();
        let v = |id: &str, d: &str| dom::input(id).map(|i| i.value()).filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string());
        let colors = Colors { bg: v("settings-custom-bg", &s.bg), accent: v("settings-custom-accent", &s.accent), button: v("settings-custom-button", &s.button) };
        apply_custom_colors(&colors, false);
        if user_theme() == "custom" || dom::html().get_attribute("data-theme").as_deref() == Some("custom") {
            apply_user_theme("custom", false);
        } else {
            mark_active_preset(None);
        }
    };
    for role in ["bg", "accent", "button"] {
        let (picker_id, hex_id) = (format!("settings-custom-{role}"), format!("settings-custom-{role}-hex"));
        if let Some(picker) = dom::input(&picker_id) {
            let (p2, hid) = (picker.clone(), hex_id.clone());
            dom::on_el(&picker, "input", move |_| {
                dom::set_value(&hid, &p2.value().to_uppercase());
                sync();
            });
        }
        if let Some(hex) = dom::input(&hex_id) {
            let h2 = hex.clone();
            dom::on_el(&hex, "input", move |_| {
                let v = h2.value().trim().to_string();
                if is_hex(&v) {
                    dom::set_value(&picker_id, &v);
                    sync();
                }
            });
        }
    }
    let store = || {
        let name = dom::value("settings-palette-name");
        let p = save_current_palette(&name);
        dom::set_value("settings-palette-name", "");
        toast::info(&format!("{} · {}", p.name, t("settings.themePaletteSaved")));
    };
    dom::on_click("settings-palette-save", move |_| store());
    if let Some(n) = dom::input("settings-palette-name") {
        dom::on_el(&n, "keydown", move |e| {
            if dom::key_of(&e) == "Enter" {
                e.prevent_default();
                store();
            }
        });
    }
}

pub fn sync_theme_selection(theme: Option<&str>) {
    let th = theme.map(str::to_string).unwrap_or_else(user_theme);
    let selected = if APP_THEMES.contains(&th.as_str()) { th } else { "aurora".into() };
    if let Some(i) = dom::qs(&format!(r#"input[name="settings-theme"][value="{selected}"]"#)) {
        i.unchecked_ref::<HtmlInputElement>().set_checked(true);
    }
    dom::class_id("settings-theme-custom-editor", "hidden", selected != "custom");
    mark_active_preset(Some(&selected));
}

pub fn apply_user_theme(theme: &str, persist: bool) -> String {
    let selected = if APP_THEMES.contains(&theme) { theme.to_string() } else { "aurora".into() };
    let _ = dom::html().set_attribute("data-theme", &selected);
    if persist {
        storage::set(USER_THEME_KEY, &selected);
        if selected == "custom" {
            let cur = custom_colors();
            let v = |id: &str, d: &str| dom::input(id).map(|i| i.value()).filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string());
            apply_custom_colors(&Colors { bg: v("settings-custom-bg", &cur.bg), accent: v("settings-custom-accent", &cur.accent), button: v("settings-custom-button", &cur.button) }, true);
        }
    }
    sync_theme_selection(Some(&selected));
    // Önizlemede pencere zemini de düzenleyicideki kaydedilmemiş renge uysun.
    let custom_bg = (selected == "custom").then(|| if persist { custom_colors().bg } else { editor_colors().bg });
    bridge::set_window_theme(&selected, persist, custom_bg.as_deref());
    selected
}

/// Theme radio inputs and the simple-UI switch (live preview).
pub fn bind_settings_inputs() {
    for r in dom::qsa(r#"input[name="settings-theme"]"#) {
        let r2: HtmlInputElement = r.clone().unchecked_into();
        dom::on_el(&r, "change", move |_| {
            if r2.checked() {
                mark_settings_dirty();
                apply_user_theme(&r2.value(), false);
            }
        });
    }
    if let Some(s) = dom::input("user-settings-simple-ui") {
        let s2 = s.clone();
        dom::on_el(&s, "change", move |_| {
            mark_settings_dirty();
            apply_simple_ui(s2.checked(), false);
        });
    }
    dom::on_id("user-settings-motion-fx", "change", |_| {
        mark_settings_dirty();
        apply_motion_fx(dom::checked("user-settings-motion-fx"), false);
    });
}

