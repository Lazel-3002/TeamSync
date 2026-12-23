//! Localization: structured keys (`t("menu.addFriend")`, `data-i18n*`
//! attributes) and the "legacy" dictionary that translates Turkish text baked
//! into dynamic markup.
//!
//! Assembly order is identical to the old renderer:
//! 1. base strings (tr/en/de/es/fr/pt/ru),
//! 2. every runtime catalog replaces its locale with `en ∪ catalog.structured`
//!    and provides that locale's legacy dictionary,
//! 3. shell/teams extra strings fill keys that are still missing.

use crate::dom;
use crate::storage;
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsCast;

const BASE: &str = include_str!("../../../resources/localization/base-strings.json");
const LEGACY_EN: &str = include_str!("../../../resources/localization/legacy-en.json");
const META: &str = include_str!("../../../resources/localization/meta.json");
const EXTRA: &str = include_str!("../../../resources/localization/extra-strings.json");
const CATALOGS: &[&str] = &[
    include_str!("../../../resources/localization/catalogs/ar.json"),
    include_str!("../../../resources/localization/catalogs/de.json"),
    include_str!("../../../resources/localization/catalogs/en.json"),
    include_str!("../../../resources/localization/catalogs/es.json"),
    include_str!("../../../resources/localization/catalogs/fr.json"),
    include_str!("../../../resources/localization/catalogs/ja.json"),
    include_str!("../../../resources/localization/catalogs/kk.json"),
    include_str!("../../../resources/localization/catalogs/mn.json"),
    include_str!("../../../resources/localization/catalogs/pt-BR.json"),
    include_str!("../../../resources/localization/catalogs/ru.json"),
    include_str!("../../../resources/localization/catalogs/tk.json"),
    include_str!("../../../resources/localization/catalogs/tr.json"),
    include_str!("../../../resources/localization/catalogs/zh-CN.json"),
];

pub const USER_LANGUAGE_KEY: &str = "teamsync_language";
pub const USER_TIME_FORMAT_KEY: &str = "teamsync_time_format";

type Dict = HashMap<String, String>;

pub struct LangMeta {
    pub flag: String,
    pub name: String,
    pub native: String,
    pub locale: String,
}

pub struct I18n {
    pub supported: Vec<String>,
    pub developed: Vec<String>,
    pub meta: HashMap<String, LangMeta>,
    pub covers: HashMap<String, Map<String, Value>>,
    strings: HashMap<String, Dict>,
    legacy: HashMap<String, Dict>,
    legacy_en: Dict,
    /// Per locale: (source, target) pairs usable for embedded replacement,
    /// longest source first.
    candidates: RefCell<HashMap<String, std::rc::Rc<Vec<(String, String)>>>>,
    templates: RefCell<HashMap<String, std::rc::Rc<Vec<Template>>>>,
}

use teamsync_core::template::Template;

fn to_dict(v: &Value) -> Dict {
    v.as_object()
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default()
}

