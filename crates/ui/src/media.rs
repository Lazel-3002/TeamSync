//! Local media library (IndexedDB `teamsync-media-library`, same schema as
//! before), attachment menu, picker, name/tag editor, context menu and the
//! "add to collection" hover button on chat media
//! (port of js/media-library.js and js/media-collect.js).

use crate::i18n::t;
use crate::{dom, js, state, toast, util};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

const DB_NAME: &str = "teamsync-media-library";
const STORE: &str = "items";
const MAX_FILE_SIZE: f64 = 20.0 * 1024.0 * 1024.0;
const MAX_TAGS: usize = 8;
const MAX_TAG_LEN: usize = 24;
const MAX_NAME_LEN: usize = 180;

#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub kind: String,
    pub size: f64,
    pub last_modified: f64,
    pub created_at: f64,
    pub tags: Vec<String>,
    pub blob: Blob,
    raw: JsValue,
}

impl Item {
    fn from_js(v: JsValue) -> Option<Item> {
        Some(Item {
            id: js::get_str(&v, "id")?,
            name: js::get_str(&v, "name").unwrap_or_default(),
            mime: js::get_str(&v, "type").unwrap_or_default(),
            kind: js::get_str(&v, "kind").unwrap_or_default(),
            size: js::get_f64(&v, "size").unwrap_or(0.0),
            last_modified: js::get_f64(&v, "lastModified").unwrap_or(0.0),
            created_at: js::get_f64(&v, "createdAt").unwrap_or(0.0),
            tags: js::get_arr(&v, "tags").iter().filter_map(|t| t.as_string()).collect(),
            blob: js::get(&v, "blob").dyn_into().ok()?,
            raw: v,
        })
    }
}

#[derive(Default)]
struct S {
    db: Option<IdbDatabase>,
    settings_filter: String,
    picker_filter: String,
    picker_query: String,
    picker_tag: String,
    attach_input: String,
    attach_mode: String,
    attach_req: u32,
    settings_urls: Vec<String>,
    picker_urls: Vec<String>,
    detail_urls: Vec<String>,
    detail_queue: Vec<Item>,
    detail_index: usize,
    detail_mode: String,
    detail_tags: Vec<String>,
    detail_done: Option<Box<dyn FnOnce()>>,
    context: Option<(Item, String)>,
    // media-collect
    registry: HashMap<String, (Blob, String)>,
    collect_btn: Option<HtmlElement>,
    active_node: Option<HtmlElement>,
}

thread_local! {
    static S_: RefCell<S> = RefCell::new(S {
        settings_filter: "all".into(),
        picker_filter: "all".into(),
        attach_input: "dm-file-input".into(),
        attach_mode: "dm".into(),
        ..Default::default()
    });
    static PICKER_TIMER: dom::Timer = const { dom::Timer::new() };
    static HIDE_TIMER: dom::Timer = const { dom::Timer::new() };
}

fn with<R>(f: impl FnOnce(&mut S) -> R) -> R {
    S_.with(|s| f(&mut s.borrow_mut()))
}

fn notify(key: &str, kind: toast::Kind) {
    toast::show(&t(key), kind);
}

pub fn format_bytes(b: f64) -> String {
    if !b.is_finite() || b <= 0.0 {
        return "0 KB".into();
    }
    if b < 1024.0 * 1024.0 {
        return format!("{} KB", (b / 1024.0).round().max(1.0));
    }
    format!("{:.2} MB", b / 1024.0 / 1024.0)
}

fn has_ext(name: &str, exts: &[&str]) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| exts.contains(&e))
}

pub fn detect_kind(name: &str, mime: &str) -> Option<&'static str> {
    let (n, m) = (name.to_lowercase(), mime.to_lowercase());
    if m == "image/gif" || has_ext(&n, &["gif"]) {
        return Some("gif");
    }
    if m.starts_with("video/") || has_ext(&n, &["mp4", "webm", "mov", "m4v", "ogv"]) {
        return Some("video");
    }
    if m.starts_with("image/") || has_ext(&n, &["png", "jpg", "jpeg", "jfif", "webp", "bmp", "avif", "svg", "ico", "heic", "heif", "tif", "tiff"]) {
        return Some("image");
    }
    None
}

