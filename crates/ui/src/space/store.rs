//! Per-account local store for groups/servers: `ts-spaces-<fid>` with
//! `spaces`, `events` (by_space_ts, by_space_ch_ts) and `ctl` stores
//! (port of js/space/store.js; same schema, version 2).

use crate::idb;
use crate::{js, state};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use wasm_bindgen::JsValue;
use web_sys::*;

const VERSION: u32 = 2;
pub const MAX_EVENTS_PER_SPACE: u32 = 20_000;

thread_local! {
    static DB: RefCell<Option<(String, IdbDatabase)>> = const { RefCell::new(None) };
}

async fn db() -> Result<IdbDatabase, JsValue> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return Err("no-identity".into());
    }
    if let Some(d) = DB.with(|d| d.borrow().as_ref().filter(|(f, _)| *f == fid).map(|(_, d)| d.clone())) {
        return Ok(d);
    }
    let d = idb::open(&format!("ts-spaces-{fid}"), VERSION, |db, t| {
        let names = db.object_store_names();
        if !names.contains("spaces") {
            let p = IdbObjectStoreParameters::new();
            p.set_key_path(&"gid".into());
            let _ = db.create_object_store_with_optional_parameters("spaces", &p);
        }
        let ev = if !names.contains("events") {
            let p = IdbObjectStoreParameters::new();
            p.set_key_path(&"id".into());
            let ev = db.create_object_store_with_optional_parameters("events", &p).ok();
            if let Some(ev) = &ev {
                let _ = ev.create_index_with_str_sequence("by_space_ts", &js::arr(["gid".into(), "ts".into()]));
            }
            ev
        } else {
            t.object_store("events").ok()
        };
        if let Some(ev) = ev {
            if !ev.index_names().contains("by_space_ch_ts") {
                let _ = ev.create_index_with_str_sequence("by_space_ch_ts", &js::arr(["gid".into(), "ch".into(), "ts".into()]));
            }
        }
        if !names.contains("ctl") {
            let p = IdbObjectStoreParameters::new();
            p.set_key_path(&"id".into());
            if let Ok(ctl) = db.create_object_store_with_optional_parameters("ctl", &p) {
                let _ = ctl.create_index_with_str_sequence("by_space_ts", &js::arr(["gid".into(), "ts".into()]));
            }
        }
    })
    .await?;
    DB.with(|x| *x.borrow_mut() = Some((fid, d.clone())));
    Ok(d)
}

pub fn reset() {
    DB.with(|d| *d.borrow_mut() = None);
}

async fn store(name: &str, write: bool) -> Result<(IdbTransaction, IdbObjectStore), JsValue> {
    let d = db().await?;
    let t = if write { d.transaction_with_str_and_mode(name, IdbTransactionMode::Readwrite)? } else { d.transaction_with_str(name)? };
    let s = t.object_store(name)?;
    Ok((t, s))
}

fn to_js(v: &Value) -> JsValue {
    js::to_js(v)
}

fn from_js(v: JsValue) -> Option<Value> {
    if js::is_nullish(&v) {
        None
    } else {
        js::from_js(v)
    }
}

fn space_range(gid: &str) -> Result<IdbKeyRange, JsValue> {
    idb::bound(&idb::key(&[gid.into(), f64::NEG_INFINITY.into()]), &idb::key(&[gid.into(), f64::INFINITY.into()]), false, false)
}

pub async fn put_space(space: &Value) -> Result<(), JsValue> {
    let (t, s) = store("spaces", true).await?;
    s.put(&to_js(space))?;
    idb::done(&t).await
}

pub async fn delete_space(gid: &str) -> Result<(), JsValue> {
    let d = db().await?;
    let t = d.transaction_with_str_sequence_and_mode(&js::arr(["spaces".into(), "events".into(), "ctl".into()]), IdbTransactionMode::Readwrite)?;
    t.object_store("spaces")?.delete(&gid.into())?;
    for name in ["events", "ctl"] {
        let r = t.object_store(name)?.index("by_space_ts")?.open_cursor_with_range(&JsValue::from(space_range(gid)?))?;
        dom_walk_delete(r);
    }
    idb::done(&t).await
}

fn dom_walk_delete(r: IdbRequest) {
    crate::dom::spawn(async move {
        let _ = idb::walk(r, |c| {
            let _ = c.delete();
            true
        })
        .await;
    });
}

pub async fn all_spaces() -> Vec<Value> {
    read_spaces().await.unwrap_or_default()
}

/// Okuma hatası ile "hiç kayıt yok" ayrılır (yedek, olmayanları sunucudan siler).
pub async fn read_spaces() -> Result<Vec<Value>, JsValue> {
    let (_, s) = store("spaces", false).await?;
    let all = js_sys::Array::from(&idb::req(&s.get_all()?).await?);
    Ok(all.iter().filter_map(from_js).collect())
}

fn unique(records: Vec<Value>) -> Vec<Value> {
    let mut seen = HashSet::new();
    records.into_iter().filter(|r| r["id"].as_str().is_some_and(|i| seen.insert(i.to_string()))).collect()
}