impl I18n {
    fn load() -> I18n {
        let base: Value = serde_json::from_str(BASE).expect("base strings");
        let meta: Value = serde_json::from_str(META).expect("i18n meta");
        let extra: Value = serde_json::from_str(EXTRA).expect("extra strings");
        let legacy_en = to_dict(&serde_json::from_str::<Value>(LEGACY_EN).expect("legacy"));
        let supported: Vec<String> = serde_json::from_value(meta["supported"].clone()).unwrap_or_default();
        let developed: Vec<String> = serde_json::from_value(meta["developed"].clone()).unwrap_or_default();

        let mut strings: HashMap<String, Dict> = base.as_object().unwrap().iter().map(|(k, v)| (k.clone(), to_dict(v))).collect();
        let mut legacy: HashMap<String, Dict> = HashMap::new();
        // tr: identity for every Turkish source + reverse map (restores Turkish
        // after switching back from English).
        let mut tr_legacy: Dict = legacy_en.keys().map(|k| (k.clone(), k.clone())).collect();
        for (tr, en) in &legacy_en {
            tr_legacy.insert(en.clone(), tr.clone());
        }
        legacy.insert("tr".into(), tr_legacy);
        legacy.insert("en".into(), legacy_en.clone());

        let en_base = strings.get("en").cloned().unwrap_or_default();
        for text in CATALOGS {
            let Ok(cat) = serde_json::from_str::<Value>(text) else { continue };
            let Some(locale) = cat["locale"].as_str() else { continue };
            if !supported.iter().any(|s| s == locale) {
                continue;
            }
            let mut merged = en_base.clone();
            merged.extend(to_dict(&cat["structured"]));
            strings.insert(locale.to_string(), merged);
            legacy.insert(locale.to_string(), to_dict(&cat["legacy"]));
        }
        let extra_en = to_dict(&extra["en"]);
        for (locale, dict) in strings.iter_mut() {
            let source = to_dict(&extra[locale.as_str()]);
            for (k, v) in &extra_en {
                if !dict.contains_key(k) {
                    dict.insert(k.clone(), source.get(k).cloned().unwrap_or_else(|| v.clone()));
                }
            }
        }

        let meta_map = meta["languages"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        let s = |f: &str| v[f].as_str().unwrap_or("").to_string();
                        (k.clone(), LangMeta { flag: s("flag"), name: s("name"), native: s("native"), locale: s("locale") })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let covers = meta["activityCovers"]
            .as_object()
            .map(|m| m.iter().filter_map(|(k, v)| v.as_object().map(|o| (k.clone(), o.clone()))).collect())
            .unwrap_or_default();
        I18n { supported, developed, meta: meta_map, covers, strings, legacy, legacy_en, candidates: RefCell::new(HashMap::new()), templates: RefCell::new(HashMap::new()) }
    }

    pub fn lookup(&self, lang: &str, key: &str) -> Option<&str> {
        self.strings
            .get(lang)
            .and_then(|d| d.get(key))
            .or_else(|| self.strings.get("en").and_then(|d| d.get(key)))
            .or_else(|| self.strings.get("tr").and_then(|d| d.get(key)))
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
    }

    pub fn has_key(&self, lang: &str, key: &str) -> bool {
        self.strings.get(lang).is_some_and(|d| d.contains_key(key))
    }

    pub fn all_values(&self, key: &str) -> Vec<String> {
        self.strings.values().filter_map(|d| d.get(key).cloned()).collect()
    }

    fn legacy_dict(&self, lang: &str) -> &Dict {
        self.legacy.get(lang).unwrap_or(&self.legacy_en)
    }

    fn candidates(&self, lang: &str) -> std::rc::Rc<Vec<(String, String)>> {
        if let Some(c) = self.candidates.borrow().get(lang) {
            return c.clone();
        }
        let mut list: Vec<(String, String)> = self
            .legacy_dict(lang)
            .iter()
            .filter(|(s, t)| s.chars().count() > 1 && s != t && !s.contains("{0}"))
            .map(|(s, t)| (s.clone(), t.clone()))
            .collect();
        list.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()).then_with(|| a.0.cmp(&b.0)));
        let rc = std::rc::Rc::new(list);
        self.candidates.borrow_mut().insert(lang.to_string(), rc.clone());
        rc
    }

    /// Template entries — keys with `{0}`, `{1}`… placeholders — as
    /// (literal parts, placeholder indices, target), most specific first.
    fn templates(&self, lang: &str) -> std::rc::Rc<Vec<Template>> {
        if let Some(t) = self.templates.borrow().get(lang) {
            return t.clone();
        }
        let mut list: Vec<Template> = self
            .legacy_dict(lang)
            .iter()
            .filter(|(s, t)| s.contains("{0}") && !t.is_empty())
            .filter_map(|(s, t)| Template::parse(s, t))
            .collect();
        list.sort_by(|a, b| b.literal_len().cmp(&a.literal_len()).then_with(|| a.parts().cmp(b.parts())));
        let rc = std::rc::Rc::new(list);
        self.templates.borrow_mut().insert(lang.to_string(), rc.clone());
        rc
    }

    /// A value captured by a template: exact entry, item by item for a comma
    /// list ("Büyücü, Doktor"), otherwise unchanged (names, numbers).
    fn translate_part(&self, lang: &str, part: &str) -> String {
        let dict = self.legacy_dict(lang);
        if let Some(v) = dict.get(part).filter(|v| !v.is_empty()) {
            return v.clone();
        }
        if part.contains(", ") {
            return part.split(", ").map(|p| dict.get(p).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| p.to_string())).collect::<Vec<_>>().join(", ");
        }
        // One nested template ("1. gece" inside "{0} · {1} sn").
        let exact = |p: &str| dict.get(p).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| p.to_string());
        self.templates(lang).iter().find_map(|t| t.apply(part, exact)).unwrap_or_else(|| part.to_string())
    }

    /// Exact match, then a template match (whole text with placeholders),
    /// else replacement of substantial embedded fragments (see the old
    /// `translateLegacyValue`).
    pub fn translate_legacy(&self, lang: &str, value: &str) -> Option<String> {
        let dict = self.legacy_dict(lang);
        if let Some(v) = dict.get(value).filter(|v| !v.is_empty()) {
            return Some(v.clone());
        }
        for t in self.templates(lang).iter() {
            if let Some(out) = t.apply(value, |c| self.translate_part(lang, c)) {
                return (out != value).then_some(out);
            }
        }
        let mut embedded = value.to_string();
        let mut changed = false;
        let has_digit = embedded.chars().any(|c| c.is_ascii_digit());
        for (source, target) in self.candidates(lang).iter() {
            if !embedded.contains(source.as_str()) {
                continue;
            }
            let ratio = source.chars().count() as f64 / (embedded.chars().count().max(1)) as f64;
            if ratio < 0.45 && !has_digit {
                continue;
            }
            if source.chars().all(|c| c.is_alphanumeric()) {
                match replace_whole_word(&embedded, source, target) {
                    Some(next) => embedded = next,
                    None => continue,
                }
            } else {
                embedded = embedded.replace(source.as_str(), target);
            }
            changed = true;
        }
        changed.then_some(embedded)
    }

    /// Attributes (title, placeholder, aria-label): an exact entry or a
    /// template, never embedded fragments.
    pub fn translate_attr(&self, lang: &str, value: &str) -> Option<String> {
        if let Some(v) = self.legacy_exact(lang, value) {
            return Some(v);
        }
        let out = self.templates(lang).iter().find_map(|t| t.apply(value, |c| self.translate_part(lang, c)))?;
        (out != value).then_some(out)
    }

    pub fn legacy_exact(&self, lang: &str, value: &str) -> Option<String> {
        self.legacy_dict(lang).get(value).filter(|v| !v.is_empty()).cloned()
    }

    pub fn complete_catalog(&self, lang: &str) -> bool {
        let (Some(s), Some(l)) = (self.strings.get(lang), self.legacy.get(lang)) else { return false };
        let en = &self.strings["en"];
        en.keys().all(|k| s.contains_key(k)) && self.legacy_en.keys().all(|k| l.contains_key(k))
    }
}