fn fold(s: &str) -> String {
    let tr = dom::html().get_attribute("lang").as_deref() != Some("en");
    s.chars()
        .flat_map(|c| match c {
            'I' if tr => vec!['ı'],
            'İ' if tr => vec!['i'],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

fn clean_tag(raw: &str) -> String {
    let t = raw.trim_start_matches('#');
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_TAG_LEN).collect()
}

fn parse_tag_input(v: &str) -> Vec<String> {
    v.split(|c: char| c.is_whitespace() || c == ',' || c == ';').map(clean_tag).filter(|t| !t.is_empty()).collect()
}

pub fn normalize_tags(list: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in list {
        let tag = clean_tag(raw);
        if tag.is_empty() || !seen.insert(fold(&tag)) {
            continue;
        }
        out.push(tag);
        if out.len() >= MAX_TAGS {
            break;
        }
    }
    out
}

// ------------------------------------------------------------- IndexedDB

async fn req<T: JsCast>(r: &IdbRequest) -> Result<T, JsValue> {
    let (tx, rx) = crate::modals::futures_oneshot::<Result<JsValue, JsValue>>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    let (t1, t2, r1, r2) = (tx.clone(), tx, r.clone(), r.clone());
    let ok = Closure::once(move || {
        if let Some(f) = t1.borrow_mut().take() {
            f(r1.result())
        }
    });
    let err = Closure::once(move || {
        if let Some(f) = t2.borrow_mut().take() {
            f(Err(js::get(r2.as_ref(), "error")))
        }
    });
    r.set_onsuccess(Some(ok.as_ref().unchecked_ref()));
    r.set_onerror(Some(err.as_ref().unchecked_ref()));
    let out = rx.await.unwrap_or_else(|| Err("cancelled".into()));
    drop((ok, err));
    out?.dyn_into::<T>()
}

async fn db() -> Result<IdbDatabase, JsValue> {
    if let Some(d) = with(|s| s.db.clone()) {
        return Ok(d);
    }
    let factory = dom::window().indexed_db()?.ok_or("IndexedDB unavailable")?;
    let open = factory.open_with_u32(DB_NAME, 1)?;
    let upgrade = Closure::<dyn FnMut(IdbVersionChangeEvent)>::new(|e: IdbVersionChangeEvent| {
        let Some(r) = e.target().and_then(|t| t.dyn_into::<IdbOpenDbRequest>().ok()) else { return };
        let Ok(db) = r.result().and_then(|d| d.dyn_into::<IdbDatabase>()) else { return };
        if !db.object_store_names().contains(STORE) {
            let p = IdbObjectStoreParameters::new();
            p.set_key_path(&JsValue::from_str("id"));
            if let Ok(store) = db.create_object_store_with_optional_parameters(STORE, &p) {
                let _ = store.create_index_with_str("createdAt", "createdAt");
                let ip = IdbIndexParameters::new();
                ip.set_unique(true);
                let _ = store.create_index_with_str_and_optional_parameters("fingerprint", "fingerprint", &ip);
            }
        }
    });
    open.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let d: IdbDatabase = req(&open).await?;
    drop(upgrade);
    with(|s| s.db = Some(d.clone()));
    Ok(d)
}

async fn store(mode: IdbTransactionMode) -> Result<IdbObjectStore, JsValue> {
    db().await?.transaction_with_str_and_mode(STORE, mode)?.object_store(STORE)
}

pub async fn get_items() -> Vec<Item> {
    let r: Result<Vec<Item>, JsValue> = async {
        let all: js_sys::Array = req(&store(IdbTransactionMode::Readonly).await?.get_all()?).await?;
        Ok(all.iter().filter_map(Item::from_js).collect())
    }
    .await;
    let mut items = r.unwrap_or_else(|e| {
        crate::warn!("media library read failed: {}", js::js_err(e));
        Vec::new()
    });
    items.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
    items
}

pub async fn get_item(id: &str) -> Option<Item> {
    let st = store(IdbTransactionMode::Readonly).await.ok()?;
    let v: JsValue = req(&st.get(&id.into()).ok()?).await.ok()?;
    Item::from_js(v)
}

pub async fn update_item(id: &str, name: Option<&str>, tags: Option<&[String]>) -> Option<Item> {
    let item = get_item(id).await?;
    let next = js_sys::Object::assign(&js_sys::Object::new(), item.raw.unchecked_ref());
    if let Some(n) = name.map(|n| n.trim().chars().take(MAX_NAME_LEN).collect::<String>()).filter(|n| !n.is_empty()) {
        js::set(&next, "name", n);
    }
    if let Some(tg) = tags {
        js::set(&next, "tags", js::to_js(&normalize_tags(tg)));
    }
    let st = store(IdbTransactionMode::Readwrite).await.ok()?;
    let _: JsValue = req(&st.put(&next).ok()?).await.ok()?;
    refresh_surfaces().await;
    Item::from_js(next.into())
}

pub async fn delete_item(id: &str, ask: bool) -> bool {
    if get_item(id).await.is_none() {
        return false;
    }
    if ask && !crate::modals::confirm(&t("mediaLibrary.deleteTitle"), &t("mediaLibrary.deleteConfirm")).await {
        return false;
    }
    let Ok(st) = store(IdbTransactionMode::Readwrite).await else { return false };
    let Ok(r) = st.delete(&id.into()) else { return false };
    let _: Result<JsValue, _> = req(&r).await;
    notify("mediaLibrary.deleted", toast::Kind::Ok);
    refresh_surfaces().await;
    true
}

/// Adds files; `review` opens the name/tag editor for what was added.
pub async fn add_files(files: Vec<File>, review: bool) {
    if files.is_empty() {
        return;
    }
    let (mut added_ids, mut dup, mut unsupported, mut too_large, mut empty, mut errors) = (Vec::new(), 0, 0, 0, 0, 0);
    for f in files {
        let Some(kind) = detect_kind(&f.name(), &f.type_()) else {
            unsupported += 1;
            continue;
        };
        if f.size() == 0.0 {
            empty += 1;
            continue;
        }
        if f.size() > MAX_FILE_SIZE {
            too_large += 1;
            continue;
        }
        let mime = if !f.type_().is_empty() {
            f.type_()
        } else {
            match kind {
                "gif" => "image/gif".into(),
                "video" => "video/mp4".into(),
                _ => "image/png".into(),
            }
        };
        let now = dom::now();
        let lm = if f.last_modified() > 0.0 { f.last_modified() } else { now };
        let id = util::uuid();
        let name: String = if f.name().is_empty() { format!("media-{}", now as i64) } else { f.name() }.chars().take(MAX_NAME_LEN).collect();
        let blob = f.slice_with_f64_and_f64_and_content_type(0.0, f.size(), &mime).unwrap_or_else(|_| f.clone().into());
        let rec = crate::jsobj! {
            "id" => id.as_str(), "name" => name, "type" => mime, "kind" => kind, "size" => f.size(),
            "lastModified" => lm, "createdAt" => now,
            "fingerprint" => format!("{}:{}:{}", f.name(), f.size(), f.last_modified() as i64),
            "tags" => js_sys::Array::new(), "blob" => blob
        };
        let res: Result<JsValue, JsValue> = async { req(&store(IdbTransactionMode::Readwrite).await?.add(&rec)?).await }.await;
        match res {
            Ok(_) => added_ids.push(id),
            Err(e) => {
                if js::get_str(&e, "name").as_deref() == Some("ConstraintError") {
                    dup += 1;
                } else {
                    errors += 1;
                    crate::error!("media could not be saved: {}", js::js_err(e));
                }
            }
        }
    }
    if !added_ids.is_empty() && !review {
        notify("mediaLibrary.added", toast::Kind::Ok);
    }
    for (n, key, kind) in [
        (dup, "mediaLibrary.duplicate", toast::Kind::Info),
        (too_large, "mediaLibrary.tooLarge", toast::Kind::Warn),
        (unsupported, "mediaLibrary.unsupported", toast::Kind::Warn),
        (empty, "mediaLibrary.emptyFile", toast::Kind::Warn),
        (errors, "mediaLibrary.storageError", toast::Kind::Warn),
    ] {
        if n > 0 {
            notify(key, kind);
        }
    }
    refresh_surfaces().await;
    if review && !added_ids.is_empty() {
        let mut items = Vec::new();
        for id in &added_ids {
            if let Some(i) = get_item(id).await {
                items.push(i);
            }
        }
        if !items.is_empty() {
            open_detail(items, "review").await;
        }
    }
}

fn release(urls: Vec<String>) {
    for u in urls {
        util::revoke_url(&u);
    }
}

fn badge(kind: &str) -> &'static str {
    match kind {
        "gif" => "GIF",
        "video" => "VIDEO",
        _ => "IMG",
    }
}

/// Preview element; GIFs show a frozen first frame until hovered.
fn media_preview(item: &Item, bucket: fn(&mut S) -> &mut Vec<String>, class: &str, hover: Option<&HtmlElement>) -> HtmlElement {
    let url = util::object_url(&item.blob);
    with(|s| bucket(s).push(url.clone()));
    if item.kind == "video" {
        let v: HtmlVideoElement = dom::create("video").unchecked_into();
        v.set_src(&url);
        v.set_muted(true);
        v.set_loop(true);
        js::set(v.as_ref(), "playsInline", true);
        v.set_preload("metadata");
        dom::set_attr(&v, "aria-label", &item.name);
        v.set_class_name(class);
        match hover {
            Some(h) => {
                let v2 = v.clone();
                dom::on_el(h, "mouseenter", move |_| {
                    let _ = v2.play();
                });
                let v3 = v.clone();
                dom::on_el(h, "mouseleave", move |_| {
                    let _ = v3.pause();
                });
            }
            None => v.set_autoplay(true),
        }
        return v.unchecked_into();
    }
    if item.kind == "gif" {
        if let Some(h) = hover {
            let wrap = dom::create("span");
            wrap.set_class_name(&format!("{class} media-gif-hover"));
            dom::set_attr(&wrap, "role", "img");
            dom::set_attr(&wrap, "aria-label", &item.name);
            let canvas: HtmlCanvasElement = dom::create("canvas").unchecked_into();
            canvas.set_class_name(class);
            dom::set_attr(&canvas, "aria-hidden", "true");
            let _ = wrap.append_child(&canvas);
            if let Ok(freeze) = HtmlImageElement::new() {
                let (c2, f2) = (canvas.clone(), freeze.clone());
                dom::on_el(&freeze, "load", move |_| {
                    c2.set_width(f2.natural_width().max(1));
                    c2.set_height(f2.natural_height().max(1));
                    if let Some(ctx) = c2.get_context("2d").ok().flatten().and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok()) {
                        let _ = ctx.draw_image_with_html_image_element(&f2, 0.0, 0.0);
                    }
                });
                freeze.set_src(&url);
            }
            let live: std::rc::Rc<RefCell<Option<HtmlElement>>> = Default::default();
            let (l1, w1, u1, n1, c1) = (live.clone(), wrap.clone(), url.clone(), item.name.clone(), class.to_string());
            dom::on_el(h, "mouseenter", move |_| {
                if l1.borrow().is_some() {
                    return;
                }
                let img: HtmlImageElement = dom::create("img").unchecked_into();
                img.set_src(&u1);
                img.set_alt(&n1);
                img.set_class_name(&format!("{c1} media-gif-live"));
                let _ = w1.append_child(&img);
                *l1.borrow_mut() = Some(img.unchecked_into());
            });
            dom::on_el(h, "mouseleave", move |_| {
                if let Some(i) = live.borrow_mut().take() {
                    i.remove();
                }
            });
            return wrap;
        }
    }
    let img: HtmlImageElement = dom::create("img").unchecked_into();
    img.set_src(&url);
    img.set_alt(&item.name);
    dom::set_attr(&img, "loading", "lazy");
    img.set_decoding("async");
    img.set_class_name(class);
    img.unchecked_into()
}

