//! Sunucusuz profil resimleri (js/profile-media.js).
//!
//! - Resim bu cihazda işlenir ve hesap başına `ts-pmedia-<friendId>`
//!   veritabanında SHA-256 özetiyle saklanır; sunucuya yalnızca kısa bir
//!   tanımlayıcı gider: `tsm:<sahip fid>:<sha256>:<bayt>`.
//! - Baytlar sahibinden kişisel MQTT konusuyla istenir (`req_pmedia` /
//!   `res_pmedia`, 45 000 baytlık parçalar) ve özetle doğrulanır.
//! - Eski Supabase "avatars" adresleri yalnızca OKUNUR.

use crate::i18n::{t, tv};
use crate::shell::profile;
use crate::{dom, idb, js, jsobj, state, storage, util};
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use teamsync_core::pmedia as core;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

pub use teamsync_core::pmedia::MediaRef;

const KB: usize = core::KB;
const MB: usize = core::MB;
const AVATAR_PX: u32 = 256;
const AVATAR_BYTES: usize = 60 * KB;
const BANNER_W: u32 = 1200;
const BANNER_H: u32 = 400;
const BANNER_BYTES: usize = 300 * KB;
const GIF_BYTES: usize = MB;
const INPUT_BYTES: usize = 20 * MB;
const CACHE_BYTES: f64 = (64 * MB) as f64;
const PACE_MS: i32 = 25;
const SERVE_FULL_EVERY: f64 = 3.0 * 60_000.0;
const SERVE_MAX_ACTIVE: u32 = 2;
const SERVE_MAX_QUEUE: usize = 8;
const FETCH_MAX_ACTIVE: u32 = 4;

#[derive(Clone, Debug)]
pub struct MediaError {
    /// "type" | "size" | "decode" | "sfw" | "store"
    pub code: String,
    /// Kullanıcıya gösterilecek metin.
    pub message: String,
}

fn err(code: &str) -> MediaError {
    let key = match code {
        "type" => "profile.mediaType",
        "gif" => "profile.mediaGifOnly",
        "decode" => "profile.mediaDecode",
        "sfw" => "toast.aiContentBlocked",
        _ => "profile.mediaStore",
    };
    MediaError { code: if code == "gif" { "type" } else { code }.into(), message: t(key) }
}

fn err_size(size: usize, limit: usize) -> MediaError {
    MediaError { code: "size".into(), message: tv("profile.mediaTooLarge", &[("size", &core::fmt_size(size)), ("limit", &core::fmt_size(limit))]) }
}

type Done = Box<dyn FnOnce(bool)>;

#[derive(Default)]
struct Load {
    result: Option<bool>,
    waiters: Vec<Done>,
}
type LoadRef = Rc<RefCell<Load>>;

struct Want {
    id: u32,
    fid: String,
    size: usize,
    n: usize,
    chunks: HashMap<usize, Vec<u8>>,
    finishing: bool,
    tries: u32,
    partials: u32,
    last_at: f64,
    timer: i32,
    resolvers: Vec<Done>,
    active: bool,
}

struct Job {
    key: String,
    to: String,
    hash: String,
    only: Option<Vec<usize>>,
}

#[derive(Default)]
struct Mem {
    urls: HashMap<String, String>,
    own_urls: HashSet<String>,
    /// Yeni tanımlayıcı → eski değer (yeni gelene dek eskisi görünsün).
    fallbacks: HashMap<String, String>,
    loading: HashMap<String, LoadRef>,
    wants: HashMap<String, Want>,
    active_fetches: u32,
    fetch_queue: VecDeque<String>,
    served: indexmap::IndexMap<String, (f64, u32)>,
    serving: u32,
    serve_queue: VecDeque<Job>,
    adopting: HashMap<String, String>,
    account_for: Option<String>,
    db: Option<(String, IdbDatabase)>,
}

thread_local! {
    static MEM: RefCell<Mem> = RefCell::new(Mem::default());
    static NEXT_ID: Cell<u32> = const { Cell::new(1) };
    static EVICT: dom::Timer = const { dom::Timer::new() };
    static FRIENDS: dom::Timer = const { dom::Timer::new() };
}

fn mem<R>(f: impl FnOnce(&mut Mem) -> R) -> R {
    MEM.with(|m| f(&mut m.borrow_mut()))
}

fn me() -> String {
    state::friend_id()
}

fn my_avatar() -> String {
    state::with(|s| s.my_avatar.clone()).unwrap_or_default()
}

// ------------------------------------------------------------ tanımlayıcılar

pub fn parse(v: &str) -> Option<MediaRef> {
    core::parse(v)
}
pub fn is_ref(v: &str) -> bool {
    core::parse(v).is_some()
}
pub fn is_legacy_url(v: &str) -> bool {
    core::is_legacy_url(v)
}
/// Saklanabilir değer: tanımlayıcı, eski kova adresi ya da yerel base64
/// avatar aynen; rastgele uzak adresler (IP sızdırma) boş metin.
pub fn safe_ref(v: &str) -> String {
    if is_ref(v) || is_legacy_url(v) || core::is_local_data_image(v) {
        v.to_string()
    } else {
        String::new()
    }
}

fn url_for(hash: &str, blob: &Blob) -> String {
    if let Some(u) = mem(|m| m.urls.get(hash).cloned()) {
        return u;
    }
    let u = util::object_url(blob);
    mem(|m| {
        m.urls.insert(hash.to_string(), u.clone());
        m.own_urls.insert(u.clone());
    });
    u
}