/// Replaces `source` where it is not surrounded by letters/digits. None when
/// there is no whole-word occurrence.
fn replace_whole_word(text: &str, source: &str, target: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(pos) = rest.find(source) {
        let before = rest[..pos].chars().next_back().or(if pos == 0 { prev } else { None });
        let after = rest[pos + source.len()..].chars().next();
        let boundary = !before.is_some_and(|c| c.is_alphanumeric()) && !after.is_some_and(|c| c.is_alphanumeric());
        out.push_str(&rest[..pos]);
        if boundary {
            out.push_str(target);
            found = true;
        } else {
            out.push_str(source);
        }
        prev = Some(source.chars().next_back().unwrap_or(' '));
        rest = &rest[pos + source.len()..];
    }
    out.push_str(rest);
    found.then_some(out)
}

thread_local! {
    static I18N: I18n = I18n::load();
    static PREVIEW_LANG: RefCell<Option<String>> = const { RefCell::new(None) };
    static TEXT_SOURCES: RefCell<Option<js_sys::WeakMap>> = const { RefCell::new(None) };
}

pub fn with<R>(f: impl FnOnce(&I18n) -> R) -> R {
    I18N.with(f)
}

pub fn saved_language() -> String {
    let saved = storage::get(USER_LANGUAGE_KEY).unwrap_or_default();
    with(|i| if i.supported.contains(&saved) { saved } else { system_language(&i.supported) })
}

/// Kayıtlı tercih yoksa sistem dili: önce tam eşleşme (pt-BR), sonra ana dil
/// (pt-PT → pt-BR, es-MX → es); desteklenmiyorsa İngilizce.
fn system_language(supported: &[String]) -> String {
    let nav: wasm_bindgen::JsValue = web_sys::window().map(|w| w.navigator().into()).unwrap_or(wasm_bindgen::JsValue::UNDEFINED);
    let mut wanted: Vec<String> = crate::js::get_arr(&nav, "languages").iter().filter_map(|l| l.as_string()).collect();
    if wanted.is_empty() {
        wanted.extend(crate::js::get_str(&nav, "language"));
    }
    match_language(&wanted, supported).unwrap_or_else(|| "en".into())
}