fn matches_query(item: &Item, q: &str) -> bool {
    let name = fold(&item.name);
    let tags: Vec<String> = item.tags.iter().map(|t| fold(t)).collect();
    q.split_whitespace().all(|tok| {
        let needle = fold(tok.trim_start_matches('#'));
        if needle.is_empty() {
            return true;
        }
        if tok.starts_with('#') {
            tags.iter().any(|t| t.contains(&needle))
        } else {
            name.contains(&needle) || tags.iter().any(|t| t.contains(&needle))
        }
    })
}

fn tag_chip_row(item: &Item, limit: usize) -> Option<HtmlElement> {
    if item.tags.is_empty() {
        return None;
    }
    let row = dom::create_with("span", "media-tag-chips readonly", "");
    for tg in item.tags.iter().take(limit) {
        let c = dom::create_with("span", "media-tag-chip", "");
        dom::set_text(&c, &format!("#{tg}"));
        let _ = row.append_child(&c);
    }
    if item.tags.len() > limit {
        let m = dom::create_with("span", "media-tag-chip muted", "");
        dom::set_text(&m, &format!("+{}", item.tags.len() - limit));
        let _ = row.append_child(&m);
    }
    Some(row)
}

fn kind_badge(item: &Item) -> HtmlElement {
    let b = dom::create_with("span", &format!("media-kind-badge {}", item.kind), "");
    dom::set_text(&b, badge(&item.kind));
    b
}

fn settings_card(item: &Item) -> HtmlElement {
    let card = dom::create("article");
    card.set_class_name("media-library-card");
    dom::set_attr(&card, "data-media-id", &item.id);
    let preview = dom::create_with("div", "media-library-preview", "");
    let _ = preview.append_child(&media_preview(item, |s| &mut s.settings_urls, "media-library-media", Some(&preview)));
    let _ = preview.append_child(&kind_badge(item));
    let actions = dom::create_with("div", "media-library-actions", "");
    let edit = dom::create_with("button", "media-library-action media-library-edit", "✎");
    dom::set_attr(&edit, "type", "button");
    edit.set_title(&t("mediaLibrary.edit"));
    dom::set_attr(&edit, "aria-label", &format!("{}: {}", t("mediaLibrary.edit"), item.name));
    let it = item.clone();
    dom::on_el(&edit, "click", move |_| {
        let it = it.clone();
        dom::spawn(async move { open_detail(vec![it], "edit").await });
    });
    let rm = dom::create_with("button", "media-library-action media-library-delete", "×");
    dom::set_attr(&rm, "type", "button");
    rm.set_title(&t("mediaLibrary.delete"));
    dom::set_attr(&rm, "aria-label", &format!("{}: {}", t("mediaLibrary.delete"), item.name));
    let id = item.id.clone();
    dom::on_el(&rm, "click", move |_| {
        let id = id.clone();
        dom::spawn(async move {
            delete_item(&id, true).await;
        });
    });
    let _ = actions.append_child(&edit);
    let _ = actions.append_child(&rm);
    let _ = preview.append_child(&actions);
    let info = dom::create_with("div", "media-library-info", "");
    let name = dom::create("strong");
    dom::set_text(&name, &item.name);
    name.set_title(&item.name);
    let meta = dom::create("span");
    dom::set_text(&meta, &format!("{} · {}", badge(&item.kind), format_bytes(item.size)));
    let _ = info.append_child(&name);
    let _ = info.append_child(&meta);
    if let Some(r) = tag_chip_row(item, 3) {
        let _ = info.append_child(&r);
    }
    let _ = card.append_child(&preview);
    let _ = card.append_child(&info);
    let it = item.clone();
    dom::on_el(&card, "contextmenu", move |e| open_context_menu(&e, it.clone(), "settings"));
    card
}