fn reset_memory() {
    let (urls, timers, waiters) = mem(|m| {
        m.own_urls.clear();
        m.loading.clear();
        m.fallbacks.clear();
        m.fetch_queue.clear();
        m.active_fetches = 0;
        let wants: Vec<Want> = m.wants.drain().map(|(_, w)| w).collect();
        let timers: Vec<i32> = wants.iter().map(|w| w.timer).collect();
        (m.urls.drain().map(|(_, u)| u).collect::<Vec<_>>(), timers, wants.into_iter().flat_map(|w| w.resolvers).collect::<Vec<_>>())
    });
    urls.iter().for_each(|u| util::revoke_url(u));
    timers.into_iter().for_each(dom::clear_timeout);
    waiters.into_iter().for_each(|f| f(false));
}

/// Çizim için adres (blob:/https:); içerik daha gelmediyse eski resim ya da
/// boş metin döner ve yükleme başlar. `state` ödünç alınmışken de çağrılabilir.
pub fn src(v: &str) -> String {
    let mut cur = v.to_string();
    // Eskiye dönüş zinciri: art arda değişen avatarlarda döngü kurulabilir.
    for _ in 0..6 {
        if cur.is_empty() {
            return cur;
        }
        let Some(r) = parse(&cur) else {
            let own = cur.starts_with("blob:") && mem(|m| m.own_urls.contains(&cur));
            return if own || is_legacy_url(&cur) || core::is_local_data_image(&cur) { cur } else { String::new() };
        };
        if let Some(u) = mem(|m| m.urls.get(&r.hash).cloned()) {
            return u;
        }
        ensure(&r, None);
        match mem(|m| m.fallbacks.get(&cur).cloned()) {
            Some(fb) if fb != cur => cur = fb,
            _ => return String::new(),
        }
    }
    String::new()
}

// ---------------------------------------------------------------- IndexedDB

async fn db() -> Result<IdbDatabase, JsValue> {
    let owner = me();
    if owner.is_empty() {
        return Err("no-account".into());
    }
    if let Some(d) = mem(|m| m.db.as_ref().filter(|(f, _)| *f == owner).map(|(_, d)| d.clone())) {
        return Ok(d);
    }
    let d = idb::open(&format!("ts-pmedia-{owner}"), 1, |db, _| {
        let p = IdbObjectStoreParameters::new();
        p.set_key_path(&"h".into());
        if let Ok(s) = db.create_object_store_with_optional_parameters("m", &p) {
            let _ = s.create_index_with_str("at", "at");
        }
    })
    .await?;
    mem(|m| m.db = Some((owner, d.clone())));
    Ok(d)
}

async fn idb_get(hash: &str) -> Result<JsValue, JsValue> {
    let s = db().await?.transaction_with_str("m")?.object_store("m")?;
    idb::req(&s.get(&hash.into())?).await
}

async fn idb_put(rec: &JsValue) -> Result<(), JsValue> {
    let tx = db().await?.transaction_with_str_and_mode("m", IdbTransactionMode::Readwrite)?;
    tx.object_store("m")?.put(rec)?;
    idb::done(&tx).await
}

fn blob_of(rec: &JsValue) -> Option<Blob> {
    js::get(rec, "blob").dyn_into::<Blob>().ok()
}

fn schedule_evict() {
    EVICT.with(|e| {
        e.set(1500, || {
            dom::spawn(async {
                let _ = evict().await;
            })
        })
    });
}

/// Önbellek sınırı: profilimde olmayan kayıtlar en eski kullanılandan silinir.
async fn evict() -> Result<(), JsValue> {
    let own = own_hashes();
    let all = idb::req(&db().await?.transaction_with_str("m")?.object_store("m")?.get_all()?).await?;
    let mut rows: Vec<(String, f64, f64)> = all
        .dyn_into::<js_sys::Array>()?
        .iter()
        .filter_map(|r| Some((js::get_str(&r, "h")?, js::get_f64(&r, "at").unwrap_or(0.0), js::get_f64(&r, "size").unwrap_or(0.0))))
        .filter(|(h, _, _)| !own.contains(h))
        .collect();
    let mut total: f64 = rows.iter().map(|r| r.2).sum();
    if total <= CACHE_BYTES {
        return Ok(());
    }
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    let tx = db().await?.transaction_with_str_and_mode("m", IdbTransactionMode::Readwrite)?;
    let s = tx.object_store("m")?;
    for (h, _, size) in rows {
        if total <= CACHE_BYTES {
            break;
        }
        s.delete(&h.as_str().into())?;
        total -= size;
        if let Some(u) = mem(|m| m.urls.remove(&h).inspect(|u| { m.own_urls.remove(u); })) {
            util::revoke_url(&u);
        }
    }
    idb::done(&tx).await
}

// ------------------------------------------------------------------ baytlar

fn sha_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn to_b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `atob` gibi: eksik dolguyu da kabul eder.
fn from_b64(s: &str) -> Option<Vec<u8>> {
    let cfg = GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true);
    GeneralPurpose::new(&base64::alphabet::STANDARD, cfg).decode(s).ok()
}

async fn blob_bytes(blob: &Blob) -> Option<Vec<u8>> {
    let buf = js::await_promise(blob.array_buffer()).await.ok()?;
    Some(js_sys::Uint8Array::new(&buf).to_vec())
}

struct Stored {
    reference: String,
}

