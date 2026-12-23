//! Moves the 1.x data (localStorage, IndexedDB) into this profile before the
//! app starts. The native side (app/src/migrate.rs) reads the old databases and
//! hands them over as JSON frames; here they are written back. What is already
//! here wins, so repeating a failed import is harmless.

use crate::i18n::{self, t};
use crate::{bridge, dom, idb, js, storage};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use js_sys::{Array, Function, Object, Reflect, Uint8Array};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use teamsync_core::migration as rules;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{IdbDatabase, IdbObjectStoreParameters, IdbTransactionMode};

/// Written last: its presence means that everything else has arrived.
const DONE: &str = "teamsync_electron_import";
const TRIES: &str = "teamsync_electron_import_tries";
/// From this many failures on it is tried only once a day.
const MANY_TRIES: u64 = 5;
/// A database that cannot be read is given up after this many starts.
const PARTIAL_TRIES: u64 = 3;
const DAY_MS: f64 = 24.0 * 3600.0 * 1000.0;
const BATCH: usize = 200;
const BATCH_BYTES: usize = 8 << 20;
/// Without progress for this long the app starts anyway.
const STALL_MS: f64 = 60_000.0;

/// Calls `start_ui` exactly once: at once when there is nothing to import,
/// otherwise when the import has ended, however it ended.
pub fn before_start(start_ui: fn()) {
    if storage::get(DONE).is_some() || !bridge::available() {
        return start_ui();
    }
    dom::spawn(async move {
        let info: Value = bridge::invoke("migration_available", json!({})).await.unwrap_or(Value::Null);
        if info["available"].as_bool() != Some(true) || !due() {
            return start_ui();
        }
        let veil = show_veil(info["lang"].as_str().unwrap_or("en"));
        let started = Rc::new(Cell::new(false));
        let begin = {
            let started = started.clone();
            move || {
                if !started.replace(true) {
                    start_ui();
                    veil.remove();
                }
            }
        };
        let progress = Rc::new(Progress { at: Cell::new(js_sys::Date::now()), reading: Cell::new(false), stop: Cell::new(false) });
        watch(progress.clone(), begin.clone());
        let result = run(&progress).await;
        record(&result);
        begin();
    });
}

struct Progress {
    at: Cell<f64>,
    /// The export is finished, frames are coming in.
    reading: Cell<bool>,
    stop: Cell<bool>,
}

/// An IndexedDB request that never answers must not keep the app closed.
fn watch(p: Rc<Progress>, begin: impl Fn() + 'static) {
    dom::spawn(async move {
        loop {
            dom::sleep(2000).await;
            if p.stop.get() {
                return;
            }
            if p.reading.get() && js_sys::Date::now() - p.at.get() > STALL_MS {
                crate::warn!("1.x import: no progress, starting without it");
                p.stop.set(true);
                return begin();
            }
        }
    });
}

fn tries() -> (u64, f64) {
    let v = storage::get_value(TRIES);
    (v["n"].as_u64().unwrap_or(0), v["at"].as_f64().unwrap_or(0.0))
}

fn due() -> bool {
    let (n, at) = tries();
    n < MANY_TRIES || (js_sys::Date::now() - at).abs() > DAY_MS
}

fn record(result: &Result<Stats, String>) {
    let (n, _) = tries();
    let now = js_sys::Date::now();
    let report = match result {
        Ok(s) if s.failed.is_empty() || n + 1 >= PARTIAL_TRIES => {
            let report = s.report("ok");
            storage::set(DONE, &json!({ "v": 1, "at": now, "result": report }).to_string());
            storage::remove(TRIES);
            report
        }
        other => {
            storage::set(TRIES, &json!({ "n": n + 1, "at": now }).to_string());
            match other {
                Ok(s) => s.report("partial, tried again at the next start"),
                Err(e) => json!({ "result": "failed, tried again at the next start", "error": e }),
            }
        }
    };
    crate::log!("1.x import: {report}");
    bridge::send("migration_finish", json!({ "report": report }));
}

