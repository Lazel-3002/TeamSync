//! Small dynamic-JS helpers. `web-sys` covers most APIs with typed bindings;
//! these helpers fill the gaps (newer WebRTC fields, YouTube's player object,
//! values that arrive as plain JSON-ish objects, …) without bloating the
//! binding surface.

use js_sys::{Array, Function, Object, Promise, Reflect};
use serde::de::DeserializeOwned;
use serde::Serialize;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

pub fn get(obj: &JsValue, key: &str) -> JsValue {
    Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

pub fn get_path(obj: &JsValue, path: &[&str]) -> JsValue {
    let mut cur = obj.clone();
    for k in path {
        if cur.is_null() || cur.is_undefined() {
            return JsValue::UNDEFINED;
        }
        cur = get(&cur, k);
    }
    cur
}

pub fn set(obj: &JsValue, key: &str, val: impl Into<JsValue>) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), &val.into());
}

pub fn has(obj: &JsValue, key: &str) -> bool {
    Reflect::has(obj, &JsValue::from_str(key)).unwrap_or(false)
}

pub fn get_str(obj: &JsValue, key: &str) -> Option<String> {
    get(obj, key).as_string()
}

pub fn get_f64(obj: &JsValue, key: &str) -> Option<f64> {
    get(obj, key).as_f64()
}

pub fn get_bool(obj: &JsValue, key: &str) -> Option<bool> {
    get(obj, key).as_bool()
}

/// Calls `obj[method](...args)`.
pub fn call(obj: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let f: Function = get(obj, method).dyn_into().map_err(|_| JsValue::from_str(&format!("{method} is not a function")))?;
    let arr: Array = args.iter().collect();
    f.apply(obj, &arr)
}

pub async fn call_async(obj: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let p = call(obj, method, args)?;
    await_value(p).await
}

/// Awaits a value if it is a thenable, otherwise returns it unchanged.
pub async fn await_value(v: JsValue) -> Result<JsValue, JsValue> {
    if v.is_instance_of::<Promise>() {
        JsFuture::from(v.unchecked_into::<Promise>()).await
    } else {
        Ok(v)
    }
}

pub async fn await_promise(p: Promise) -> Result<JsValue, JsValue> {
    JsFuture::from(p).await
}

pub fn obj() -> JsValue {
    Object::new().into()
}

/// `obj[key]` as an array, empty when missing or not an array (`x || []`):
/// `Array::from(undefined)` throws.
pub fn get_arr(o: &JsValue, key: &str) -> Array {
    get(o, key).dyn_into::<Array>().unwrap_or_else(|_| Array::new())
}

pub fn arr(items: impl IntoIterator<Item = JsValue>) -> JsValue {
    items.into_iter().collect::<Array>().into()
}

pub fn is_nullish(v: &JsValue) -> bool {
    v.is_null() || v.is_undefined()
}

pub fn global() -> JsValue {
    js_sys::global().into()
}

/// Serializes a Rust value into a plain JS object (maps become objects).
pub fn to_js<T: Serialize + ?Sized>(v: &T) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap_or(JsValue::NULL)
}

pub fn from_js<T: DeserializeOwned>(v: JsValue) -> Option<T> {
    serde_wasm_bindgen::from_value(v).ok()
}

/// JSON round-trip helpers: most protocol messages are JSON text on the wire.
pub fn json_stringify(v: &JsValue) -> String {
    js_sys::JSON::stringify(v).ok().and_then(|s| s.as_string()).unwrap_or_default()
}

pub fn json_parse(s: &str) -> Option<JsValue> {
    js_sys::JSON::parse(s).ok()
}

pub fn js_err(e: JsValue) -> String {
    if let Some(s) = e.as_string() {
        return s;
    }
    if let Some(m) = get(&e, "message").as_string() {
        return m;
    }
    format!("{e:?}")
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    pub fn console_log(s: &str);
    #[wasm_bindgen(js_namespace = console, js_name = warn)]
    pub fn console_warn(s: &str);
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    pub fn console_error(s: &str);
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::js::console_log(&format!($($t)*)) };
}
#[macro_export]
macro_rules! warn {
    ($($t:tt)*) => { $crate::js::console_warn(&format!($($t)*)) };
}
#[macro_export]
macro_rules! error {
    ($($t:tt)*) => { $crate::js::console_error(&format!($($t)*)) };
}

/// Builds a JS object literal: `jsobj! { "type" => "hello", "id" => id }`.
#[macro_export]
macro_rules! jsobj {
    ($($k:expr => $v:expr),* $(,)?) => {{
        let o = $crate::js::obj();
        $( $crate::js::set(&o, $k, ::wasm_bindgen::JsValue::from($v)); )*
        o
    }};
}