pub async fn render_settings() {
    let (Some(grid), Some(empty)) = (dom::by_id("settings-media-grid"), dom::by_id("settings-media-empty")) else { return };
    let items = get_items().await;
    release(with(|s| std::mem::take(&mut s.settings_urls)));
    grid.set_inner_html("");
    let filter = with(|s| s.settings_filter.clone());
    let visible: Vec<&Item> = items.iter().filter(|i| filter == "all" || i.kind == filter).collect();
    for i in &visible {
        let _ = grid.append_child(&settings_card(i));
    }
    dom::toggle_class(&grid, "hidden", visible.is_empty());
    dom::toggle_class(&empty, "hidden", !visible.is_empty());
    dom::set_text_id("settings-media-count", &items.len().to_string());
    dom::set_text_id("settings-media-size", &format_bytes(items.iter().map(|i| i.size).sum()));
    update_library_count(items.len());
}

pub fn release_settings_urls() {
    release(with(|s| std::mem::take(&mut s.settings_urls)));
}

async fn send_item(item: &Item, button: Option<HtmlElement>) -> bool {
    let parts = js_sys::Array::of1(&item.blob);
    let opts = FilePropertyBag::new();
    opts.set_type(&item.mime);
    opts.set_last_modified(if item.last_modified > 0.0 { item.last_modified } else { dom::now() });
    let Ok(file) = File::new_with_blob_sequence_and_options(&parts, &item.name, &opts) else { return false };
    let sent = if with(|s| s.attach_mode == "room") {
        crate::files::send_file(file).await;
        true
    } else {
        crate::dm::send_dm_file(file).await
    };
    if sent {
        close_picker();
        notify("mediaPicker.sent", toast::Kind::Ok);
    } else if let Some(b) = button {
        js::set(b.as_ref(), "disabled", false);
        dom::remove_class(&b, "sending");
    }
    sent
}