fn show_veil(lang: &str) -> web_sys::HtmlElement {
    // Kayıtlı dil henüz eski profilde; yerel ayar dosyasındaki dil kullanılır.
    i18n::set_preview_language(Some(lang.to_string()));
    let (title, hint) = (t("migration.title"), t("migration.hint"));
    i18n::set_preview_language(None);
    let veil = dom::create("div");
    dom::set_attr(&veil, "role", "status");
    dom::set_attr(
        &veil,
        "style",
        "position:fixed;inset:0;z-index:2147483647;visibility:visible;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:14px;padding:24px;background:#1e1f22;color:#f2f3f5;font:400 14px/1.5 'Segoe UI',sans-serif;text-align:center;-webkit-app-region:drag",
    );
    veil.set_inner_html(&format!(
        "<style>@keyframes ts-import{{from{{transform:translateX(-100%)}}to{{transform:translateX(280%)}}}}</style>\
         <img src=\"assets/icon.png\" alt=\"\" width=\"56\" height=\"56\" style=\"border-radius:12px\">\
         <div style=\"font-size:18px;font-weight:600\">{}</div>\
         <div style=\"max-width:380px;color:#b5bac1\">{}</div>\
         <div style=\"width:220px;height:3px;border-radius:2px;overflow:hidden;background:#3a3c43\">\
         <div style=\"width:36%;height:100%;border-radius:2px;background:#8f96a3;animation:ts-import 1.4s ease-in-out infinite\"></div></div>",
        dom::esc(&title),
        dom::esc(&hint)
    ));
    let _ = dom::body().append_child(&veil);
    veil
}

#[derive(Default)]
struct Stats {
    records: u64,
    /// Records that were here already.
    present: u64,
    lost: u64,
    settings: u64,
    merged: u64,
    databases: u64,
    failed: Vec<String>,
    notes: Vec<String>,
}

impl Stats {
    fn report(&self, result: &str) -> Value {
        json!({
            "result": result, "databases": self.databases, "records": self.records, "present": self.present, "lost": self.lost,
            "settings": self.settings, "merged": self.merged, "failed": self.failed, "notes": self.notes,
        })
    }
    fn lose(&mut self, why: &str) {
        self.lost += 1;
        if self.notes.len() < 10 && !self.notes.iter().any(|n| n == why) {
            self.notes.push(why.chars().take(160).collect());
        }
    }
}

async fn run(p: &Progress) -> Result<Stats, String> {
    let ready: Value = bridge::invoke("migration_prepare", json!({})).await?;
    if ready["ok"].as_bool() != Some(true) {
        return Err(ready["error"].as_str().unwrap_or("export failed").to_string());
    }
    let mut import = Import::default();
    p.at.set(js_sys::Date::now());
    p.reading.set(true);
    let result = import.read_all(p).await;
    if let Some(db) = import.db.take() {
        db.close();
    }
    let stopped = p.stop.replace(true);
    result?;
    if stopped {
        return Err("no progress".into());
    }
    if !import.ended {
        return Err("the export is incomplete".into());
    }
    Ok(import.stats)
}

/// A non-extractable or exported `CryptoKey` that has to be imported again.
struct PendingKey {
    holder: JsValue,
    name: JsValue,
    spec: JsValue,
    /// SPKI of the public half next to it.
    partner: Option<String>,
}

#[derive(Default)]
struct Import {
    /// Public point -> PKCS#8, both base64 (keyscan.rs).
    keys: HashMap<String, String>,
    bins: HashMap<u32, Vec<Uint8Array>>,
    db: Option<IdbDatabase>,
    store: Option<String>,
    batch: Vec<(Option<JsValue>, JsValue)>,
    batch_bytes: usize,
    /// localStorage entries received.
    entries: u64,
    stats: Stats,
    /// The old profile must contain settings / databases.
    expected: (bool, bool),
    ended: bool,
}

