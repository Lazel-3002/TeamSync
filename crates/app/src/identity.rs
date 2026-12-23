//! Device identity, device accounts and their keys.
//!
//! On first start a 256-bit random secret is created and stored encrypted
//! (`device-identity.bin`, hidden). The raw secret never leaves this process:
//! the UI only receives the one-way derived Supabase credentials.
//!
//! All files live in the base profile, encrypted like in 1.x (see secure.rs),
//! and are shared with `--new-instance` copies:
//!
//! * `device-identity.bin`   the secret (64 hex characters)
//! * `imported-accounts.bin` slot (>= 1000) -> `TS1-…` code
//! * `account-rotation.bin`  slot -> `{cur, pending}` (renewed login codes)
//! * `backup-keys.bin`       `<device id>:<slot>` -> message backup key (hex)
//! * `account-identity.bin`  friend id -> the account's signing/ECDH keys

use crate::paths::{self, Paths};
use crate::secure::{self, SecretFile};
use crate::store::{self, Loaded};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use teamsync_core::account::{self, Credentials, Rotation, IMPORTED_SLOT_BASE};

const IMPORTED: &str = "imported-accounts.bin";
const ROTATION: &str = "account-rotation.bin";
const BACKUP_KEYS: &str = "backup-keys.bin";
const IDENTITIES: &str = "account-identity.bin";

static SECRET: Mutex<Option<String>> = Mutex::new(None);

fn is_secret(text: &str) -> bool {
    let s = text.trim();
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn secret_file<'a>(dir: &'a std::path::Path, profile: &'a std::path::Path) -> SecretFile<'a> {
    SecretFile { path: dir.join("device-identity.bin"), profile, hidden: true, check: is_secret }
}

fn new_secret() -> String {
    hex::encode(secure::random_bytes::<32>())
}

/// The secret of the shared profile. A new one is only created when there is
/// none, or when it can no longer be decrypted — then the old file is kept as
/// `.bak-<time>`. `None`: the file exists but cannot be opened right now.
fn load_or_create(p: &Paths) -> Option<String> {
    let f = secret_file(&p.base, &p.base);
    let owner = p.owns_base();
    match f.load() {
        Loaded::Good(text) => {
            let s = text.trim().to_string();
            if owner {
                // Yedekten okunduysa ya da eski biçimdeyse ana dosya 1.x'in de okuyacağı biçimde yenilenir.
                if !f.main_is_current(&s) {
                    if let Err(e) = f.save(&s) {
                        eprintln!("device identity could not be restored: {e}");
                    }
                }
                f.ensure_backup(&s);
            }
            Some(s)
        }
        Loaded::Busy => {
            eprintln!("device identity is locked by another program; no new account is created");
            None
        }
        state if owner => {
            if state == Loaded::Broken {
                eprintln!("device identity could not be decrypted, a new one is created");
                store::quarantine(&f.path).ok()?;
            }
            let s = new_secret();
            if let Err(e) = f.save(&s) {
                eprintln!("could not store device identity: {e}");
                return None;
            }
            f.ensure_backup(&s);
            Some(s)
        }
        _ => {
            // Ayrı kopya (--new-instance) ortak dosyaya asla yazmaz: kendi klasöründe geçici kimlik.
            let own = secret_file(&p.user_data, &p.user_data);
            if let Loaded::Good(s) = own.load() {
                return Some(s.trim().to_string());
            }
            let s = new_secret();
            own.save(&s).ok()?;
            Some(s)
        }
    }
}

pub fn device_secret() -> Option<String> {
    let mut guard = SECRET.lock();
    if guard.is_none() {
        let p = paths::get();
        *guard = store::exclusive(&p.base, || load_or_create(p));
    }
    guard.clone()
}

pub fn device_id() -> Option<String> {
    Some(account::derive_device_id(&device_secret()?))
}

fn file(name: &str) -> SecretFile<'static> {
    secure::map_file(&paths::get().base, name)
}

/// Read-modify-write of one of the encrypted maps. `f` returns the result and
/// whether the map changed. `None`: the file could not be read or written.
fn edit<R>(name: &str, f: impl FnOnce(&mut Map<String, Value>) -> (R, bool)) -> Option<R> {
    store::exclusive(&paths::get().base, || {
        let file = file(name);
        let mut map = file.load_map()?;
        let (result, changed) = f(&mut map);
        if changed {
            if let Err(e) = file.save_map(&map) {
                eprintln!("{name} could not be written: {e}");
                return None;
            }
        }
        Some(result)
    })
}