fn picker_card(item: &Item) -> HtmlElement {
    let b = dom::create("button");
    dom::set_attr(&b, "type", "button");
    b.set_class_name("media-picker-card");
    dom::set_attr(&b, "data-media-id", &item.id);
    let mut tip = vec![item.name.clone(), format_bytes(item.size)];
    if !item.tags.is_empty() {
        tip.push(item.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
    }
    b.set_title(&tip.join(" · "));
    let preview = dom::create_with("span", "media-picker-preview", "");
    let _ = preview.append_child(&media_preview(item, |s| &mut s.picker_urls, "media-picker-media", Some(&preview)));
    let _ = preview.append_child(&kind_badge(item));
    let cap = dom::create_with("span", "media-picker-caption", "");
    let n = dom::create("strong");
    dom::set_text(&n, &item.name);
    let sz = dom::create("small");
    dom::set_text(&sz, &format_bytes(item.size));
    let _ = cap.append_child(&n);
    let _ = cap.append_child(&sz);
    let _ = b.append_child(&preview);
    let _ = b.append_child(&cap);
    if let Some(r) = tag_chip_row(item, 2) {
        let _ = b.append_child(&r);
    }
    let (it, b2) = (item.clone(), b.clone());
    dom::on_el(&b, "click", move |_| {
        if js::get_bool(b2.as_ref(), "disabled").unwrap_or(false) {
            return;
        }
        js::set(b2.as_ref(), "disabled", true);
        dom::add_class(&b2, "sending");
        let (it, b3) = (it.clone(), b2.clone());
        dom::spawn(async move {
            send_item(&it, Some(b3)).await;
        });
    });
    let it = item.clone();
    dom::on_el(&b, "contextmenu", move |e| open_context_menu(&e, it.clone(), "picker"));
    b
}

fn tag_counts(items: &[Item]) -> Vec<(String, usize)> {
    let mut map: Vec<(String, String, usize)> = Vec::new();
    for i in items {
        for tg in &i.tags {
            let k = fold(tg);
            match map.iter_mut().find(|e| e.0 == k) {
                Some(e) => e.2 += 1,
                None => map.push((k, tg.clone(), 1)),
            }
        }
    }
    map.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    map.into_iter().map(|(_, t, n)| (t, n)).collect()
}

fn render_picker_tags(items: &[Item]) {
    let Some(row) = dom::by_id("media-picker-tags") else { return };
    let tags: Vec<(String, usize)> = tag_counts(items).into_iter().take(12).collect();
    row.set_inner_html("");
    dom::toggle_class(&row, "hidden", tags.is_empty());
    if tags.is_empty() {
        with(|s| s.picker_tag.clear());
        return;
    }
    let cur = with(|s| s.picker_tag.clone());
    if !cur.is_empty() && !tags.iter().any(|(t, _)| fold(t) == fold(&cur)) {
        with(|s| s.picker_tag.clear());
    }
    for (tg, _) in tags {
        let chip = dom::create_with("button", "media-tag-chip filter", "");
        dom::set_attr(&chip, "type", "button");
        let active = with(|s| !s.picker_tag.is_empty() && fold(&tg) == fold(&s.picker_tag));
        dom::toggle_class(&chip, "active", active);
        dom::set_text(&chip, &format!("#{tg}"));
        dom::on_el(&chip, "click", move |_| {
            with(|s| s.picker_tag = if fold(&tg) == fold(&s.picker_tag) { String::new() } else { tg.clone() });
            dom::spawn(render_picker());
        });
        let _ = row.append_child(&chip);
    }
}

pub async fn render_picker() {
    let (Some(grid), Some(empty)) = (dom::by_id("media-picker-grid"), dom::by_id("media-picker-empty")) else { return };
    let items = get_items().await;
    release(with(|s| std::mem::take(&mut s.picker_urls)));
    grid.set_inner_html("");
    render_picker_tags(&items);
    let (filter, tag, q) = with(|s| (s.picker_filter.clone(), s.picker_tag.clone(), s.picker_query.clone()));
    let visible: Vec<&Item> = items
        .iter()
        .filter(|i| (filter == "all" || i.kind == filter) && (tag.is_empty() || i.tags.iter().any(|x| fold(x) == fold(&tag))) && matches_query(i, &q))
        .collect();
    for i in &visible {
        let _ = grid.append_child(&picker_card(i));
    }
    dom::toggle_class(&grid, "hidden", visible.is_empty());
    dom::toggle_class(&empty, "hidden", !visible.is_empty());
    dom::set_text_id("media-picker-count", &format!("{} / {}", visible.len(), items.len()));
    update_library_count(items.len());
}

fn update_library_count(n: usize) {
    if let Some(b) = dom::by_id("dm-attach-library-count") {
        dom::set_text(&b, &n.to_string());
        dom::toggle_class(&b, "empty", n == 0);
    }
}

pub async fn refresh_surfaces() {
    let items = get_items().await;
    update_library_count(items.len());
    if dom::qs("[data-settings-content=\"media\"].active").is_some() {
        render_settings().await;
    }
    if dom::by_id("media-picker-modal").is_some_and(|m| !dom::has_class(&m, "hidden")) {
        render_picker().await;
    }
}

// --------------------------------------------------------- detail editor

fn render_detail_tags() {
    let Some(c) = dom::by_id("media-detail-tags") else { return };
    c.set_inner_html("");
    for tg in with(|s| s.detail_tags.clone()) {
        let chip = dom::create_with("span", "media-tag-chip removable", "");
        let label = dom::create("span");
        dom::set_text(&label, &format!("#{tg}"));
        let rm = dom::create_with("button", "", "×");
        dom::set_attr(&rm, "type", "button");
        rm.set_title(&t("mediaDetail.removeTag"));
        dom::set_attr(&rm, "aria-label", &format!("{}: {tg}", t("mediaDetail.removeTag")));
        dom::on_el(&rm, "click", move |_| {
            with(|s| s.detail_tags.retain(|x| fold(x) != fold(&tg)));
            render_detail_tags();
            dom::spawn(render_detail_suggestions());
        });
        let _ = chip.append_child(&label);
        let _ = chip.append_child(&rm);
        let _ = c.append_child(&chip);
    }
}

fn add_detail_tags(v: &str) -> bool {
    let incoming = parse_tag_input(v);
    if incoming.is_empty() {
        return false;
    }
    let hit = with(|s| {
        let mut hit = false;
        for tg in incoming {
            if s.detail_tags.iter().any(|x| fold(x) == fold(&tg)) {
                continue;
            }
            if s.detail_tags.len() >= MAX_TAGS {
                hit = true;
                continue;
            }
            s.detail_tags.push(tg);
        }
        hit
    });
    if hit {
        notify("mediaDetail.tagLimit", toast::Kind::Warn);
    }
    render_detail_tags();
    dom::spawn(render_detail_suggestions());
    true
}

async fn render_detail_suggestions() {
    let (Some(wrap), Some(c)) = (dom::by_id("media-detail-suggested-wrap"), dom::by_id("media-detail-suggested")) else { return };
    let items = get_items().await;
    let have = with(|s| s.detail_tags.clone());
    let sugg: Vec<(String, usize)> = tag_counts(&items).into_iter().filter(|(tg, _)| !have.iter().any(|h| fold(h) == fold(tg))).take(8).collect();
    c.set_inner_html("");
    dom::toggle_class(&wrap, "hidden", sugg.is_empty());
    for (tg, _) in sugg {
        let chip = dom::create_with("button", "media-tag-chip filter", "");
        dom::set_attr(&chip, "type", "button");
        dom::set_text(&chip, &format!("#{tg}"));
        dom::on_el(&chip, "click", move |_| {
            add_detail_tags(&tg);
        });
        let _ = c.append_child(&chip);
    }
}

fn render_detail_step() {
    let Some((item, idx, n, mode)) = with(|s| s.detail_queue.get(s.detail_index).cloned().map(|i| (i, s.detail_index, s.detail_queue.len(), s.detail_mode.clone()))) else { return };
    release(with(|s| std::mem::take(&mut s.detail_urls)));
    if let Some(p) = dom::by_id("media-detail-preview") {
        p.set_inner_html("");
        let _ = p.append_child(&media_preview(&item, |s| &mut s.detail_urls, "media-detail-media", None));
        let _ = p.append_child(&kind_badge(&item));
        let size = dom::create_with("span", "media-detail-size", "");
        dom::set_text(&size, &format_bytes(item.size));
        let _ = p.append_child(&size);
    }
    if let Some(st) = dom::by_id("media-detail-step") {
        dom::set_text(&st, &format!("{} / {n}", idx + 1));
        dom::toggle_class(&st, "hidden", n < 2);
    }
    let review = mode == "review";
    dom::set_text_id("media-detail-title", &t(if review { "mediaDetail.titleNew" } else { "mediaDetail.titleEdit" }));
    dom::set_text_id("media-detail-skip", &t(if review { "mediaDetail.skip" } else { "common.cancel" }));
    dom::set_text_id("media-detail-save", &t(if review && idx + 1 < n { "mediaDetail.saveNext" } else { "common.save" }));
    dom::class_id("media-detail-delete", "hidden", mode != "edit");
    with(|s| s.detail_tags = normalize_tags(&item.tags));
    render_detail_tags();
    dom::spawn(render_detail_suggestions());
    dom::set_value("media-detail-tag-input", "");
    if let Some(ni) = dom::input("media-detail-name") {
        ni.set_value(&item.name);
        let name = item.name.clone();
        dom::set_timeout(60, move || {
            let _ = ni.focus();
            let units = name.encode_utf16().count() as u32;
            let dot = name.rfind('.').map(|i| name[..i].encode_utf16().count() as u32).filter(|d| *d > 0).unwrap_or(units);
            let _ = ni.set_selection_range(0, dot);
        });
    }
}

pub async fn open_detail(items: Vec<Item>, mode: &str) {
    let Some(modal) = dom::by_id("media-detail-modal") else { return };
    if items.is_empty() {
        return;
    }
    close_context_menu();
    let (tx, rx) = crate::modals::futures_oneshot::<()>();
    with(|s| {
        s.detail_queue = items;
        s.detail_index = 0;
        s.detail_mode = if mode == "review" { "review".into() } else { "edit".into() };
        s.detail_done = Some(Box::new(move || tx(())));
    });
    dom::remove_class(&modal, "hidden");
    render_detail_step();
    rx.await;
}

pub fn close_detail() {
    let Some(modal) = dom::by_id("media-detail-modal") else { return };
    if dom::has_class(&modal, "hidden") {
        return;
    }
    dom::add_class(&modal, "hidden");
    release(with(|s| std::mem::take(&mut s.detail_urls)));
    let done = with(|s| {
        s.detail_queue.clear();
        s.detail_index = 0;
        s.detail_tags.clear();
        s.detail_done.take()
    });
    if let Some(f) = done {
        f();
    }
}

fn advance_detail() {
    let more = with(|s| {
        if s.detail_mode == "review" && s.detail_index + 1 < s.detail_queue.len() {
            s.detail_index += 1;
            true
        } else {
            false
        }
    });
    if more {
        render_detail_step();
    } else {
        close_detail();
    }
}

async fn save_detail() {
    let Some(item) = with(|s| s.detail_queue.get(s.detail_index).cloned()) else {
        close_detail();
        return;
    };
    if let Some(ti) = dom::input("media-detail-tag-input") {
        if !ti.value().trim().is_empty() {
            add_detail_tags(&ti.value());
            ti.set_value("");
        }
    }
    let name = dom::input("media-detail-name").map(|i| i.value().trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| item.name.clone());
    let tags = with(|s| s.detail_tags.clone());
    if let Some(u) = update_item(&item.id, Some(&name), Some(&tags)).await {
        with(|s| {
            let i = s.detail_index;
            if let Some(slot) = s.detail_queue.get_mut(i) {
                *slot = u;
            }
        });
    }
    let (mode, last) = with(|s| (s.detail_mode.clone(), s.detail_index + 1 >= s.detail_queue.len()));
    if mode == "edit" {
        notify("mediaDetail.saved", toast::Kind::Ok);
    } else if last {
        notify("mediaLibrary.added", toast::Kind::Ok);
    }
    advance_detail();
}

async fn delete_from_detail() {
    let Some(item) = with(|s| s.detail_queue.get(s.detail_index).cloned()) else { return };
    if !delete_item(&item.id, true).await {
        return;
    }
    let done = with(|s| {
        let i = s.detail_index;
        s.detail_queue.remove(i);
        s.detail_index >= s.detail_queue.len()
    });
    if done {
        close_detail();
    } else {
        render_detail_step();
    }
}

// ----------------------------------------------------- menus and picker

fn close_context_menu() {
    with(|s| s.context = None);
    dom::class_id("media-context-menu", "hidden", true);
}

fn open_context_menu(e: &Event, item: Item, surface: &str) {
    let Some(menu) = dom::by_id("media-context-menu") else { return };
    e.prevent_default();
    e.stop_propagation();
    with(|s| s.context = Some((item, surface.to_string())));
    if let Some(send) = dom::qs_in(&menu, "[data-media-action=\"send\"]") {
        dom::toggle_class(&send, "hidden", surface != "picker");
    }
    dom::remove_class(&menu, "hidden");
    dom::set_style(&menu, "visibility", "hidden");
    let r = dom::rect(&menu);
    let (iw, ih) = dom::inner_size();
    let (x, y) = dom::as_mouse(e).map(|m| (m.client_x() as f64, m.client_y() as f64)).unwrap_or((10.0, 10.0));
    dom::set_style(&menu, "left", &format!("{}px", x.max(10.0).min(iw - r.width() - 10.0)));
    dom::set_style(&menu, "top", &format!("{}px", y.max(10.0).min(ih - r.height() - 10.0)));
    dom::set_style(&menu, "visibility", "visible");
}

pub async fn open_picker() {
    close_attachment_menu();
    let Some(modal) = dom::by_id("media-picker-modal") else { return };
    with(|s| {
        s.picker_filter = "all".into();
        s.picker_query.clear();
        s.picker_tag.clear();
    });
    dom::set_value("media-picker-search", "");
    set_chip_group("media-picker-filters", "all");
    dom::remove_class(&modal, "hidden");
    render_picker().await;
    dom::set_timeout(80, || dom::focus_id("media-picker-search"));
}

pub fn close_picker() {
    dom::class_id("media-picker-modal", "hidden", true);
    close_context_menu();
    release(with(|s| std::mem::take(&mut s.picker_urls)));
}

pub fn close_attachment_menu() {
    with(|s| s.attach_req += 1);
    dom::class_id("dm-attach-menu", "hidden", true);
}

/// "Upload from computer / pick from library" menu next to the attach
/// button. Always handles the click (returns true).
pub fn open_attachment_menu(button: &HtmlElement, input_id: &str, mode: &str) -> bool {
    let mode = if mode == "room" { "room" } else { "dm" };
    if mode == "dm" && state::with(|s| s.active_dm.is_none()) {
        notify("attach.selectFriend", toast::Kind::Warn);
        return true;
    }
    let req = with(|s| {
        s.attach_mode = mode.into();
        s.attach_input = if input_id.is_empty() { "dm-file-input".into() } else { input_id.into() };
        s.attach_req += 1;
        s.attach_req
    });
    let button = button.clone();
    dom::spawn(async move {
        let items = get_items().await;
        if with(|s| s.attach_req) != req {
            return;
        }
        update_library_count(items.len());
        let Some(menu) = dom::by_id("dm-attach-menu") else { return };
        dom::remove_class(&menu, "hidden");
        dom::set_style(&menu, "visibility", "hidden");
        let r = dom::rect(&button);
        let m = dom::rect(&menu);
        let (iw, ih) = dom::inner_size();
        let left = r.left().max(12.0).min(iw - m.width() - 12.0);
        let mut top = r.top() - m.height() - 10.0;
        if top < 12.0 {
            top = (r.bottom() + 10.0).min(ih - m.height() - 12.0);
        }
        dom::set_style(&menu, "left", &format!("{left}px"));
        dom::set_style(&menu, "top", &format!("{}px", top.max(12.0)));
        dom::set_style(&menu, "visibility", "visible");
    });
    true
}

fn set_chip_group(id: &str, filter: &str) {
    if let Some(c) = dom::by_id(id) {
        for b in dom::qsa_in(&c, "[data-media-filter]") {
            dom::toggle_class(&b, "active", dom::data(&b, "mediaFilter").as_deref() == Some(filter));
        }
    }
}

fn bind_filter_group(id: &'static str, on: fn(String)) {
    if let Some(c) = dom::by_id(id) {
        dom::on_el(&c, "click", move |e| {
            let Some(b) = dom::closest(&e, "[data-media-filter]") else { return };
            let f = dom::data(&b, "mediaFilter").unwrap_or_default();
            set_chip_group(id, &f);
            on(f);
        });
    }
}

fn bind_dropzone(zone: Option<HtmlElement>, input: Option<HtmlInputElement>) {
    let (Some(zone), Some(input)) = (zone, input) else { return };
    dom::on_el(&zone, "click", move |_| input.click());
    for ev in ["dragenter", "dragover"] {
        let z = zone.clone();
        dom::on_el(&zone, ev, move |e| {
            e.prevent_default();
            e.stop_propagation();
            dom::add_class(&z, "dragging");
        });
    }
    for ev in ["dragleave", "drop"] {
        let z = zone.clone();
        dom::on_el(&zone, ev, move |e| {
            e.prevent_default();
            e.stop_propagation();
            dom::remove_class(&z, "dragging");
        });
    }
    dom::on_el(&zone, "drop", |e| {
        let files = file_list(e.dyn_ref::<DragEvent>().and_then(|d| d.data_transfer()).and_then(|d| d.files()));
        dom::spawn(add_files(files, true));
    });
}

fn file_list(list: Option<FileList>) -> Vec<File> {
    list.map(|l| (0..l.length()).filter_map(|i| l.get(i)).collect()).unwrap_or_default()
}

// ---------------------------------------------------------- media collect

const COLLECT_SELECTOR: &str = ".img-wrap img.chat-img, .dm-msg img, .dm-msg video";

pub fn register_chat_media(url: &str, blob: &Blob, name: &str) {
    with(|s| s.registry.insert(url.to_string(), (blob.clone(), name.to_string())));
}

pub fn forget_chat_media(url: &str) {
    with(|s| s.registry.remove(url));
}

fn source_of(node: &HtmlElement) -> String {
    let cur = js::get_str(node.as_ref(), "currentSrc").unwrap_or_default();
    if cur.is_empty() {
        dom::attr(node, "src").unwrap_or_default()
    } else {
        cur
    }
}

fn is_collectable(node: &HtmlElement) -> bool {
    let src = source_of(node);
    if let Some(rest) = src.strip_prefix("data:") {
        let l = rest.to_ascii_lowercase();
        return l.starts_with("image/") || l.starts_with("video/");
    }
    src.starts_with("blob:") && with(|s| s.registry.contains_key(&src))
}

fn ext_for(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/gif" => "gif",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        _ => "bin",
    }
}