/// Depoya alır. `own`: profilimde kullanılacak (önbellekten silinmez).
async fn ingest(bytes: &[u8], own: bool, owner: &str) -> Result<Stored, MediaError> {
    let mime = core::sniff(bytes);
    if mime.is_empty() {
        return Err(err("type"));
    }
    let h = sha_hex(bytes);
    let blob = util::bytes_to_blob(bytes, mime).ok_or_else(|| err("store"))?;
    let rec = jsobj! { "h" => h.as_str(), "blob" => blob.clone(), "mime" => mime, "size" => bytes.len() as f64, "at" => dom::now(), "from" => owner };
    if let Err(e) = idb_put(&rec).await {
        crate::warn!("[pmedia] yerel depoya yazılamadı {}", js::js_err(e));
        return Err(err("store"));
    }
    url_for(&h, &blob);
    if !own {
        schedule_evict();
    }
    Ok(Stored { reference: MediaRef { fid: owner.into(), hash: h, size: bytes.len() }.text() })
}

// ------------------------------------------------------------ resim işleme

struct Bitmap(JsValue);

impl Bitmap {
    fn size(&self) -> (f64, f64) {
        (js::get_f64(&self.0, "width").unwrap_or(0.0), js::get_f64(&self.0, "height").unwrap_or(0.0))
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        let _ = js::call(&self.0, "close", &[]);
    }
}

async fn decode(bytes: &[u8], mime: &str) -> Result<Bitmap, MediaError> {
    let blob = util::bytes_to_blob(bytes, mime).ok_or_else(|| err("decode"))?;
    let bmp = js::call_async(dom::window().as_ref(), "createImageBitmap", &[blob.into()]).await.map_err(|_| err("decode"))?;
    let bmp = Bitmap(bmp);
    let (w, h) = bmp.size();
    if w < 1.0 || h < 1.0 {
        return Err(err("decode"));
    }
    Ok(bmp)
}

async fn canvas_blob(canvas: &HtmlCanvasElement, mime: &str, q: f64) -> Option<Blob> {
    let (tx, rx) = crate::modals::futures_oneshot::<JsValue>();
    let cb = Closure::once_into_js(move |b: JsValue| tx(b));
    canvas.to_blob_with_type_and_encoder_options(cb.unchecked_ref(), mime, &JsValue::from_f64(q)).ok()?;
    rx.await?.dyn_into::<Blob>().ok()
}

async fn encode_canvas(canvas: &HtmlCanvasElement, max_bytes: usize) -> Result<Vec<u8>, MediaError> {
    let mut last = None;
    for q in [0.86, 0.78, 0.68, 0.56, 0.45, 0.35] {
        let mut blob = canvas_blob(canvas, "image/webp", q).await;
        if blob.as_ref().is_none_or(|b| b.type_() != "image/webp") {
            blob = canvas_blob(canvas, "image/jpeg", q).await;
        }
        let blob = blob.ok_or_else(|| err("decode"))?;
        let fits = blob.size() <= max_bytes as f64;
        last = Some(blob);
        if fits {
            break;
        }
    }
    let blob = last.ok_or_else(|| err("decode"))?;
    blob_bytes(&blob).await.ok_or_else(|| err("decode"))
}

/// Ortadan, hedef orana kırparak çizer.
fn draw_cover(bmp: &Bitmap, w: u32, h: u32) -> Option<HtmlCanvasElement> {
    let canvas: HtmlCanvasElement = dom::create("canvas").unchecked_into();
    canvas.set_width(w);
    canvas.set_height(h);
    let ctx: JsValue = canvas.get_context("2d").ok()??.into();
    let (bw, bh) = bmp.size();
    let target = w as f64 / h as f64;
    let (mut sw, mut sh) = (bw, bh);
    if sw / sh > target {
        sw = (sh * target).round();
    } else {
        sh = (sw / target).round();
    }
    let (sx, sy) = (((bw - sw) / 2.0).round(), ((bh - sh) / 2.0).round());
    js::set(&ctx, "imageSmoothingQuality", "high");
    let n = JsValue::from_f64;
    js::call(&ctx, "drawImage", &[bmp.0.clone(), n(sx), n(sy), n(sw), n(sh), n(0.0), n(0.0), n(w as f64), n(h as f64)]).ok()?;
    Some(canvas)
}

async fn static_avatar(bmp: &Bitmap) -> Result<Vec<u8>, MediaError> {
    let canvas = draw_cover(bmp, AVATAR_PX, AVATAR_PX).ok_or_else(|| err("decode"))?;
    encode_canvas(&canvas, AVATAR_BYTES).await
}

/// Yalnızca güvenli mod açıkken ve model yüklüyken denetler.
async fn sfw_check(bytes: &[u8]) -> Result<(), MediaError> {
    if !state::with(|s| s.sfw_mode) || crate::chat::image_model().is_none() {
        return Ok(());
    }
    let mime = Some(core::sniff(bytes)).filter(|m| !m.is_empty()).unwrap_or("image/webp");
    let url = format!("data:{mime};base64,{}", to_b64(bytes));
    if crate::chat::check_avatar(&url).await.is_none() {
        return Err(err("sfw"));
    }
    Ok(())
}

async fn read_input(file: &Blob, limit: usize) -> Result<Vec<u8>, MediaError> {
    if file.size() > limit as f64 {
        return Err(err_size(file.size() as usize, limit));
    }
    blob_bytes(file).await.ok_or_else(|| err("decode"))
}

/// Sabit avatar: ortadan kare kırpılır, 256 px WebP (en çok ~60 KB).
async fn process_avatar_bytes(raw: &[u8]) -> Result<Stored, MediaError> {
    let mime = core::sniff(raw);
    if mime.is_empty() {
        return Err(err("type"));
    }
    let bmp = decode(raw, mime).await?;
    let out = static_avatar(&bmp).await?;
    sfw_check(&out).await?;
    ingest(&out, true, &me()).await
}