/// Early 2.0 builds wrote bare DPAPI blobs, which 1.x cannot read.
pub fn upgrade_files() {
    let p = paths::get();
    if !p.owns_base() {
        return;
    }
    for name in [IMPORTED, ROTATION, BACKUP_KEYS, IDENTITIES] {
        store::exclusive(&p.base, || {
            let f = file(name);
            if std::fs::read(&f.path).is_ok_and(|b| !b.starts_with(b"v10")) {
                if let Some(text) = f.load().good() {
                    let _ = f.save(&text);
                }
            }
        });
    }
}

fn normalize_slot(slot: Option<i64>) -> u32 {
    match slot {
        Some(s) if s > 0 && s < u32::MAX as i64 => s as u32,
        _ => 0,
    }
}

fn imported(slot: u32) -> Option<account::AccountCode> {
    account::parse_account_code(file(IMPORTED).load_map()?.get(&slot.to_string())?.as_str()?)
}

fn rotation_of(slot: u32) -> Option<Rotation> {
    Some(Rotation::from_json(file(ROTATION).load_map()?.get(&slot.to_string())))
}

fn local_credentials(slot: u32) -> Option<Credentials> {
    let secret = device_secret()?;
    let r = rotation_of(slot)?;
    let mut c = account::credentials_for(&account::derive_device_id(&secret), slot, &account::rotated_password(&secret, slot, r.cur));
    c.pending_password = r.pending.map(|n| account::rotated_password(&secret, slot, n));
    Some(c)
}

pub fn credentials(slot: Option<i64>) -> Option<Credentials> {
    let s = normalize_slot(slot);
    if s >= IMPORTED_SLOT_BASE {
        let parsed = imported(s)?;
        let mut c = account::credentials_for(&parsed.device_id, parsed.slot, &parsed.password);
        c.slot = s;
        c.imported = true;
        return Some(c);
    }
    local_credentials(s)
}

/// The account's `TS1-` code.
fn ts1_code(slot: u32) -> Option<String> {
    if slot >= IMPORTED_SLOT_BASE {
        return imported(slot).map(|p| p.code);
    }
    account::format_account_code(&local_credentials(slot)?)
}

fn account_ref(slot: u32) -> Option<String> {
    if slot >= IMPORTED_SLOT_BASE {
        return imported(slot).map(|p| account::account_ref(&p.device_id, p.slot));
    }
    Some(account::account_ref(&device_id()?, slot))
}

/// The code shown in the settings: `TS2-` when the backup key is known.
pub fn account_code(slot: Option<i64>) -> Option<String> {
    let s = normalize_slot(slot);
    let code = ts1_code(s)?;
    let key = backup_key(s as i64, "get", None, false);
    Some(account::display_account_code(&code, key.as_deref()))
}

pub fn account_channel_key(slot: i64) -> Option<String> {
    let slot = u32::try_from(slot).ok()?;
    Some(account::account_channel_key(&ts1_code(slot)?))
}

/// Renewal of the login code: `begin` writes the next counter as pending and
/// returns its password, the UI changes the password on the server, then
/// `commit` (or `abort`). A crash in between cannot lock the user out: the
/// login tries the current password, then the pending one.
pub fn code_rotation(slot: i64, step: &str) -> Option<Value> {
    let slot = u32::try_from(slot).ok().filter(|s| *s < IMPORTED_SLOT_BASE)?;
    let secret = device_secret()?;
    let key = slot.to_string();
    edit(ROTATION, |map| {
        let r = Rotation::from_json(map.get(&key));
        match step {
            "begin" => {
                let next = r.begin();
                map.insert(key.clone(), next.to_json());
                let n = next.pending.unwrap_or(r.cur + 1);
                (Some(json!({ "password": account::rotated_password(&secret, slot, n) })), true)
            }
            "commit" => match r.pending {
                Some(n) => {
                    map.insert(key.clone(), Rotation { cur: n, pending: None }.to_json());
                    (Some(json!({ "ok": true })), true)
                }
                None => (Some(json!({ "ok": false })), false),
            },
            "abort" => {
                if r.pending.is_some() {
                    map.insert(key.clone(), Rotation { cur: r.cur, pending: None }.to_json());
                }
                (Some(json!({ "ok": true })), r.pending.is_some())
            }
            _ => (None, false),
        }
    })
    .flatten()
}