fn clean_name(raw: &str, mime: &str) -> String {
    let base: String = raw.rsplit(['/', '\\']).next().unwrap_or("").trim().chars().take(120).collect();
    let ext = ext_for(mime);
    if base.is_empty() {
        return format!("medya.{ext}");
    }
    let has_ext = base.rsplit_once('.').is_some_and(|(_, e)| (2..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()));
    if has_ext {
        base
    } else {
        format!("{base}.{ext}")
    }
}

fn resolve_file(node: &HtmlElement) -> Option<File> {
    let src = source_of(node);
    let mut name = dom::data(node, "mediaName").filter(|n| !n.is_empty()).or_else(|| dom::attr(node, "alt")).unwrap_or_default();
    let blob = if src.starts_with("blob:") {
        let (b, n) = with(|s| s.registry.get(&src).cloned())?;
        if name.is_empty() {
            name = n;
        }
        b
    } else {
        util::data_url_to_blob(&src)?
    };
    if blob.size() == 0.0 {
        return None;
    }
    let opts = FilePropertyBag::new();
    let mime = blob.type_();
    opts.set_type(if mime.is_empty() { "application/octet-stream" } else { &mime });
    opts.set_last_modified(0.0);
    File::new_with_blob_sequence_and_options(&js_sys::Array::of1(&blob), &clean_name(&name, &mime), &opts).ok()
}