/// Hareketli avatar: yalnızca GIF, en çok 1 MB, olduğu gibi. Döner:
/// (GIF tanımlayıcısı, ilk karenin tanımlayıcısı).
pub async fn process_anim_avatar(file: File) -> Result<(String, String), MediaError> {
    // Önce tür (yalnız ilk baytlar), sonra boyut: doğru hata gösterilsin.
    let head = file.slice_with_i32_and_i32(0, 12).map_err(|_| err("decode"))?;
    if core::sniff(&read_input(&head, INPUT_BYTES).await?) != "image/gif" {
        return Err(err("gif"));
    }
    let raw = read_input(&file, GIF_BYTES).await?;
    let bmp = decode(&raw, "image/gif").await?;
    let first = static_avatar(&bmp).await?;
    sfw_check(&first).await?;
    let anim = ingest(&raw, true, &me()).await?;
    let still = ingest(&first, true, &me()).await?;
    Ok((anim.reference, still.reference))
}

async fn process_banner_bytes(raw: &[u8], gif_limit: usize) -> Result<Stored, MediaError> {
    let mime = core::sniff(raw);
    if mime.is_empty() {
        return Err(err("type"));
    }
    if mime == "image/gif" && raw.len() > gif_limit {
        return Err(err_size(raw.len(), gif_limit));
    }
    let bmp = decode(raw, mime).await?;
    if mime == "image/gif" {
        sfw_check(raw).await?;
        return ingest(raw, true, &me()).await;
    }
    let w = (bmp.size().0 as u32).clamp(3, BANNER_W);
    let h = ((w as f64 / 3.0).round() as u32).clamp(1, BANNER_H);
    let canvas = draw_cover(&bmp, w, h).ok_or_else(|| err("decode"))?;
    let out = encode_canvas(&canvas, BANNER_BYTES).await?;
    sfw_check(&out).await?;
    ingest(&out, true, &me()).await
}

/// Arka plan: 3:1 kırpılmış en çok 1200×400 WebP; GIF olduğu gibi (≤ 1 MB).
pub async fn process_banner(file: File) -> Result<String, MediaError> {
    let raw = read_input(&file, INPUT_BYTES).await?;
    process_banner_bytes(&raw, GIF_BYTES).await.map(|s| s.reference)
}

// ------------------------------------------------------------ kendi profilim

fn own_hashes() -> HashSet<String> {
    let (p, fid) = (profile::mine(), me());
    [my_avatar(), p.avatar_ref, p.banner_url, p.avatar_anim_url].iter().filter_map(|v| parse(v)).filter(|r| r.fid == fid).map(|r| r.hash).collect()
}

/// Eski sürüm istemciler için gönderilecek eski avatar adresi.
pub fn legacy_avatar() -> Option<String> {
    let l = profile::mine().legacy.map(|l| l.av).unwrap_or_default();
    if is_legacy_url(&l) {
        return Some(l);
    }
    Some(my_avatar()).filter(|a| is_legacy_url(a))
}

/// `publishPresence` tabanına eklenen alanlar.
pub fn presence_fields() -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(l) = legacy_avatar() {
        out.insert("avatar".into(), json!(l));
    }
    let av = my_avatar();
    if is_ref(&av) {
        out.insert("avr".into(), json!(av));
    }
    out
}

/// `profiles.avatar` sütununa yazılabilecek TEK değer: eski kova adresi.
pub fn server_avatar() -> Option<String> {
    legacy_avatar()
}

/// Sunucuya yazılacak satırdan resim baytlarını temizler ("profiles" | "profile_ext").
pub fn server_safe(row: &Value, table: &str) -> Value {
    core::server_safe(row, table, &mut |path| crate::warn!("[pmedia] sunucuya yazılmadı (resim verisi/uzun değer): {path}"))
}

pub fn render_own_avatar_img() {
    let Some(img) = dom::by_id_as::<HtmlImageElement>("my-avatar-img") else { return };
    let u = src(&my_avatar());
    if u.is_empty() {
        dom::remove_attr(&img, "src");
    } else if dom::attr(&img, "src").as_deref() != Some(u.as_str()) {
        img.set_src(&u);
    }
    dom::set_display(&img, if u.is_empty() { "none" } else { "block" });
    dom::display_id("my-avatar-default", if u.is_empty() { "flex" } else { "none" });
}

/// `state` içindeki avatarı değiştirir (yayınlamaz, kaydetmez).
pub fn set_state_avatar(reference: &str) {
    let hash = util::avatar_hash(reference);
    state::with_mut(|s| {
        s.my_avatar = Some(reference.to_string());
        s.my_avatar_hash = hash;
    });
}

fn apply_own_avatar(reference: &str) {
    set_state_avatar(reference);
    // update_mine → save_profile + profile_ext + presence + ts:profile
    profile::update_mine(|p| {
        p.avatar_ref = reference.to_string();
        p.legacy.get_or_insert_with(Default::default).av.clear();
    });
    render_own_avatar_img();
    notify_all(&me());
}

pub async fn set_own_avatar_from_file(file: File) -> Result<(), MediaError> {
    let raw = read_input(&file, INPUT_BYTES).await?;
    let res = process_avatar_bytes(&raw).await?;
    apply_own_avatar(&res.reference);
    Ok(())
}

pub fn error_text(e: &MediaError) -> String {
    e.message.clone()
}

// ------------------------------------------------------------ ağ: istek

fn publish_to(fid: &str, payload: &Value) -> bool {
    if !core::valid_fid(fid) || !state::global_mqtt().is_some_and(|c| c.connected()) {
        return false;
    }
    state::publish_user_event(fid, payload, true);
    true
}