/// Key of the encrypted message backup. It never goes to the server.
pub fn backup_key(slot: i64, op: &str, value: Option<&str>, replace: bool) -> Option<String> {
    let name = account_ref(u32::try_from(slot).ok()?)?;
    let current = |map: &Map<String, Value>| map.get(&name).and_then(|v| v.as_str()).filter(|k| account::is_backup_key(k)).map(str::to_string);
    if op == "get" {
        return current(&file(BACKUP_KEYS).load_map()?);
    }
    let next = match op {
        "create" => hex::encode(secure::random_bytes::<32>()),
        "set" => value.filter(|v| account::is_backup_key(v))?.to_string(),
        _ => return None,
    };
    edit(BACKUP_KEYS, |map| match current(map) {
        Some(k) if op == "create" || !replace => (k, false),
        _ => {
            map.insert(name.clone(), json!(next));
            (next.clone(), true)
        }
    })
}

/// The account's end-to-end identity (friend id -> private and public keys).
pub fn account_identity(fid: &str, op: &str, value: &Value) -> Value {
    if !account::valid_fid(fid) {
        return Value::Null;
    }
    let current = |map: &Map<String, Value>| map.get(fid).filter(|v| account::valid_account_identity(v, fid)).cloned();
    match op {
        "get" => file(IDENTITIES).load_map().and_then(|m| current(&m)).unwrap_or(Value::Null),
        "set" => {
            let rec = account::valid_account_identity(value, fid).then(|| {
                let mut rec = json!({
                    "v": 1, "fid": fid, "sk": value["sk"], "dk": value["dk"], "ik": value["ik"], "ek": value["ek"], "at": store::now_ms(),
                });
                if value["mig"].is_object() {
                    rec["mig"] = json!({ "ik": value["mig"]["ik"], "sig": value["mig"]["sig"] });
                }
                rec
            });
            edit(IDENTITIES, |map| match (current(map), rec) {
                (Some(cur), _) => (cur, false),
                (None, None) => (Value::Null, false),
                (None, Some(rec)) => {
                    map.insert(fid.to_string(), rec.clone());
                    (rec, true)
                }
            })
            .unwrap_or(Value::Null)
        }
        "delete" => edit(IDENTITIES, |map| {
            let removed = map.remove(fid).is_some();
            (json!(true), removed)
        })
        .unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

pub fn import_account_code(code: &str) -> Value {
    let Some(parsed) = account::parse_account_code(code) else {
        return json!({ "ok": false, "error": "invalid" });
    };
    let Some(own) = device_id() else {
        return json!({ "ok": false, "error": "storage" });
    };
    if parsed.device_id == own {
        return json!({ "ok": true, "slot": parsed.slot, "local": true });
    }
    let slot = edit(IMPORTED, |map| {
        if let Some(k) = map.iter().find(|(_, v)| v.as_str() == Some(parsed.code.as_str())).and_then(|(k, _)| k.parse::<u32>().ok()) {
            return (k, false);
        }
        let mut slot = IMPORTED_SLOT_BASE;
        while map.contains_key(&slot.to_string()) {
            slot += 1;
        }
        map.insert(slot.to_string(), json!(parsed.code));
        (slot, true)
    });
    let Some(slot) = slot else {
        return json!({ "ok": false, "error": "storage" });
    };
    // TS2: the source device's backup key comes with the code.
    if let Some(k) = &parsed.backup_key {
        edit(BACKUP_KEYS, |map| {
            map.insert(account::account_ref(&parsed.device_id, parsed.slot), json!(k));
            ((), true)
        });
    }
    json!({ "ok": true, "slot": slot, "local": false, "backupKey": parsed.backup_key.is_some() })
}

pub fn forget_imported(slot: i64) -> bool {
    if slot < IMPORTED_SLOT_BASE as i64 {
        return false;
    }
    let removed = edit(IMPORTED, |map| {
        let old = map.remove(&slot.to_string());
        let changed = old.is_some();
        (old, changed)
    });
    let Some(Some(code)) = removed else { return false };
    // Bu cihazdan çıkarılan hesabın yedek anahtarı da burada kalmasın.
    if let Some(p) = code.as_str().and_then(account::parse_account_code) {
        edit(BACKUP_KEYS, |map| {
            let gone = map.remove(&account::account_ref(&p.device_id, p.slot)).is_some();
            ((), gone)
        });
    }
    true
}

pub fn device_info(app_version: &str) -> Option<Value> {
    use sysinfo::System;
    let id = device_id()?;
    let mut sys = System::new().ok();
    if let Some(s) = sys.as_mut() {
        s.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        s.refresh_memory();
    }
    let cpus = sys.as_ref().map(|s| s.cpus()).unwrap_or(&[]);
    let first_seen = std::fs::metadata(paths::get().base_file("device-identity.bin"))
        .ok()
        .and_then(|m| m.created().or_else(|_| m.modified()).ok())
        .map(iso8601);
    Some(json!({
        "deviceId": id,
        "deviceName": System::host_name().unwrap_or_default(),
        "osName": System::long_os_version().or_else(|_| System::name()).unwrap_or_else(|_| "Windows".into()),
        "osRelease": System::kernel_version().unwrap_or_default(),
        "arch": std::env::consts::ARCH,
        "cpu": cpus.first().map(|c| c.brand().split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default(),
        "cpuCores": cpus.len(),
        "ramGb": ((sys.as_ref().map(|s| s.total_memory()).unwrap_or(0) as f64 / 1024f64.powi(3)) * 10.0).round() / 10.0,
        "appVersion": app_version,
        "runtime": "rust",
        "firstSeen": first_seen,
    }))
}

/// RFC 3339 UTC timestamp without pulling in a date crate.
pub fn iso8601(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let ms = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;

    fn read(d: &TempDir, name: &str) -> Vec<u8> {
        std::fs::read(d.0.join(name)).unwrap()
    }

    #[test]
    fn identity_survives_damage() {
        let d = TempDir::new("identity");
        let p = Paths::for_test(&d.0, &d.0);
        let first = load_or_create(&p).unwrap();
        assert!(read(&d, "device-identity.bin").starts_with(b"v10"));
        assert_eq!(load_or_create(&p).as_deref(), Some(first.as_str()));
        // Local State lost: the main file cannot be decrypted, the backup can.
        std::fs::remove_file(d.0.join("Local State")).unwrap();
        assert_eq!(load_or_create(&p).as_deref(), Some(first.as_str()));
        std::fs::remove_file(crate::store::bak_path(&d.0.join("device-identity.bin"))).unwrap();
        assert_eq!(load_or_create(&p).as_deref(), Some(first.as_str()), "the main file was restored");
        // Garbage and no backup: the old file is renamed, never overwritten.
        std::fs::remove_file(crate::store::bak_path(&d.0.join("device-identity.bin"))).unwrap();
        crate::store::write_atomic(&d.0.join("device-identity.bin"), b"v10 written by somebody else, 28+ bytes", true).unwrap();
        let before = d.names().len();
        let second = load_or_create(&p).unwrap();
        assert_ne!(first, second);
        let kept: Vec<_> = d.names().into_iter().filter(|n| n.starts_with("device-identity.bin.bak-")).collect();
        assert!(kept.iter().any(|n| read(&d, n) == b"v10 written by somebody else, 28+ bytes"), "{kept:?} {before}");
    }

    #[test]
    fn second_copy_never_writes_the_shared_file() {
        let (base, own) = (TempDir::new("shared"), TempDir::new("copy"));
        let copy = Paths::for_test(&base.0, &own.0);
        // Nothing there yet: the copy uses a temporary identity of its own.
        let s = load_or_create(&copy).unwrap();
        assert!(base.names().is_empty(), "{:?}", base.names());
        assert_eq!(load_or_create(&copy).as_deref(), Some(s.as_str()));
        // Undecryptable: same, and the shared file stays as it is.
        std::fs::write(base.0.join("device-identity.bin"), b"v10 garbage garbage garbage garbage").unwrap();
        assert_eq!(load_or_create(&copy).as_deref(), Some(s.as_str()));
        assert_eq!(base.names(), ["device-identity.bin"]);
        assert_eq!(read(&base, "device-identity.bin"), b"v10 garbage garbage garbage garbage");
        // Readable: the copy uses the shared identity.
        let main = load_or_create(&Paths::for_test(&base.0, &base.0)).unwrap();
        assert_eq!(load_or_create(&copy), Some(main));
    }

    #[test]
    fn locked_file_creates_no_account() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = TempDir::new("locked");
        let p = Paths::for_test(&d.0, &d.0);
        let first = load_or_create(&p).unwrap();
        std::fs::remove_file(crate::store::bak_path(&d.0.join("device-identity.bin"))).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(d.0.join("device-identity.bin")).unwrap();
        assert_eq!(load_or_create(&p), None);
        drop(held);
        assert_eq!(load_or_create(&p), Some(first));
    }
}