fn ensure_collect_button() -> HtmlElement {
    if let Some(b) = with(|s| s.collect_btn.clone()) {
        return b;
    }
    let b = dom::create("button");
    dom::set_attr(&b, "type", "button");
    b.set_id("media-collect-btn");
    b.set_class_name("media-collect-btn hidden");
    b.set_inner_html(r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"></path><line x1="12" y1="7" x2="12" y2="13"></line><line x1="9" y1="10" x2="15" y2="10"></line></svg><span class="media-collect-label"></span>"#);
    dom::on_el(&b, "click", |_| dom::spawn(collect_active()));
    dom::on_el(&b, "pointerenter", |_| HIDE_TIMER.with(|t| t.clear()));
    dom::on_el(&b, "pointerleave", |_| schedule_hide());
    let _ = dom::body().append_child(&b);
    with(|s| s.collect_btn = Some(b.clone()));
    b
}

fn show_collect(node: HtmlElement) {
    if !is_collectable(&node) {
        return;
    }
    HIDE_TIMER.with(|t| t.clear());
    let b = ensure_collect_button();
    let label = t("mediaCollect.add");
    if let Some(l) = dom::qs_in(&b, ".media-collect-label") {
        dom::set_text(&l, &label);
    }
    b.set_title(&label);
    dom::set_attr(&b, "aria-label", &label);
    js::set(b.as_ref(), "disabled", false);
    dom::remove_class(&b, "hidden");
    let r = dom::rect(&node);
    with(|s| s.active_node = Some(node));
    if r.width() == 0.0 || r.height() == 0.0 {
        hide_collect();
        return;
    }
    dom::set_style(&b, "left", &format!("{}px", (r.left() + 8.0).round()));
    dom::set_style(&b, "top", &format!("{}px", (r.top() + 8.0).round()));
    dom::set_style(&b, "max-width", &format!("{}px", (r.width() - 52.0).round().max(40.0)));
}

fn hide_collect() {
    HIDE_TIMER.with(|t| t.clear());
    let b = with(|s| {
        s.active_node = None;
        s.collect_btn.clone()
    });
    if let Some(b) = b {
        dom::add_class(&b, "hidden");
    }
}

fn schedule_hide() {
    HIDE_TIMER.with(|t| t.set(140, hide_collect));
}

async fn collect_active() {
    let (node, b) = with(|s| (s.active_node.clone(), s.collect_btn.clone()));
    let (Some(node), Some(b)) = (node, b) else { return };
    js::set(b.as_ref(), "disabled", true);
    match resolve_file(&node) {
        Some(f) => {
            hide_collect();
            add_files(vec![f], true).await;
        }
        None => {
            js::set(b.as_ref(), "disabled", false);
            notify("mediaCollect.failed", toast::Kind::Warn);
        }
    }
}

fn bind_collect() {
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "pointerover", |e| {
        let Some(node) = dom::closest(&e, COLLECT_SELECTOR) else { return };
        if with(|s| s.active_node.as_ref() != Some(&node)) {
            show_collect(node);
        } else {
            HIDE_TIMER.with(|t| t.clear());
        }
    });
    dom::on_el(doc.as_ref(), "pointerout", |e| {
        let Some(active) = with(|s| s.active_node.clone()) else { return };
        if dom::closest(&e, COLLECT_SELECTOR).as_ref() != Some(&active) {
            return;
        }
        let next = e.dyn_ref::<MouseEvent>().and_then(|m| m.related_target()).and_then(|t| t.dyn_into::<Node>().ok());
        let btn = with(|s| s.collect_btn.clone());
        if next.as_ref().is_some_and(|n| active.contains(Some(n)) || btn.as_ref().is_some_and(|b| b.contains(Some(n)))) {
            return;
        }
        schedule_hide();
    });
    dom::on_capture(doc.as_ref(), "scroll", |_: Event| {
        if with(|s| s.active_node.is_some()) {
            hide_collect();
        }
    });
    dom::on_el(dom::window().as_ref(), "resize", |_| hide_collect());
    dom::on_el(doc.as_ref(), "keydown", |e| {
        if dom::key_of(&e) == "Escape" {
            hide_collect();
        }
    });
}