fn settle(hash: &str, load: &LoadRef, ok: bool) {
    let waiters = {
        let mut l = load.borrow_mut();
        l.result = Some(ok);
        std::mem::take(&mut l.waiters)
    };
    waiters.into_iter().for_each(|f| f(ok));
    if !ok {
        let (h, l2) = (hash.to_string(), load.clone());
        dom::set_timeout(1000, move || {
            mem(|m| {
                if m.loading.get(&h).is_some_and(|l| Rc::ptr_eq(l, &l2)) {
                    m.loading.remove(&h);
                }
            })
        });
    }
}

/// Önce yerel depo, yoksa sahibinden iste. `done` her zaman sonradan
/// (çağıranın `state` ödünçleri bittikten sonra) çağrılır.
fn ensure(r: &MediaRef, done: Option<Done>) {
    enum Next {
        Ready(bool),
        Joined,
        Start(LoadRef),
    }
    let mut done = done;
    let next = mem(|m| {
        if m.urls.contains_key(&r.hash) {
            return Next::Ready(true);
        }
        if let Some(l) = m.loading.get(&r.hash) {
            let mut l = l.borrow_mut();
            return match l.result {
                Some(v) => Next::Ready(v),
                None => {
                    l.waiters.extend(done.take());
                    Next::Joined
                }
            };
        }
        let l: LoadRef = Rc::new(RefCell::new(Load { result: None, waiters: done.take().into_iter().collect() }));
        m.loading.insert(r.hash.clone(), l.clone());
        Next::Start(l)
    });
    match next {
        Next::Joined => {}
        Next::Ready(v) => {
            if let Some(f) = done {
                dom::spawn(async move { f(v) });
            }
        }
        Next::Start(load) => {
            let r = r.clone();
            dom::spawn(async move {
                let ok = load_one(&r).await;
                settle(&r.hash, &load, ok);
            });
        }
    }
}

async fn load_one(r: &MediaRef) -> bool {
    let me = me();
    if me.is_empty() {
        return false;
    }
    if let Ok(rec) = idb_get(&r.hash).await {
        if let Some(blob) = blob_of(&rec) {
            url_for(&r.hash, &blob);
            if dom::now() - js::get_f64(&rec, "at").unwrap_or(0.0) > 3600.0 * 1000.0 {
                js::set(&rec, "at", dom::now());
                dom::spawn(async move {
                    let _ = idb_put(&rec).await;
                });
            }
            notify(&r.hash, &r.fid);
            return true;
        }
    }
    if r.fid == me && state::global_mqtt().is_none() {
        return false;
    }
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let fresh = mem(|m| {
        if let Some(w) = m.wants.get_mut(&r.hash) {
            w.resolvers.push(Box::new(tx));
            return false;
        }
        let id = NEXT_ID.with(|n| n.replace(n.get().wrapping_add(1)));
        m.wants.insert(
            r.hash.clone(),
            Want {
                id,
                fid: r.fid.clone(),
                size: r.size,
                n: core::chunk_count(r.size),
                chunks: HashMap::new(),
                finishing: false,
                tries: 0,
                partials: 0,
                last_at: 0.0,
                timer: 0,
                resolvers: vec![Box::new(tx)],
                active: false,
            },
        );
        true
    });
    if fresh {
        schedule(&r.hash);
    }
    rx.await.unwrap_or(false)
}

fn schedule(hash: &str) {
    let start = mem(|m| {
        if m.wants.get(hash).is_none_or(|w| w.active) {
            return false;
        }
        if m.active_fetches >= FETCH_MAX_ACTIVE {
            if !m.fetch_queue.iter().any(|h| h == hash) {
                m.fetch_queue.push_back(hash.to_string());
            }
            return false;
        }
        true
    });
    if start {
        start_fetch(hash);
    }
}

fn start_fetch(hash: &str) {
    let to = mem(|m| {
        let w = m.wants.get_mut(hash)?;
        w.active = true;
        w.tries += 1;
        w.last_at = dom::now();
        w.chunks.clear();
        w.partials = 0;
        m.active_fetches += 1;
        Some((w.fid.clone(), w.id))
    });
    let Some((fid, id)) = to else { return };
    if publish_to(&fid, &json!({ "type": "req_pmedia", "fromId": me(), "dv": state::my_id(), "h": hash })) {
        arm_timer(hash);
        return;
    }
    // Kişisel konu henüz bağlı değil: istek hiç gitmedi, deneme sayılmaz.
    mem(|m| {
        if let Some(w) = m.wants.get_mut(hash) {
            w.tries = w.tries.saturating_sub(1);
        }
    });
    finish_fetch(hash, None);
    retry_in(hash, id, 2000);
}

fn retry_in(hash: &str, id: u32, ms: i32) {
    let h = hash.to_string();
    let timer = dom::set_timeout(ms, move || {
        if mem(|m| m.wants.get(&h).is_some_and(|w| w.id == id && !w.active)) {
            schedule(&h);
        }
    });
    set_timer(hash, timer);
}

fn set_timer(hash: &str, timer: i32) {
    let old = mem(|m| m.wants.get_mut(hash).map(|w| std::mem::replace(&mut w.timer, timer)));
    dom::clear_timeout(old.unwrap_or(timer));
}

fn arm_timer(hash: &str) {
    let Some(some) = mem(|m| m.wants.get(hash).map(|w| !w.chunks.is_empty())) else { return };
    let h = hash.to_string();
    let timer = dom::set_timeout(if some { 8000 } else { 15_000 }, move || on_timeout(&h));
    set_timer(hash, timer);
}

