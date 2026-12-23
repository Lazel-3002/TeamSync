//! Minimal Supabase client (replaces supabase-js): GoTrue password auth with
//! a persisted, auto-refreshed session, PostgREST, RPC and Storage. The
//! session is stored under supabase-js' own localStorage key and format.

use crate::{dom, js, storage};
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{Request, RequestInit, Response};

#[derive(Clone, Debug)]
pub struct Error {
    pub status: u16,
    pub code: String,
    pub message: String,
    /// Network failure (no HTTP response at all).
    pub network: bool,
}

impl Error {
    fn net(msg: String) -> Self {
        Error { status: 0, code: String::new(), message: msg, network: true }
    }
    /// Supabase asleep, no internet, 5xx: "account missing" must not be assumed.
    pub fn is_unreachable(&self) -> bool {
        self.network || self.status == 0 || self.status >= 500 || {
            let m = self.message.to_lowercase();
            m.contains("failed to fetch") || m.contains("networkerror") || m.contains("load failed")
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
pub struct Config {
    pub url: String,
    pub anon_key: String,
}

thread_local! {
    static CONFIG: RefCell<Option<Config>> = const { RefCell::new(None) };
    static SESSION: RefCell<Option<Value>> = const { RefCell::new(None) };
}

pub fn init(url: &str, key: &str) {
    CONFIG.with(|c| *c.borrow_mut() = Some(Config { url: url.trim_end_matches('/').to_string(), anon_key: key.to_string() }));
    SESSION.with(|s| *s.borrow_mut() = storage::get_json(&storage_key()));
}

pub fn available() -> bool {
    CONFIG.with(|c| c.borrow().is_some())
}

fn cfg() -> Option<Config> {
    CONFIG.with(|c| c.borrow().clone())
}

fn storage_key() -> String {
    // supabase-js: `sb-<project ref>-auth-token`.
    let r = cfg()
        .and_then(|c| c.url.split("//").nth(1).and_then(|h| h.split('.').next()).map(str::to_string))
        .unwrap_or_default();
    format!("sb-{r}-auth-token")
}

fn save_session(s: Option<Value>) {
    match &s {
        Some(v) => storage::set_json(&storage_key(), v),
        None => storage::remove(&storage_key()),
    }
    SESSION.with(|c| *c.borrow_mut() = s);
}

async fn http(method: &str, path: &str, body: Option<Body>, headers: &[(&str, String)], auth: bool) -> Result<(u16, Value)> {
    let cfg = cfg().ok_or_else(|| Error::net("supabase not configured".into()))?;
    let init = RequestInit::new();
    init.set_method(method);
    let h = web_sys::Headers::new().map_err(|e| Error::net(js::js_err(e)))?;
    let _ = h.set("apikey", &cfg.anon_key);
    let bearer = if auth { Box::pin(access_token()).await.unwrap_or_else(|| cfg.anon_key.clone()) } else { cfg.anon_key.clone() };
    let _ = h.set("Authorization", &format!("Bearer {bearer}"));
    for (k, v) in headers {
        let _ = h.set(k, v);
    }
    match body {
        Some(Body::Json(v)) => {
            let _ = h.set("Content-Type", "application/json");
            init.set_body(&wasm_bindgen::JsValue::from_str(&v.to_string()));
        }
        Some(Body::Blob(b)) => init.set_body(&b),
        None => {}
    }
    init.set_headers(&h);
    let req = Request::new_with_str_and_init(&format!("{}{path}", cfg.url), &init).map_err(|e| Error::net(js::js_err(e)))?;
    let resp = js::await_promise(dom::window().fetch_with_request(&req)).await.map_err(|e| Error::net(js::js_err(e)))?;
    let resp: Response = resp.dyn_into().map_err(|_| Error::net("bad response".into()))?;
    let status = resp.status();
    let text = match resp.text() {
        Ok(p) => js::await_promise(p).await.ok().and_then(|t| t.as_string()).unwrap_or_default(),
        Err(_) => String::new(),
    };
    let v: Value = if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
    if !(200..300).contains(&status) {
        let message = ["msg", "message", "error_description", "error", "hint"]
            .iter()
            .find_map(|k| v.get(*k).and_then(|x| x.as_str()))
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {status}"));
        let code = v.get("code").or_else(|| v.get("error_code")).map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string())).unwrap_or_default();
        return Err(Error { status, code, message, network: false });
    }
    Ok((status, v))
}

pub enum Body {
    Json(Value),
    Blob(web_sys::Blob),
}

fn session_from(v: &Value) -> Option<Value> {
    let token = v.get("access_token")?.as_str()?;
    if token.is_empty() {
        return None;
    }
    let mut s = v.clone();
    if s.get("expires_at").and_then(|x| x.as_f64()).is_none() {
        let expires_in = s.get("expires_in").and_then(|x| x.as_f64()).unwrap_or(3600.0);
        s["expires_at"] = json!((dom::now() / 1000.0 + expires_in).floor());
    }
    Some(s)
}

/// `auth.getSession()`: the stored session, refreshed when (nearly) expired.
pub async fn session() -> Option<Value> {
    let s = SESSION.with(|c| c.borrow().clone())?;
    let exp = s.get("expires_at").and_then(|x| x.as_f64()).unwrap_or(0.0);
    if exp - dom::now() / 1000.0 > 60.0 {
        return Some(s);
    }
    let refresh = s.get("refresh_token").and_then(|x| x.as_str())?.to_string();
    match http("POST", "/auth/v1/token?grant_type=refresh_token", Some(Body::Json(json!({ "refresh_token": refresh }))), &[], false).await {
        Ok((_, v)) => {
            let s = session_from(&v);
            save_session(s.clone());
            s
        }
        Err(e) if !e.is_unreachable() => {
            save_session(None);
            None
        }
        // Offline: keep the old session (the server will reject it later if needed).
        Err(_) => Some(s),
    }
}

pub async fn access_token() -> Option<String> {
    session().await.and_then(|s| s["access_token"].as_str().map(str::to_string))
}

pub async fn user_id() -> Option<String> {
    session().await.and_then(|s| s["user"]["id"].as_str().map(str::to_string))
}

pub async fn sign_in_with_password(email: &str, password: &str) -> Result<Value> {
    let (_, v) = http("POST", "/auth/v1/token?grant_type=password", Some(Body::Json(json!({ "email": email, "password": password }))), &[], false).await?;
    let s = session_from(&v).ok_or_else(|| Error { status: 400, code: String::new(), message: "no session".into(), network: false })?;
    save_session(Some(s.clone()));
    Ok(s)
}

/// Returns the session (None when e-mail confirmation is still required).
pub async fn sign_up(email: &str, password: &str, display_name: &str) -> Result<(Option<Value>, Value)> {
    let (_, v) = http(
        "POST",
        "/auth/v1/signup",
        Some(Body::Json(json!({ "email": email, "password": password, "data": { "display_name": display_name } }))),
        &[],
        false,
    )
    .await?;
    let session = session_from(&v);
    let user = if session.is_some() { v["user"].clone() } else { v.clone() };
    if session.is_some() {
        save_session(session.clone());
    }
    Ok((session, user))
}

pub async fn get_user() -> Option<Value> {
    fetch_user().await.ok()
}

/// Oturumu sunucuya sorar (iptal edilmiş oturum burada hata verir).
pub async fn fetch_user() -> Result<Value> {
    http("GET", "/auth/v1/user", None, &[], true).await.map(|(_, v)| v)
}

/// Bu hesabın DİĞER oturumlarını kapatır.
pub async fn sign_out_others() -> bool {
    http("POST", "/auth/v1/logout?scope=others", None, &[], true).await.is_ok()
}

/// Oturumdaki kullanıcının parolasını değiştirir (giriş kodu yenileme).
pub async fn update_password(password: &str) -> Result<()> {
    http("PUT", "/auth/v1/user", Some(Body::Json(json!({ "password": password }))), &[], true).await.map(|_| ())
}

pub async fn sign_out() {
    if SESSION.with(|c| c.borrow().is_some()) {
        let _ = http("POST", "/auth/v1/logout?scope=local", None, &[], true).await;
    }
    save_session(None);
}

// --- PostgREST -------------------------------------------------------------

fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s).as_string().unwrap_or_default()
}