impl Import {
    async fn read_all(&mut self, p: &Progress) -> Result<(), String> {
        loop {
            let raw = bridge::invoke_raw("migration_read", json!({})).await?;
            let bytes = Uint8Array::new(&raw).to_vec();
            if bytes.is_empty() {
                return self.flush().await;
            }
            let mut rest = bytes.as_slice();
            while let Some((head, tail)) = rest.split_first_chunk::<4>() {
                let n = u32::from_le_bytes(*head) as usize;
                let text = tail.get(..n).and_then(|b| std::str::from_utf8(b).ok()).ok_or("damaged export")?;
                rest = &tail[n..];
                self.frame(text).await?;
                p.at.set(js_sys::Date::now());
                if p.stop.get() {
                    return Err("no progress".into());
                }
            }
        }
    }

    async fn frame(&mut self, text: &str) -> Result<(), String> {
        let f = js::json_parse(text).ok_or("damaged frame")?;
        match js::get_str(&f, "t").unwrap_or_default().as_str() {
            "keys" => {
                self.expected = (js::get_bool(&f, "settings") == Some(true), js::get_bool(&f, "databases") == Some(true));
                for pair in js::get_arr(&f, "v").iter().filter_map(|p| p.dyn_into::<Array>().ok()) {
                    if let (Some(point), Some(key)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
                        self.keys.insert(point, key);
                    }
                }
            }
            "bin" => {
                let id = js::get_f64(&f, "id").unwrap_or(0.0) as u32;
                let bytes = STANDARD.decode(js::get_str(&f, "d").unwrap_or_default()).map_err(|_| "damaged data")?;
                self.bins.entry(id).or_default().push(Uint8Array::from(bytes.as_slice()));
                self.batch_bytes += bytes.len();
            }
            "db" => {
                self.flush().await?;
                self.store = None;
                if let Some(old) = self.db.take() {
                    old.close();
                }
                let name = js::get_str(&f, "name").unwrap_or_default();
                match open_database(&name, &f).await {
                    Ok(db) => {
                        self.stats.databases += 1;
                        self.db = Some(db);
                    }
                    Err(e) => self.stats.failed.push(format!("{}: {}", public_name(&name), js::js_err(e))),
                }
            }
            "store" => {
                self.flush().await?;
                let name = js::get_str(&f, "name").unwrap_or_default();
                let there = self.db.as_ref().is_some_and(|d| d.object_store_names().contains(&name));
                if !there && self.db.is_some() {
                    self.stats.notes.push(format!("store {name} does not exist here"));
                }
                self.store = there.then_some(name);
            }
            "rec" => {
                if self.store.is_some() {
                    match self.decode_record(&f, text.contains("\"$\":")).await {
                        Ok(rec) => {
                            self.batch.push(rec);
                            self.batch_bytes += text.len();
                        }
                        Err(e) => self.stats.lose(&e),
                    }
                }
                self.bins.clear();
                if self.batch.len() >= BATCH || self.batch_bytes >= BATCH_BYTES {
                    self.flush().await?;
                }
            }
            "lost" => {
                self.bins.clear();
                self.stats.lose(&js::get_str(&f, "m").unwrap_or_default());
            }
            "err" => {
                let name = js::get_str(&f, "db").unwrap_or_default();
                self.stats.failed.push(format!("{}: {}", public_name(&name), js::get_str(&f, "m").unwrap_or_default()));
            }
            "ls" => {
                self.flush().await?;
                self.entries += 1;
                self.setting(&js::get(&f, "k"), &js::get(&f, "v"))?;
            }
            "end" => {
                self.flush().await?;
                self.ended = true;
                if self.expected.0 && self.entries == 0 {
                    self.stats.failed.push("the old settings could not be read".into());
                }
                if self.expected.1 && self.stats.databases == 0 && self.stats.failed.is_empty() {
                    self.stats.failed.push("the old databases could not be read".into());
                }
            }
            other => return Err(format!("unknown frame {other}")),
        }
        Ok(())
    }