/// `ok`: Some → sonuç belli, istek biter; None → istek beklemeye alınır.
fn finish_fetch(hash: &str, ok: Option<bool>) {
    let (timer, resolvers, next) = mem(|m| {
        let Some(w) = m.wants.get_mut(hash) else { return (0, Vec::new(), None) };
        let timer = std::mem::take(&mut w.timer);
        if std::mem::take(&mut w.active) {
            m.active_fetches = m.active_fetches.saturating_sub(1);
        }
        let resolvers = if ok.is_some() { m.wants.remove(hash).map(|w| w.resolvers).unwrap_or_default() } else { Vec::new() };
        (timer, resolvers, m.fetch_queue.pop_front())
    });
    dom::clear_timeout(timer);
    for f in resolvers {
        f(ok.unwrap_or(false));
    }
    if let Some(n) = next {
        schedule(&n);
    }
}

fn on_timeout(hash: &str) {
    // Bir kısmı geldiyse yalnızca eksik parçaları iste (en fazla 3 kez).
    let partial = mem(|m| {
        let w = m.wants.get_mut(hash)?;
        if w.chunks.is_empty() || w.partials >= 3 {
            return None;
        }
        w.partials += 1;
        let missing: Vec<usize> = (0..w.n).filter(|i| !w.chunks.contains_key(i)).take(64).collect();
        Some((w.fid.clone(), missing))
    });
    if let Some((fid, missing)) = partial {
        publish_to(&fid, &json!({ "type": "req_pmedia", "fromId": me(), "dv": state::my_id(), "h": hash, "m": missing }));
        arm_timer(hash);
        return;
    }
    // Sahibi çevrimdışı: artan aralıklarla yeniden dene (çevrimiçi olunca
    // hemen). Sekizinci denemeden sonra çözücü yeniden tetikleyebilir.
    finish_fetch(hash, None);
    let Some((id, tries)) = mem(|m| m.wants.get(hash).map(|w| (w.id, w.tries))) else { return };
    if tries >= 8 {
        mem(|m| m.loading.remove(hash));
        finish_fetch(hash, Some(false));
        return;
    }
    let wait = (30_000.0 * 2f64.powi(tries.saturating_sub(1) as i32)).min(5.0 * 60_000.0);
    retry_in(hash, id, wait as i32);
}

/// Arkadaş çevrimiçi göründü: onu bekleyen istekleri hemen dene.
pub fn on_peer_online(fid: &str) {
    let now = dom::now();
    let ready: Vec<(String, i32)> =
        mem(|m| m.wants.iter_mut().filter(|(_, w)| w.fid == fid && !w.active && now - w.last_at > 10_000.0).map(|(h, w)| (h.clone(), std::mem::take(&mut w.timer))).collect());
    for (h, timer) in ready {
        dom::clear_timeout(timer);
        schedule(&h);
    }
}

fn on_chunk(data: &Value) {
    let (h, from) = (util::json_str(data, "h").to_string(), util::json_str(data, "fromId"));
    if data["e"] == "gone" {
        if mem(|m| m.wants.get(&h).is_some_and(|w| w.fid == from)) {
            mem(|m| m.loading.remove(&h));
            finish_fetch(&h, Some(false));
        }
        return;
    }
    let complete = mem(|m| {
        let w = m.wants.get_mut(&h).filter(|w| w.fid == from && !w.finishing)?;
        let i = data["i"].as_u64()? as usize;
        if data["s"].as_u64() != Some(w.size as u64) || data["n"].as_u64() != Some(w.n as u64) || i >= w.n || w.chunks.contains_key(&i) {
            return None;
        }
        let d = data["d"].as_str().filter(|d| d.len() <= core::CHUNK.div_ceil(3) * 4 + 4)?;
        let bytes = from_b64(d).filter(|b| b.len() == core::chunk_len(w.size, i))?;
        w.chunks.insert(i, bytes);
        if !std::mem::replace(&mut w.active, true) {
            m.active_fetches += 1;
        }
        if w.chunks.len() < w.n {
            return Some(None);
        }
        w.finishing = true;
        let mut all = Vec::with_capacity(w.size);
        for i in 0..w.n {
            all.extend_from_slice(w.chunks.get(&i)?);
        }
        w.chunks.clear();
        Some(Some((all, std::mem::take(&mut w.timer), w.fid.clone())))
    });
    match complete {
        None => {}
        Some(None) => arm_timer(&h),
        Some(Some((all, timer, fid))) => {
            dom::clear_timeout(timer);
            dom::spawn(async move {
                let ok = if sha_hex(&all) == h && !core::sniff(&all).is_empty() {
                    ingest(&all, false, &fid).await.is_ok()
                } else {
                    crate::warn!("[pmedia] doğrulanamayan resim reddedildi {}", &h[..12]);
                    false
                };
                if !ok {
                    mem(|m| m.loading.remove(&h));
                }
                finish_fetch(&h, Some(ok));
                if ok {
                    notify(&h, &fid);
                }
            });
        }
    }
}

// ------------------------------------------------------------ ağ: sunma

fn shares_space(fid: &str) -> bool {
    let has = |members: &[Value]| members.iter().any(|m| m["fid"].as_str() == Some(fid));
    if crate::space::groups::list().iter().any(|g| has(&g.members)) {
        return true;
    }
    if crate::space::servers::list().iter().any(|s| crate::space::servers::with_state(&s.sid, |st| st.members.contains_key(fid)).unwrap_or(false)) {
        return true;
    }
    !state::with(|s| s.room.is_empty()) && state::peers().iter().any(|(_, p)| p.borrow().friend_id.as_deref() == Some(fid))
}