pub struct Query {
    table: String,
    params: Vec<String>,
}

pub fn from(table: &str) -> Query {
    Query { table: table.to_string(), params: Vec::new() }
}

impl Query {
    pub fn eq(mut self, col: &str, val: &str) -> Self {
        self.params.push(format!("{col}=eq.{}", enc(val)));
        self
    }
    pub fn gt(mut self, col: &str, val: &str) -> Self {
        self.params.push(format!("{col}=gt.{}", enc(val)));
        self
    }
    /// Yalnızca düz kimlikler için (virgül/parantez içermeyen değerler).
    pub fn is_in(mut self, col: &str, vals: &[String]) -> Self {
        self.params.push(format!("{col}=in.({})", enc(&vals.join(","))));
        self
    }
    pub fn order(mut self, col: &str, ascending: bool) -> Self {
        self.params.push(format!("order={col}.{}", if ascending { "asc" } else { "desc" }));
        self
    }
    pub fn limit(mut self, n: u32) -> Self {
        self.params.push(format!("limit={n}"));
        self
    }
    fn url(&self, extra: &[String]) -> String {
        let mut p = self.params.clone();
        p.extend_from_slice(extra);
        if p.is_empty() {
            format!("/rest/v1/{}", self.table)
        } else {
            format!("/rest/v1/{}?{}", self.table, p.join("&"))
        }
    }
    pub async fn select(self, cols: &str) -> Result<Value> {
        let url = self.url(&[format!("select={}", enc(cols))]);
        http("GET", &url, None, &[], true).await.map(|(_, v)| v)
    }
    /// Exactly one row; `code == "PGRST116"` when there is none.
    pub async fn single(self, cols: &str) -> Result<Value> {
        let url = self.url(&[format!("select={}", enc(cols))]);
        http("GET", &url, None, &[("Accept", "application/vnd.pgrst.object+json".into())], true).await.map(|(_, v)| v)
    }
    pub async fn insert(self, rows: Value) -> Result<()> {
        let url = self.url(&[]);
        http("POST", &url, Some(Body::Json(rows)), &[("Prefer", "return=minimal".into())], true).await.map(|_| ())
    }
    pub async fn upsert(self, row: Value, on_conflict: &str) -> Result<()> {
        let url = self.url(&[format!("on_conflict={}", enc(on_conflict))]);
        http("POST", &url, Some(Body::Json(row)), &[("Prefer", "resolution=merge-duplicates,return=minimal".into())], true).await.map(|_| ())
    }
    /// Süzgeçsiz silme yapılmaz.
    pub async fn delete(self) -> Result<()> {
        if self.params.is_empty() {
            return Err(Error { status: 400, code: String::new(), message: "delete needs a filter".into(), network: false });
        }
        let url = self.url(&[]);
        http("DELETE", &url, None, &[("Prefer", "return=minimal".into())], true).await.map(|_| ())
    }
    pub async fn update(self, patch: Value) -> Result<()> {
        let url = self.url(&[]);
        http("PATCH", &url, Some(Body::Json(patch)), &[("Prefer", "return=minimal".into())], true).await.map(|_| ())
    }
}

pub async fn rpc(func: &str, args: Value) -> Result<Value> {
    http("POST", &format!("/rest/v1/rpc/{func}"), Some(Body::Json(args)), &[], true).await.map(|(_, v)| v)
}

// --- Storage ---------------------------------------------------------------

pub async fn upload(bucket: &str, path: &str, blob: web_sys::Blob, content_type: &str, cache_secs: u32) -> Result<()> {
    let p: String = path.split('/').map(enc).collect::<Vec<_>>().join("/");
    http(
        "POST",
        &format!("/storage/v1/object/{bucket}/{p}"),
        Some(Body::Blob(blob)),
        &[("x-upsert", "true".into()), ("Content-Type", content_type.into()), ("cache-control", format!("max-age={cache_secs}"))],
        true,
    )
    .await
    .map(|_| ())
}

pub fn public_url(bucket: &str, path: &str) -> String {
    let base = cfg().map(|c| c.url).unwrap_or_default();
    let p: String = path.split('/').map(enc).collect::<Vec<_>>().join("/");
    format!("{base}/storage/v1/object/public/{bucket}/{p}")
}

pub fn base_url() -> String {
    cfg().map(|c| c.url).unwrap_or_default()
}
