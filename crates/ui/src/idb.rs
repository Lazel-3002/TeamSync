//! Small async layer over IndexedDB (requests, transactions, cursors).

use crate::{dom, js};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

/// Resolves when the request succeeds (its `result`) or fails (its `error`).
pub async fn req(r: &IdbRequest) -> Result<JsValue, JsValue> {
    let (tx, rx) = crate::modals::futures_oneshot::<Result<JsValue, JsValue>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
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
    out
}

/// Resolves when the transaction commits.
pub async fn done(t: &IdbTransaction) -> Result<(), JsValue> {
    let (tx, rx) = crate::modals::futures_oneshot::<Result<(), JsValue>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let mk = |ok: bool| {
        let (tx, t2) = (tx.clone(), t.clone());
        Closure::once(move || {
            if let Some(f) = tx.borrow_mut().take() {
                f(if ok { Ok(()) } else { Err(js::get(t2.as_ref(), "error")) })
            }
        })
    };
    let (c, e, a) = (mk(true), mk(false), mk(false));
    t.set_oncomplete(Some(c.as_ref().unchecked_ref()));
    t.set_onerror(Some(e.as_ref().unchecked_ref()));
    t.set_onabort(Some(a.as_ref().unchecked_ref()));
    let out = rx.await.unwrap_or_else(|| Err("cancelled".into()));
    drop((c, e, a));
    out
}

pub async fn open(name: &str, version: u32, upgrade: impl FnOnce(&IdbDatabase, &IdbTransaction) + 'static) -> Result<IdbDatabase, JsValue> {
    let r = dom::window().indexed_db()?.ok_or("IndexedDB unavailable")?.open_with_u32(name, version)?;
    let r2 = r.clone();
    let up = Closure::once(move || {
        if let (Ok(db), Some(t)) = (r2.result().and_then(|d| d.dyn_into::<IdbDatabase>()), r2.transaction()) {
            upgrade(&db, &t);
        }
    });
    r.set_onupgradeneeded(Some(up.as_ref().unchecked_ref()));
    let db = req(&r).await?.dyn_into::<IdbDatabase>()?;
    drop(up);
    Ok(db)
}

/// Walks a cursor; `f` returns false to stop. Collects nothing itself.
pub async fn walk(r: IdbRequest, mut f: impl FnMut(&IdbCursorWithValue) -> bool + 'static) -> Result<(), JsValue> {
    let (tx, rx) = crate::modals::futures_oneshot::<Result<(), JsValue>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let (t1, t2, r1, r2) = (tx.clone(), tx, r.clone(), r.clone());
    let step = Closure::<dyn FnMut()>::new(move || {
        let cur = r1.result().ok().and_then(|c| c.dyn_into::<IdbCursorWithValue>().ok());
        match cur {
            Some(c) if f(&c) => {
                let _ = c.continue_();
            }
            _ => {
                if let Some(f) = t1.borrow_mut().take() {
                    f(Ok(()))
                }
            }
        }
    });
    let err = Closure::once(move || {
        if let Some(f) = t2.borrow_mut().take() {
            f(Err(js::get(r2.as_ref(), "error")))
        }
    });
    r.set_onsuccess(Some(step.as_ref().unchecked_ref()));
    r.set_onerror(Some(err.as_ref().unchecked_ref()));
    let out = rx.await.unwrap_or_else(|| Err("cancelled".into()));
    drop((step, err));
    out
}

pub fn key(parts: &[JsValue]) -> JsValue {
    js::arr(parts.iter().cloned())
}

pub fn bound(lo: &JsValue, hi: &JsValue, open_lo: bool, open_hi: bool) -> Result<IdbKeyRange, JsValue> {
    IdbKeyRange::bound_with_lower_open_and_upper_open(lo, hi, open_lo, open_hi)
}