/// Kim isteyebilir: arkadaşlar (geçici kayıtlar dahil), ortak grup / sunucu
/// üyeleri, aynı odadakiler ve kendi öbür cihazlarım. Engellenenler asla.
fn may_fetch(fid: &str) -> bool {
    core::valid_fid(fid)
        && !crate::shell::friends::is_blocked(fid)
        && (fid == me() || state::with(|s| s.friends.contains_key(fid)) || shares_space(fid))
}

fn on_request(data: &Value) {
    let (to, h) = (util::json_str(data, "fromId").to_string(), util::json_str(data, "h").to_string());
    if !core::valid_fid(&to) || !core::valid_hash(&h) {
        return;
    }
    let dv = util::json_str(data, "dv");
    if to == me() && !dv.is_empty() && dv == state::my_id() {
        return; // kendi isteğim
    }
    if crate::shell::status::is_invisible() || !may_fetch(&to) {
        return;
    }
    if !own_hashes().contains(&h) {
        publish_to(&to, &json!({ "type": "res_pmedia", "fromId": me(), "h": h, "e": "gone" }));
        return;
    }
    let key = format!("{to}|{h}");
    let now = dom::now();
    let queued = mem(|m| {
        let rec = m.served.get(&key).copied();
        let only = match data["m"].as_array().filter(|a| !a.is_empty()) {
            // Eksik parça isteği: son tam gönderimden sonra en fazla 3 kez.
            Some(list) => {
                let (at, partials) = rec.filter(|(at, p)| now - at <= SERVE_FULL_EVERY && *p < 3)?;
                m.served.insert(key.clone(), (at, partials + 1));
                Some(list.iter().filter_map(|i| i.as_u64()).filter(|i| *i < 1000).map(|i| i as usize).take(64).collect::<Vec<_>>())
            }
            None => {
                if rec.is_some_and(|(at, _)| now - at < SERVE_FULL_EVERY) {
                    return None;
                }
                m.served.insert(key.clone(), (now, 0));
                if m.served.len() > 500 {
                    m.served.shift_remove_index(0);
                }
                None
            }
        };
        if only.is_none() && m.serve_queue.iter().any(|j| j.key == key && j.only.is_none()) || m.serve_queue.len() >= SERVE_MAX_QUEUE {
            return None;
        }
        m.serve_queue.push_back(Job { key, to, hash: h, only });
        Some(())
    });
    if queued.is_some() {
        pump_serve();
    }
}

fn pump_serve() {
    while let Some(job) = mem(|m| {
        if m.serving >= SERVE_MAX_ACTIVE {
            return None;
        }
        let j = m.serve_queue.pop_front()?;
        m.serving += 1;
        Some(j)
    }) {
        dom::spawn(async move {
            send_media(job).await;
            mem(|m| m.serving = m.serving.saturating_sub(1));
            pump_serve();
        });
    }
}

async fn send_media(job: Job) {
    let Some(blob) = idb_get(&job.hash).await.ok().as_ref().and_then(blob_of) else { return };
    let Some(bytes) = blob_bytes(&blob).await else { return };
    let n = core::chunk_count(bytes.len());
    for i in job.only.unwrap_or_else(|| (0..n).collect()) {
        let Some(part) = bytes.get(i * core::CHUNK..bytes.len().min((i + 1) * core::CHUNK)).filter(|p| !p.is_empty()) else { continue };
        if !publish_to(&job.to, &json!({ "type": "res_pmedia", "fromId": me(), "h": job.hash, "s": bytes.len(), "n": n, "i": i, "d": to_b64(part) })) {
            return;
        }
        dom::sleep(PACE_MS).await;
    }
}

pub fn on_event(data: &Value) {
    match data["type"].as_str() {
        Some("req_pmedia") => on_request(data),
        Some("res_pmedia") if core::valid_hash(util::json_str(data, "h")) && core::valid_fid(util::json_str(data, "fromId")) => on_chunk(data),
        _ => {}
    }
}

// ------------------------------------------------------------ canlı güncelleme

fn notify(hash: &str, fid: &str) {
    if let Some(u) = mem(|m| m.urls.get(hash).cloned()) {
        // avatar_html çözülemeyen tanımlayıcıyı [data-tsm] ile işaretler.
        for el in dom::qsa(&format!("[data-tsm=\"{hash}\"]")) {
            let Some(ini) = dom::qs_in(&el, ".ts-av-initial") else { continue };
            let img: HtmlImageElement = dom::create("img").unchecked_into();
            img.set_class_name("ts-av-img");
            img.set_alt("");
            img.set_draggable(false);
            img.set_src(&u);
            let _ = ini.replace_with_with_node_1(&img);
            dom::remove_attr(&el, "data-tsm");
        }
    }
    dom::dispatch_custom(dom::document().as_ref(), "ts:profile-media", &jsobj! { "h" => hash, "fid" => fid });
    notify_all(fid);
}

fn notify_all(fid: &str) {
    if !fid.is_empty() {
        if fid == me() {
            render_own_avatar_img();
        }
        dom::dispatch_custom(dom::document().as_ref(), "ts:profile", &jsobj! { "fid" => fid });
    }
    FRIENDS.with(|f| f.set(120, crate::friends::render_friends));
}