    /// One localStorage entry. JS strings are passed through unchanged (they
    /// may hold unpaired surrogates).
    fn setting(&mut self, key: &JsValue, value: &JsValue) -> Result<(), String> {
        let ls: JsValue = dom::window().local_storage().ok().flatten().ok_or("no localStorage")?.into();
        let name = key.as_string().unwrap_or_default();
        if rules::skip_key(&name) || name == DONE || name == TRIES {
            return Ok(());
        }
        let current = js::call(&ls, "getItem", &[key.clone()]).map_err(js::js_err)?;
        let Some(current) = current.as_string() else {
            js::call(&ls, "setItem", &[key.clone(), value.clone()]).map_err(|e| format!("setting: {}", js::js_err(e)))?;
            self.stats.settings += 1;
            return Ok(());
        };
        let old = value.as_string().unwrap_or_default();
        if let Some(next) = rules::merge_value(&name, &old, &current) {
            let stored = storage::try_set(&name, &next)
                // Kota: metinler kalsın, eski görsel içerikleri düşsün.
                || rules::without_media(&old).and_then(|o| rules::merge_value(&name, &o, &current)).is_some_and(|n| storage::try_set(&name, &n));
            if stored {
                self.stats.merged += 1;
            } else {
                self.stats.lose("a list did not fit into the storage");
            }
        }
        Ok(())
    }

    async fn decode_record(&mut self, f: &JsValue, special: bool) -> Result<(Option<JsValue>, JsValue), String> {
        let key = js::has(f, "k").then(|| js::get(f, "k"));
        let value = js::get(f, "v");
        if !special {
            return Ok((key, value));
        }
        let mut pending = Vec::new();
        let key = key.map(|k| self.decode(&k, &mut pending)).transpose()?;
        let holder = js::arr([self.decode(&value, &mut pending)?]);
        // Değerin kendisi CryptoKey ise dizinin 0. elemanı olarak yerleşir.
        if js::get_str(&value, "$").as_deref() == Some("k") {
            pending.push(PendingKey { holder: holder.clone(), name: 0.into(), spec: value, partner: None });
        }
        for p in pending {
            let k = self.import_key(&p).await?;
            Reflect::set(&p.holder, &p.name, &k).map_err(js::js_err)?;
        }
        Ok((key, js::get(&holder, "0")))
    }

    fn take_bytes(&mut self, spec: &JsValue) -> Result<Vec<Uint8Array>, String> {
        let id = js::get_f64(spec, "id").unwrap_or(0.0) as u32;
        let parts = self.bins.remove(&id).unwrap_or_default();
        let have: f64 = parts.iter().map(|p| p.length() as f64).sum();
        if Some(have) != js::get_f64(spec, "n") {
            return Err("a file is incomplete".into());
        }
        Ok(parts)
    }