async fn add_new(name: &str, records: Vec<Value>) -> Vec<Value> {
    let records = unique(records);
    if records.is_empty() {
        return Vec::new();
    }
    let r: Result<Vec<Value>, JsValue> = async {
        let (t, s) = store(name, true).await?;
        let mut added = Vec::new();
        for rec in records {
            let id = rec["id"].as_str().unwrap_or("").to_string();
            let existing = idb::req(&s.get(&id.into())?).await?;
            if js::is_nullish(&existing) {
                s.put(&to_js(&rec))?;
                added.push(rec);
            }
        }
        idb::done(&t).await?;
        Ok(added)
    }
    .await;
    r.unwrap_or_default()
}

/// Inserts records not seen before; returns the newly added ones.
pub async fn add_events(records: Vec<Value>) -> Vec<Value> {
    add_new("events", records).await
}

pub async fn add_control(records: Vec<Value>) -> Vec<Value> {
    add_new("ctl", records).await
}

async fn has(name: &str, id: &str) -> bool {
    let r: Result<bool, JsValue> = async {
        let (_, s) = store(name, false).await?;
        Ok(!js::is_nullish(&idb::req(&s.get(&id.into())?).await?))
    }
    .await;
    r.unwrap_or(false)
}

pub async fn has_event(id: &str) -> bool {
    has("events", id).await
}

pub async fn has_control(id: &str) -> bool {
    has("ctl", id).await
}

pub async fn get_event(id: &str) -> Option<Value> {
    let (_, s) = store("events", false).await.ok()?;
    from_js(idb::req(&s.get(&id.into()).ok()?).await.ok()?)
}

async fn collect(r: IdbRequest, limit: usize, newest: bool) -> Vec<Value> {
    let out = std::rc::Rc::new(RefCell::new(Vec::new()));
    let o2 = out.clone();
    let _ = idb::walk(r, move |c| {
        if o2.borrow().len() >= limit {
            return false;
        }
        if let Some(v) = c.value().ok().and_then(from_js) {
            o2.borrow_mut().push(v);
        }
        true
    })
    .await;
    let mut v = std::mem::take(&mut *out.borrow_mut());
    if newest {
        v.reverse();
    }
    v
}

/// Events of a space from `since`, oldest first (or the newest `limit`).
pub async fn events_of(gid: &str, since: f64, limit: usize, newest: bool) -> Vec<Value> {
    let r: Result<IdbRequest, JsValue> = async {
        let (_, s) = store("events", false).await?;
        let range = idb::bound(&idb::key(&[gid.into(), since.into()]), &idb::key(&[gid.into(), f64::INFINITY.into()]), false, false)?;
        s.index("by_space_ts")?.open_cursor_with_range_and_direction(&range, if newest { IdbCursorDirection::Prev } else { IdbCursorDirection::Next })
    }
    .await;
    match r {
        Ok(r) => collect(r, limit, newest).await,
        Err(_) => Vec::new(),
    }
}

pub async fn count_of(gid: &str) -> u32 {
    let r: Result<u32, JsValue> = async {
        let (_, s) = store("events", false).await?;
        Ok(idb::req(&s.index("by_space_ts")?.count_with_key(&JsValue::from(space_range(gid)?))?).await?.as_f64().unwrap_or(0.0) as u32)
    }
    .await;
    r.unwrap_or(0)
}

/// Keeps the newest `cap` events of a space.
pub async fn prune(gid: &str, cap: u32) -> u32 {
    let n = count_of(gid).await;
    if n <= cap {
        return 0;
    }
    let drop_n = n - cap;
    let r: Result<u32, JsValue> = async {
        let (t, s) = store("events", true).await?;
        let cur = s.index("by_space_ts")?.open_cursor_with_range(&JsValue::from(space_range(gid)?))?;
        let k = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let k2 = k.clone();
        idb::walk(cur, move |c| {
            if k2.get() >= drop_n {
                return false;
            }
            let _ = c.delete();
            k2.set(k2.get() + 1);
            true
        })
        .await?;
        idb::done(&t).await?;
        Ok(k.get())
    }
    .await;
    r.unwrap_or(0)
}

pub async fn control_of(gid: &str, since: f64) -> Vec<Value> {
    let r: Result<Vec<Value>, JsValue> = async {
        let (_, s) = store("ctl", false).await?;
        let range = idb::bound(&idb::key(&[gid.into(), since.into()]), &idb::key(&[gid.into(), f64::INFINITY.into()]), false, false)?;
        let all = js_sys::Array::from(&idb::req(&s.index("by_space_ts")?.get_all_with_key(&range)?).await?);
        Ok(all.iter().filter_map(from_js).collect())
    }
    .await;
    r.unwrap_or_default()
}

/// Channel messages strictly between `after` and `before`, newest `limit`
/// (returned oldest first when `newest`).
pub async fn channel_events(gid: &str, ch: &str, before: f64, after: f64, limit: usize, newest: bool) -> Vec<Value> {
    let r: Result<IdbRequest, JsValue> = async {
        let (_, s) = store("events", false).await?;
        let range = idb::bound(&idb::key(&[gid.into(), ch.into(), after.into()]), &idb::key(&[gid.into(), ch.into(), before.into()]), true, true)?;
        s.index("by_space_ch_ts")?.open_cursor_with_range_and_direction(&range, if newest { IdbCursorDirection::Prev } else { IdbCursorDirection::Next })
    }
    .await;
    match r {
        Ok(r) => collect(r, limit, newest).await,
        Err(_) => Vec::new(),
    }
}
