//! Durable files of the base profile (accounts, keys, settings).
//!
//! * A write goes to a temporary file and is renamed over the target, so a
//!   crash or power cut never leaves half a file.
//! * The previous readable content is kept as `<name>.bak`; it is used when the
//!   main file is broken or gone.
//! * A file that cannot be decoded is never overwritten: it is moved to
//!   `<name>.bak-<unix ms>` first.
//! * Read-modify-write runs under a lock shared with other instances
//!   (`--new-instance` copies use the same account files).

use serde_json::Value;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Loaded<T> {
    /// Neither the file nor a usable backup exists.
    Missing,
    Good(T),
    /// The file is there but neither it nor its backup can be decoded.
    Broken,
    /// The file is there but could not be opened (another program holds it).
    Busy,
}

impl<T> Loaded<T> {
    pub fn good(self) -> Option<T> {
        match self {
            Loaded::Good(v) => Some(v),
            _ => None,
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn bak_path(path: &Path) -> PathBuf {
    with_suffix(path, ".bak")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Virus scanners and the search indexer hold files open for a moment.
fn retry<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut wait = 10;
    loop {
        match f() {
            Err(e) if wait <= 640 && !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidInput) => {
                std::thread::sleep(Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
}

/// Writes `data` next to `path` and renames it into place.
pub fn write_atomic(path: &Path, data: &[u8], hidden: bool) -> std::io::Result<()> {
    let tmp = with_suffix(path, &format!(".tmp-{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        // "firstSeen" of the device is the creation time of the identity file.
        #[cfg(windows)]
        if let Some(created) = std::fs::metadata(path).ok().and_then(|m| m.created().ok()) {
            use std::os::windows::fs::FileTimesExt;
            let _ = f.set_times(std::fs::FileTimes::new().set_created(created));
        }
        f.sync_all()?;
        drop(f);
        if hidden {
            set_hidden(&tmp, true);
        }
        retry(|| std::fs::rename(&tmp, path))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Moves an undecodable file out of the way (`<name>.bak-<time>`).
pub fn quarantine(path: &Path) -> std::io::Result<PathBuf> {
    let mut stamp = now_ms();
    let mut to = with_suffix(path, &format!(".bak-{stamp}"));
    while to.exists() {
        stamp += 1;
        to = with_suffix(path, &format!(".bak-{stamp}"));
    }
    retry(|| std::fs::rename(path, &to))?;
    eprintln!("unreadable file kept as {}", to.display());
    Ok(to)
}

/// Reads the file, or its `.bak` when the file is broken or missing.
pub fn load<T>(path: &Path, decode: impl Fn(&[u8]) -> Option<T>) -> Loaded<T> {
    let main = retry(|| std::fs::read(path));
    if let Ok(v) = &main {
        if let Some(t) = decode(v) {
            return Loaded::Good(t);
        }
    }
    if let Some(t) = std::fs::read(bak_path(path)).ok().and_then(|b| decode(&b)) {
        eprintln!("{} is broken or missing, using its backup", path.display());
        return Loaded::Good(t);
    }
    match main {
        Ok(_) => Loaded::Broken,
        Err(e) if e.kind() == ErrorKind::NotFound => Loaded::Missing,
        Err(e) => {
            eprintln!("{} could not be opened: {e}", path.display());
            Loaded::Busy
        }
    }
}

/// Replaces the file. The old content becomes `.bak` when it is readable
/// (`backup` may re-encode it), otherwise it is quarantined.
pub fn save(path: &Path, data: &[u8], hidden: bool, readable: impl Fn(&[u8]) -> bool, backup: impl Fn(Vec<u8>) -> Vec<u8>) -> std::io::Result<()> {
    match retry(|| std::fs::read(path)) {
        Ok(old) if old == data => return Ok(()),
        Ok(old) if readable(&old) => {
            let _ = write_atomic(&bak_path(path), &backup(old), hidden);
        }
        Ok(_) => {
            quarantine(path)?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    write_atomic(path, data, hidden)
}

fn parse(bytes: &[u8]) -> Option<Value> {
    // 1.x dosyalarında BOM yok; elle düzenlenmiş olabilir.
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).ok()
}

/// A plain JSON file whose root must satisfy `check`.
pub fn load_json(path: &Path, check: fn(&Value) -> bool) -> Loaded<Value> {
    load(path, |b| parse(b).filter(check))
}

pub fn save_json(path: &Path, text: &str, check: fn(&Value) -> bool) -> std::io::Result<()> {
    save(path, text.as_bytes(), false, |b| parse(b).is_some_and(|v| check(&v)), |b| b)
}

/// Runs `f` while no other thread or instance changes the shared files.
/// Do not nest.
pub fn exclusive<R>(base: &Path, f: impl FnOnce() -> R) -> R {
    static LOCAL: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _local = LOCAL.lock();
    let _file = lock_file(&base.join("teamsync.write.lock"));
    f()
}

/// Exclusive open, removed by Windows when it is closed (also after a crash).
/// Gives up after 2 s: a stuck instance must not block the account.
#[cfg(windows)]
fn lock_file(path: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let end = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match std::fs::OpenOptions::new().create(true).write(true).truncate(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(path) {
            Ok(f) => return Some(f),
            Err(_) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => {
                eprintln!("write lock not available: {e}");
                return None;
            }
        }
    }
}

#[cfg(not(windows))]
fn lock_file(_path: &Path) -> Option<std::fs::File> {
    None
}

#[cfg(windows)]
pub fn set_hidden(path: &Path, hidden: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if attrs == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let next = if hidden { attrs | FILE_ATTRIBUTE_HIDDEN.0 } else { attrs & !FILE_ATTRIBUTE_HIDDEN.0 };
        if next != attrs {
            let _ = SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(next));
        }
    }
}

#[cfg(not(windows))]
pub fn set_hidden(_path: &Path, _hidden: bool) {}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A fresh folder below the system temp folder, removed on drop.
    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("teamsync-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
        pub fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
            v.sort();
            v
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn json_backup_and_quarantine() {
        let d = TempDir::new("json");
        let f = d.0.join("accounts.json");
        assert_eq!(load_json(&f, Value::is_array), Loaded::Missing);
        save_json(&f, "[1]", Value::is_array).unwrap();
        save_json(&f, "[1,2]", Value::is_array).unwrap();
        assert_eq!(std::fs::read_to_string(bak_path(&f)).unwrap(), "[1]");
        assert_eq!(d.names(), ["accounts.json", "accounts.json.bak"], "no temporary file is left");
        // Truncated by a power cut: the backup is used, the broken file is kept.
        std::fs::write(&f, "[1,2,").unwrap();
        assert_eq!(load_json(&f, Value::is_array).good(), Some(serde_json::json!([1])));
        save_json(&f, "[1,3]", Value::is_array).unwrap();
        assert_eq!(load_json(&f, Value::is_array).good(), Some(serde_json::json!([1, 3])));
        let names = d.names();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().any(|n| n.starts_with("accounts.json.bak-")));
        assert_eq!(std::fs::read_to_string(bak_path(&f)).unwrap(), "[1]", "a good backup is not replaced by a broken file");
        // The main file is gone.
        std::fs::remove_file(&f).unwrap();
        assert_eq!(load_json(&f, Value::is_array).good(), Some(serde_json::json!([1])));
        // Both unreadable.
        std::fs::write(&f, "{}").unwrap();
        std::fs::write(bak_path(&f), "x").unwrap();
        assert_eq!(load_json(&f, Value::is_array), Loaded::Broken);
    }

    #[test]
    fn replaces_hidden_and_held_files() {
        let d = TempDir::new("hidden");
        let f = d.0.join("a.bin");
        write_atomic(&f, b"1", true).unwrap();
        write_atomic(&f, b"2", true).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"2");
        // Someone reads the file for a moment while it is replaced.
        let held = std::fs::File::open(&f).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(held);
        });
        write_atomic(&f, b"3", false).unwrap();
        t.join().unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"3");
    }

    #[test]
    fn lock_is_exclusive() {
        let d = TempDir::new("lock");
        let f = d.0.join("n.json");
        std::fs::write(&f, "0").unwrap();
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (base, f) = (d.0.clone(), f.clone());
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        exclusive(&base, || {
                            let n: u32 = std::fs::read_to_string(&f).unwrap().parse().unwrap();
                            std::fs::write(&f, (n + 1).to_string()).unwrap();
                        });
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "40");
        assert_eq!(d.names(), ["n.json"]);
        #[cfg(windows)]
        {
            let p = d.0.join("teamsync.write.lock");
            let held = lock_file(&p);
            assert!(held.is_some() && p.exists());
        }
    }
}