pub fn init() {
    for id in ["media-picker-modal", "dm-attach-menu", "media-detail-modal", "media-context-menu"] {
        if let Some(el) = dom::by_id(id) {
            if el.parent_element().as_ref() != Some(dom::body().as_ref()) {
                let _ = dom::body().append_child(&el);
            }
        }
    }
    let settings_input = dom::input("settings-media-input");
    if let Some(si) = settings_input.clone() {
        dom::on_click("settings-media-add", {
            let si = si.clone();
            move |_| si.click()
        });
        let s2 = si.clone();
        dom::on_el(&si, "change", move |_| {
            let files = file_list(s2.files());
            s2.set_value("");
            dom::spawn(add_files(files, true));
        });
    }
    bind_dropzone(dom::by_id("settings-media-dropzone"), settings_input);
    bind_filter_group("settings-media-filters", |f| {
        with(|s| s.settings_filter = f);
        dom::spawn(render_settings());
    });
    bind_filter_group("media-picker-filters", |f| {
        with(|s| s.picker_filter = f);
        dom::spawn(render_picker());
    });
    if let Some(si) = dom::input("media-picker-search") {
        let s2 = si.clone();
        dom::on_el(&si, "input", move |_| {
            let q = s2.value();
            with(|s| s.picker_query = q);
            PICKER_TIMER.with(|t| t.set(150, || dom::spawn(render_picker())));
        });
    }
    dom::on_click("media-picker-close", |_| close_picker());
    if let Some(m) = dom::by_id("media-picker-modal") {
        dom::on_el(&m, "click", |e| {
            if dom::event_target_el(&e).is_some_and(|t| t.id() == "media-picker-modal") {
                close_picker();
            }
        });
    }
    dom::on_click("media-picker-open-settings", |_| {
        close_picker();
        crate::settings::open_user_settings("media");
    });
    dom::on_click("dm-attach-external", |_| {
        close_attachment_menu();
        dom::click_id(&with(|s| s.attach_input.clone()));
    });
    dom::on_click("dm-attach-library", |_| dom::spawn(open_picker()));

    // Detail modal.
    if let Some(modal) = dom::by_id("media-detail-modal") {
        dom::on_click("media-detail-save", |_| dom::spawn(save_detail()));
        dom::on_click("media-detail-skip", |_| advance_detail());
        dom::on_click("media-detail-close", |_| close_detail());
        dom::on_click("media-detail-delete", |_| dom::spawn(delete_from_detail()));
        let m2 = modal.clone();
        dom::on_el(&modal, "click", move |e| {
            if dom::event_target_el(&e).is_some_and(|t| m2.is_same_node(Some(&t))) {
                close_detail();
            }
        });
        dom::on_click("media-detail-tag-box", |e| {
            if dom::closest(&e, "button").is_none() {
                dom::focus_id("media-detail-tag-input");
            }
        });
        if let Some(ti) = dom::input("media-detail-tag-input") {
            let t2 = ti.clone();
            dom::on_el(&ti, "keydown", move |e| {
                let k = dom::key_of(&e);
                if matches!(k.as_str(), "Enter" | "," | " " | "Tab") {
                    if t2.value().trim().is_empty() {
                        if k == "Enter" {
                            e.prevent_default();
                            dom::spawn(save_detail());
                        }
                        return;
                    }
                    e.prevent_default();
                    add_detail_tags(&t2.value());
                    t2.set_value("");
                    return;
                }
                if k == "Backspace" && t2.value().is_empty() && with(|s| s.detail_tags.pop().is_some()) {
                    render_detail_tags();
                    dom::spawn(render_detail_suggestions());
                }
            });
            let t3 = ti.clone();
            dom::on_el(&ti, "blur", move |_| {
                if !t3.value().trim().is_empty() {
                    add_detail_tags(&t3.value());
                    t3.set_value("");
                }
            });
        }
        if let Some(ni) = dom::by_id("media-detail-name") {
            dom::on_el(&ni, "keydown", |e| {
                if dom::key_of(&e) == "Enter" {
                    e.prevent_default();
                    dom::spawn(save_detail());
                }
            });
        }
    }

    // Context menu.
    if let Some(menu) = dom::by_id("media-context-menu") {
        dom::on_el(&menu, "click", |e| {
            let Some(b) = dom::closest(&e, "[data-media-action]") else { return };
            let Some((item, surface)) = with(|s| s.context.clone()) else { return };
            let action = dom::data(&b, "mediaAction").unwrap_or_default();
            close_context_menu();
            dom::spawn(async move {
                match action.as_str() {
                    "edit" => {
                        if let Some(fresh) = get_item(&item.id).await {
                            open_detail(vec![fresh], "edit").await;
                        }
                    }
                    "delete" => {
                        delete_item(&item.id, true).await;
                    }
                    "send" if surface == "picker" => {
                        let card = dom::qs(&format!("#media-picker-grid [data-media-id=\"{}\"]", util::css_escape(&item.id)));
                        if let Some(c) = &card {
                            js::set(c.as_ref(), "disabled", true);
                            dom::add_class(c, "sending");
                        }
                        send_item(&item, card).await;
                    }
                    _ => {}
                }
            });
        });
        let m2 = menu.clone();
        dom::on_el(dom::document().as_ref(), "pointerdown", move |e| {
            if !dom::has_class(&m2, "hidden") && dom::closest(&e, "#media-context-menu").is_none() {
                close_context_menu();
            }
        });
        dom::on_el(dom::window().as_ref(), "resize", |_| close_context_menu());
        if let Some(g) = dom::by_id("media-picker-grid") {
            dom::on_el(&g, "scroll", |_| close_context_menu());
        }
    }

    dom::on_el(dom::document().as_ref(), "pointerdown", |e| {
        let open = dom::by_id("dm-attach-menu").is_some_and(|m| !dom::has_class(&m, "hidden"));
        if open && dom::closest(&e, "#dm-attach-menu, #dm-btn-file, #server-dm-btn-file, #fbtn").is_none() {
            close_attachment_menu();
        }
    });
    dom::on_capture(dom::document().as_ref(), "keydown", |e: Event| {
        if dom::key_of(&e) != "Escape" {
            return;
        }
        if dom::by_id("media-context-menu").is_some_and(|m| !dom::has_class(&m, "hidden")) {
            e.stop_propagation();
            close_context_menu();
            return;
        }
        if dom::by_id("media-detail-modal").is_some_and(|m| !dom::has_class(&m, "hidden")) {
            e.stop_propagation();
            close_detail();
            return;
        }
        close_attachment_menu();
        close_picker();
    });
    dom::on_el(dom::window().as_ref(), "resize", |_| close_attachment_menu());
    bind_collect();
    dom::spawn(refresh_surfaces());
}