    fn decode(&mut self, v: &JsValue, pending: &mut Vec<PendingKey>) -> Result<JsValue, String> {
        if let Some(list) = v.dyn_ref::<Array>() {
            let out = Array::new();
            for x in list.iter() {
                out.push(&self.decode(&x, pending)?);
            }
            return Ok(out.into());
        }
        if !v.is_object() {
            return Ok(v.clone());
        }
        let Some(kind) = js::get_str(v, "$") else {
            let out = js::obj();
            for e in Object::entries(v.unchecked_ref::<Object>()).iter() {
                let e: Array = e.unchecked_into();
                self.put(&out, &e.get(0), &e.get(1), v, pending)?;
            }
            return Ok(out);
        };
        let text = js::get_str(v, "v").unwrap_or_default();
        Ok(match kind.as_str() {
            "u" => JsValue::UNDEFINED,
            "n" => match text.as_str() {
                "NaN" => f64::NAN,
                "Infinity" => f64::INFINITY,
                "-Infinity" => f64::NEG_INFINITY,
                _ => -0.0,
            }
            .into(),
            "i" => js_sys::BigInt::new(&JsValue::from_str(&text)).map_err(|_| "bad number")?.into(),
            "d" => js_sys::Date::new(&JsValue::from_f64(js::get_f64(v, "v").unwrap_or(f64::NAN))).into(),
            "b" => {
                let n = js::get_f64(v, "n").unwrap_or(0.0) as u32;
                let parts = self.take_bytes(v)?;
                let all = Uint8Array::new_with_length(n);
                let mut at = 0;
                for p in parts {
                    all.set(&p, at);
                    at += p.length();
                }
                match js::get_str(v, "c").as_deref() {
                    Some("ArrayBuffer") | None => all.buffer().into(),
                    Some("Uint8Array") => all.into(),
                    Some(c) => construct(c, &[all.buffer().into()])?,
                }
            }
            "f" => {
                let parts: Array = self.take_bytes(v)?.into_iter().collect();
                let options = crate::jsobj! { "type" => js::get(v, "type") };
                match js::get_str(v, "name") {
                    Some(name) => {
                        js::set(&options, "lastModified", js::get(v, "lm"));
                        construct("File", &[parts.into(), name.into(), options])?
                    }
                    None => construct("Blob", &[parts.into(), options])?,
                }
            }
            "m" => {
                let out = js_sys::Map::new();
                for e in js::get_arr(v, "v").iter() {
                    out.set(&self.decode(&js::get(&e, "0"), pending)?, &self.decode(&js::get(&e, "1"), pending)?);
                }
                out.into()
            }
            "s" => {
                let out = js_sys::Set::new(&JsValue::UNDEFINED);
                for e in js::get_arr(v, "v").iter() {
                    out.add(&self.decode(&e, pending)?);
                }
                out.into()
            }
            "o" => {
                let out = js::obj();
                for e in js::get_arr(v, "v").iter() {
                    self.put(&out, &js::get(&e, "0"), &js::get(&e, "1"), v, pending)?;
                }
                out
            }
            // Yerine sonra gerçek anahtar konur (import_key).
            "k" => JsValue::NULL,
            _ => return Err("unknown value".into()),
        })
    }

    fn put(&mut self, out: &JsValue, name: &JsValue, value: &JsValue, parent: &JsValue, pending: &mut Vec<PendingKey>) -> Result<(), String> {
        if value.is_object() && js::get_str(value, "$").as_deref() == Some("k") {
            let partner = js::get_str(&js::get(parent, "publicKey"), "d");
            pending.push(PendingKey { holder: out.clone(), name: name.clone(), spec: value.clone(), partner });
        }
        let v = self.decode(value, pending)?;
        // defineProperty: "__proto__" adlı alan nesnenin türünü değiştirmesin.
        let d = crate::jsobj! { "value" => v, "writable" => true, "enumerable" => true, "configurable" => true };
        Reflect::define_property(out.unchecked_ref::<Object>(), name, d.unchecked_ref::<Object>()).map_err(js::js_err)?;
        Ok(())
    }

    async fn import_key(&self, p: &PendingKey) -> Result<JsValue, String> {
        let (format, data) = match js::get_str(&p.spec, "d") {
            Some(d) => (js::get_str(&p.spec, "fmt").unwrap_or_default(), d),
            None => {
                let spki = p.partner.as_deref().and_then(|d| STANDARD.decode(d).ok()).ok_or("a key cannot be moved")?;
                let point = spki.len().checked_sub(65).map(|i| STANDARD.encode(&spki[i..])).unwrap_or_default();
                ("pkcs8".to_string(), self.keys.get(&point).cloned().ok_or("a private key was not found")?)
            }
        };
        let bytes = STANDARD.decode(data).map_err(|_| "damaged key")?;
        let subtle = js::get_path(&js::global(), &["crypto", "subtle"]);
        js::call_async(
            &subtle,
            "importKey",
            &[format.into(), Uint8Array::from(bytes.as_slice()).into(), js::get(&p.spec, "alg"), js::get(&p.spec, "ext"), js::get(&p.spec, "usages")],
        )
        .await
        .map_err(|e| format!("key: {}", js::js_err(e)))
    }