fn match_language(wanted: &[String], supported: &[String]) -> Option<String> {
    let base = |l: &str| l.split('-').next().unwrap_or("").to_lowercase();
    wanted.iter().find_map(|tag| supported.iter().find(|l| l.eq_ignore_ascii_case(tag)).or_else(|| supported.iter().find(|l| base(l) == base(tag))).cloned())
}

/// The language in effect (an unsaved settings preview wins).
pub fn lang() -> String {
    PREVIEW_LANG.with(|p| p.borrow().clone()).unwrap_or_else(saved_language)
}

pub fn set_preview_language(lang: Option<String>) {
    PREVIEW_LANG.with(|p| *p.borrow_mut() = lang);
}

pub fn preview_language() -> Option<String> {
    PREVIEW_LANG.with(|p| p.borrow().clone())
}

pub fn t(key: &str) -> String {
    let lang = lang();
    with(|i| i.lookup(&lang, key).map(str::to_string)).unwrap_or_else(|| key.to_string())
}

/// `t(key, {name: value})` — replaces every `{name}`.
pub fn tv(key: &str, vars: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut s = t(key);
    for (name, val) in vars {
        s = s.replace(&format!("{{{name}}}"), &val.to_string());
    }
    s
}

pub fn locale_tag(lang: &str) -> String {
    with(|i| i.meta.get(lang).or_else(|| i.meta.get("en")).map(|m| m.locale.clone()).unwrap_or_else(|| "en-GB".into()))
}

/// Translates Turkish text baked into dynamic markup below `root`.
pub fn translate_legacy_static_ui(lang: &str, root: &web_sys::Node) {
    const EXCLUDED: &str = "[data-i18n], [data-i18n-title], [data-i18n-placeholder], [data-i18n-ignore], script, style, #chat, #dm-messages, #server-dm-messages, #friends-list, #users, #img-lightbox, .chat-msg, .dm-message, .msg-file .name, .uname-text, .vtitle, .vv-bot-memory";
    // The startup pass gets the document itself: its attributes are those
    // of <html> and everything below (1.x skipped them, so static titles,
    // placeholders and aria-labels stayed Turkish).
    let root_el: Option<web_sys::Element> = match root.node_type() {
        web_sys::Node::ELEMENT_NODE => root.clone().dyn_into().ok(),
        web_sys::Node::DOCUMENT_NODE => dom::document().document_element(),
        _ => root.parent_element(),
    };
    let body = dom::body();
    if let Some(el) = &root_el {
        if !el.is_same_node(Some(&body)) && el.closest("[data-i18n-ignore]").ok().flatten().is_some() {
            return;
        }
    }
    let weak = TEXT_SOURCES.with(|w| w.borrow_mut().get_or_insert_with(js_sys::WeakMap::new).clone());
    let visit_text = |node: &web_sys::Node| {
        let Some(parent) = node.parent_element() else { return };
        if parent.closest(EXCLUDED).ok().flatten().is_some() {
            return;
        }
        let current = node.node_value().unwrap_or_default();
        let trimmed = current.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let key: &js_sys::Object = node.unchecked_ref();
        let source = weak.get(key).as_string().unwrap_or_else(|| trimmed.clone());
        weak.set(key, &wasm_bindgen::JsValue::from_str(&source));
        if let Some(translated) = with(|i| i.translate_legacy(lang, &source)) {
            node.set_node_value(Some(&current.replacen(&trimmed, &translated, 1)));
        }
    };
    if root.node_type() == web_sys::Node::TEXT_NODE {
        visit_text(root);
    } else if let Ok(walker) = dom::document().create_tree_walker_with_what_to_show(root, 0x4 /* SHOW_TEXT */) {
        while let Ok(Some(node)) = walker.next_node() {
            visit_text(&node);
        }
    }
    if let Some(el) = root_el.filter(|_| root.node_type() != web_sys::Node::TEXT_NODE) {
        let mut elements = vec![el.clone()];
        if let Ok(list) = el.query_selector_all("[title], [placeholder], [aria-label]") {
            for i in 0..list.length() {
                if let Some(e) = list.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                    elements.push(e);
                }
            }
        }
        for e in elements {
            if e.closest(EXCLUDED).ok().flatten().is_some() {
                continue;
            }
            for attr in ["title", "placeholder", "aria-label"] {
                if let Some(value) = e.get_attribute(attr) {
                    // Writing an unchanged value would re-trigger the observer forever.
                    if let Some(tr) = with(|i| i.translate_attr(lang, &value)) {
                        if tr != value {
                            let _ = e.set_attribute(attr, &tr);
                        }
                    }
                }
            }
        }
    }
}