/// Arkadaşın yeni avatar tanımlayıcısı: baytlar gelene dek eski resim kalır.
pub fn adopt_friend_avatar(fid: &str, reference: &str) {
    let Some(r) = parse(reference) else { return };
    let Some(old) = state::with(|s| s.friends.get(fid).map(|f| f.avatar.clone().unwrap_or_default())) else { return };
    if old == reference || mem(|m| m.adopting.get(fid).is_some_and(|a| a == reference)) {
        return;
    }
    mem(|m| {
        m.adopting.insert(fid.to_string(), reference.to_string());
        if !old.is_empty() {
            m.fallbacks.insert(reference.to_string(), old);
        }
    });
    let (fid, reference) = (fid.to_string(), reference.to_string());
    ensure(
        &r,
        Some(Box::new(move |ok| {
            let current = mem(|m| {
                let same = m.adopting.get(&fid).is_some_and(|a| *a == reference);
                if same {
                    m.adopting.remove(&fid);
                }
                same
            });
            if !current || !ok {
                return;
            }
            let known = state::with_mut(|s| s.friends.get_mut(&fid).map(|f| f.avatar = Some(reference))).is_some();
            if known {
                crate::accounts::save_profile();
                notify_all(&fid);
            }
        })),
    );
}

// ------------------------------------------------ hesap açılışı ve taşıma

pub fn on_account() {
    let fid = me();
    if fid.is_empty() || mem(|m| m.account_for.as_deref() == Some(fid.as_str())) {
        return;
    }
    mem(|m| {
        m.account_for = Some(fid.clone());
        m.adopting.clear();
    });
    reset_memory();
    let p = profile::mine();
    if parse(&p.avatar_ref).is_some_and(|r| r.fid == fid) {
        state::with_mut(|s| s.my_avatar = Some(p.avatar_ref.clone()));
    }
    render_own_avatar_img();
    for v in [my_avatar(), p.banner_url, p.avatar_anim_url] {
        if let Some(r) = parse(&v) {
            ensure(&r, None);
        }
    }
    dom::set_timeout(1500, move || dom::spawn(migrate(fid)));
}

async fn fetch_legacy(url: &str) -> Result<Vec<u8>, String> {
    let opts = jsobj! { "cache" => "no-store", "credentials" => "omit" };
    let res = js::call_async(dom::window().as_ref(), "fetch", &[url.into(), opts]).await.map_err(js::js_err)?;
    if js::get_bool(&res, "ok") != Some(true) {
        return Err(format!("http {}", js::get_f64(&res, "status").unwrap_or(0.0)));
    }
    let buf = js::call_async(&res, "arrayBuffer", &[]).await.map_err(js::js_err)?;
    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
    if bytes.len() > 4 * MB {
        return Err("too-large".into());
    }
    Ok(bytes)
}

/// Eski kova resimlerimi bir kez indirip yerel depoya alır.
async fn migrate(fid: String) {
    if fid != me() || crate::bridge::get_env().await.e2e_offline {
        return;
    }
    let done_key = format!("teamsync_pmedia_migrated::{fid}");
    let state0 = storage::get_value(&done_key);
    let tries = state0["tries"].as_u64().unwrap_or(0);
    if state0["done"] == json!(true) || tries >= 5 {
        return;
    }
    let p = profile::mine();
    let mut legacy = p.legacy.clone().unwrap_or_default();
    let (mut avatar, mut anim, mut banner) = (None, None, None);
    let mut failed = false;
    let mut fail = |what: &str, e: String| {
        failed = true;
        crate::warn!("[pmedia] eski {what} alınamadı: {e}");
    };
    let text = |e: MediaError| e.code;

    let old = my_avatar();
    if is_legacy_url(&old) || core::is_local_data_image(&old) {
        let bytes = if is_legacy_url(&old) { fetch_legacy(&old).await } else { old.split_once(',').and_then(|(_, b)| from_b64(b)).ok_or_else(|| "base64".to_string()) };
        let res = match bytes {
            Ok(b) => process_avatar_bytes(&b).await.map_err(text),
            Err(e) => Err(e),
        };
        match res {
            Ok(r) => {
                if is_legacy_url(&old) {
                    legacy.av = old;
                }
                avatar = Some(r.reference);
            }
            Err(e) => fail("avatar", e),
        }
    }
    if is_legacy_url(&p.avatar_anim_url) {
        let res = match fetch_legacy(&p.avatar_anim_url).await {
            Ok(b) if core::sniff(&b) == "image/gif" && b.len() <= core::ITEM_BYTES => ingest(&b, true, &fid).await.map_err(text),
            Ok(_) => Err("bad-gif".into()),
            Err(e) => Err(e),
        };
        match res {
            Ok(r) => {
                legacy.an = p.avatar_anim_url.clone();
                anim = Some(r.reference);
            }
            Err(e) => fail("GIF", e),
        }
    }
    if is_legacy_url(&p.banner_url) {
        let res = match fetch_legacy(&p.banner_url).await {
            Ok(b) => process_banner_bytes(&b, core::ITEM_BYTES).await.map_err(text),
            Err(e) => Err(e),
        };
        match res {
            Ok(r) => {
                legacy.bn = p.banner_url.clone();
                banner = Some(r.reference);
            }
            Err(e) => fail("arka plan", e),
        }
    }
    if fid != me() {
        return;
    }
    if avatar.is_some() || anim.is_some() || banner.is_some() {
        if let Some(a) = &avatar {
            set_state_avatar(a);
        }
        profile::update_mine(move |cur| {
            if let Some(a) = avatar {
                cur.avatar_ref = a;
            }
            if let Some(a) = anim {
                cur.avatar_anim_url = a;
            }
            if let Some(b) = banner {
                cur.banner_url = b;
            }
            cur.legacy = Some(legacy);
        });
        render_own_avatar_img();
        notify_all(&fid);
    }
    storage::set_json(&done_key, &if failed { json!({ "tries": tries + 1 }) } else { json!({ "done": true }) });
}