    /// Writes the collected records; existing keys are left alone.
    async fn flush(&mut self) -> Result<(), String> {
        self.batch_bytes = 0;
        let batch = std::mem::take(&mut self.batch);
        let (Some(db), Some(store)) = (&self.db, &self.store) else { return Ok(()) };
        if batch.is_empty() {
            return Ok(());
        }
        let fail = |e: JsValue| format!("database: {}", js::js_err(e));
        let tx = db.transaction_with_str_and_mode(store, IdbTransactionMode::Readwrite).map_err(fail)?;
        let os = tx.object_store(store).map_err(fail)?;
        let rejected = Rc::new(RefCell::new(Vec::<String>::new()));
        let on_error = {
            let rejected = rejected.clone();
            // İşlemin tamamı geri alınmasın: hata burada tüketilir.
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                e.prevent_default();
                e.stop_propagation();
                let err = js::get_path(e.as_ref(), &["target", "error"]);
                rejected.borrow_mut().push(js::get_str(&err, "name").unwrap_or_default());
            })
        };
        let total = batch.len() as u64;
        let mut refused = 0;
        for (key, value) in &batch {
            let r = match key {
                Some(k) => os.add_with_key(value, k),
                None => os.add(value),
            };
            match r {
                Ok(r) => r.set_onerror(Some(on_error.as_ref().unchecked_ref())),
                Err(e) => {
                    refused += 1;
                    self.stats.lose(&js::js_err(e));
                }
            }
        }
        let done = idb::done(&tx).await;
        drop(on_error);
        done.map_err(fail)?;
        let rejected = rejected.take();
        let present = rejected.iter().filter(|n| *n == "ConstraintError").count() as u64;
        for other in rejected.iter().filter(|n| *n != "ConstraintError") {
            self.stats.lose(other);
        }
        self.stats.present += present;
        self.stats.records += total - refused - rejected.len() as u64;
        Ok(())
    }
}

/// Database names may contain the user's friend id; the log gets only the kind.
fn public_name(name: &str) -> String {
    ["ts-spaces-", "ts-backup-", "ts-pmedia-"].iter().find(|p| name.starts_with(**p)).map(|p| format!("{p}*")).unwrap_or_else(|| name.to_string())
}

fn construct(class: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let f: Function = js::get(&js::global(), class).dyn_into().map_err(|_| format!("unknown type {class}"))?;
    Reflect::construct(&f, &args.iter().collect::<Array>()).map_err(js::js_err)
}

/// Opens the database, with the old schema if it does not exist here yet.
async fn open_database(name: &str, frame: &JsValue) -> Result<IdbDatabase, JsValue> {
    let version = js::get_f64(frame, "version").unwrap_or(1.0).max(1.0) as u32;
    let stores = js::get_arr(frame, "stores");
    let opened = idb::open(name, version, move |db, _| {
        for s in stores.iter() {
            let store_name = js::get_str(&s, "name").unwrap_or_default();
            if db.object_store_names().contains(&store_name) {
                continue;
            }
            let options = IdbObjectStoreParameters::new();
            options.set_key_path(&js::get(&s, "keyPath"));
            options.set_auto_increment(js::get_bool(&s, "autoIncrement").unwrap_or(false));
            let Ok(os) = db.create_object_store_with_optional_parameters(&store_name, &options) else { continue };
            for i in js::get_arr(&s, "indexes").iter() {
                let flags = crate::jsobj! { "unique" => js::get(&i, "unique"), "multiEntry" => js::get(&i, "multiEntry") };
                let _ = js::call(os.as_ref(), "createIndex", &[js::get(&i, "name"), js::get(&i, "keyPath"), flags]);
            }
        }
    })
    .await;
    match opened {
        // Yeni profil daha yeni bir şemayla açılmış: olduğu gibi kullan.
        Err(e) if js::get_str(&e, "name").as_deref() == Some("VersionError") => {
            let r = dom::window().indexed_db()?.ok_or("IndexedDB unavailable")?.open(name)?;
            idb::req(&r).await?.dyn_into()
        }
        r => r,
    }
}