/// Applies `data-i18n`, `data-i18n-placeholder`, `data-i18n-title` below the document.
pub fn apply_structured(lang: &str) {
    for el in dom::qsa("[data-i18n]") {
        if let Some(key) = el.get_attribute("data-i18n") {
            if let Some(v) = with(|i| i.lookup(lang, &key).map(str::to_string)) {
                el.set_text_content(Some(&v));
            }
        }
    }
    for el in dom::qsa("[data-i18n-placeholder]") {
        if let Some(key) = el.get_attribute("data-i18n-placeholder") {
            if let Some(v) = with(|i| i.lookup(lang, &key).map(str::to_string)) {
                let _ = el.set_attribute("placeholder", &v);
            }
        }
    }
    for el in dom::qsa("[data-i18n-title]") {
        if let Some(key) = el.get_attribute("data-i18n-title") {
            if let Some(v) = with(|i| i.lookup(lang, &key).map(str::to_string)) {
                el.set_title(&v);
                let _ = el.set_attribute("aria-label", &v);
            }
        }
    }
}

/// Watches the document so dynamically inserted Turkish markup is translated.
pub fn observe_legacy_text() {
    use wasm_bindgen::closure::Closure;
    let cb = Closure::<dyn FnMut(js_sys::Array)>::new(|records: js_sys::Array| {
        let lang = lang();
        for rec in records.iter() {
            let rec: web_sys::MutationRecord = rec.unchecked_into();
            if rec.type_() == "attributes" {
                if let Some(target) = rec.target() {
                    translate_legacy_static_ui(&lang, &target);
                }
                continue;
            }
            let added = rec.added_nodes();
            for i in 0..added.length() {
                if let Some(n) = added.item(i) {
                    translate_legacy_static_ui(&lang, &n);
                }
            }
        }
    });
    if let Ok(obs) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
        let init = web_sys::MutationObserverInit::new();
        init.set_child_list(true);
        init.set_subtree(true);
        init.set_attributes(true);
        init.set_attribute_filter(&js_sys::Array::of3(&"title".into(), &"placeholder".into(), &"aria-label".into()));
        let _ = obs.observe_with_options(&dom::body(), &init);
    }
    cb.forget();
}

pub fn saved_time_format() -> String {
    storage::get(USER_TIME_FORMAT_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| "auto".into())
}

/// `HH:MM` in the user's language and 12/24 h preference.
pub fn format_time(ms: f64, format_override: Option<&str>) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let format = format_override.map(str::to_string).unwrap_or_else(saved_time_format);
    let opts = crate::jsobj! { "hour" => "2-digit", "minute" => "2-digit" };
    if format == "12" {
        crate::js::set(&opts, "hour12", true);
    } else if format == "24" {
        crate::js::set(&opts, "hour12", false);
    }
    let locale: wasm_bindgen::JsValue = if format == "auto" { wasm_bindgen::JsValue::UNDEFINED } else { locale_tag(&lang()).into() };
    crate::js::call(&date, "toLocaleTimeString", &[locale, opts]).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

pub fn format_date_time(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let locale: wasm_bindgen::JsValue = locale_tag(&lang()).into();
    crate::js::call(&date, "toLocaleString", &[locale]).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

/// Locale-aware upper-casing of a first letter (Turkish dotted İ).
pub fn upper_first(s: &str) -> String {
    match s.chars().next() {
        Some('i') if lang() == "tr" => "İ".into(),
        Some(c) => c.to_uppercase().collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_word() {
        assert_eq!(replace_whole_word("oy ver", "oy", "vote").as_deref(), Some("vote ver"));
        assert_eq!(replace_whole_word("oyuncu", "oy", "vote"), None);
        let list = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let supported = list(&["en", "tr", "pt-BR", "zh-CN"]);
        assert_eq!(match_language(&list(&["tr-TR"]), &supported).as_deref(), Some("tr"));
        assert_eq!(match_language(&list(&["xx", "pt-PT"]), &supported).as_deref(), Some("pt-BR"));
        assert_eq!(match_language(&list(&["pt-br"]), &supported).as_deref(), Some("pt-BR"));
        assert_eq!(match_language(&list(&["xx"]), &supported), None);
    }
}
