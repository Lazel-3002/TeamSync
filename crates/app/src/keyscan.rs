//! Finds P-256 private keys in a Chromium IndexedDB (LevelDB) folder.
//!
//! 1.x kept the old per-device signing/ECDH identity as non-extractable
//! `CryptoKey`s in the database `ts-identity`; JavaScript cannot export them,
//! but Chromium stores them as plain PKCS#8 inside the record. Without them
//! old group memberships could no longer be signed for. The files are only
//! read; the UI picks the keys that belong to a record by their public point.

use std::collections::BTreeMap;
use std::path::Path;

const PREFIX: &[u8] = &[
    0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01,
    0x07, 0x04, 0x6d, 0x30, 0x6b, 0x02, 0x01, 0x01, 0x04, 0x20,
];
const MIDDLE: &[u8] = &[0xa1, 0x44, 0x03, 0x42, 0x00, 0x04];
const KEY_LEN: usize = 138;
const POINT_AT: usize = KEY_LEN - 65;

/// Public point (65 bytes) -> PKCS#8.
pub type Keys = BTreeMap<Vec<u8>, Vec<u8>>;

fn search(data: &[u8], keys: &mut Keys) {
    let mut at = 0;
    while let Some(i) = data[at..].windows(PREFIX.len()).position(|w| w == PREFIX) {
        let s = at + i;
        if let Some(k) = data.get(s..s + KEY_LEN) {
            if k[PREFIX.len() + 32..].starts_with(MIDDLE) {
                keys.insert(k[POINT_AT..].to_vec(), k.to_vec());
            }
        }
        at = s + 1;
    }
}

/// Write-ahead log: 32 KiB blocks of records, long ones split over blocks.
fn scan_log(data: &[u8], keys: &mut Keys) {
    let mut whole: Vec<u8> = Vec::new();
    for block in data.chunks(32 * 1024) {
        let mut at = 0;
        while let Some(h) = block.get(at..at + 7) {
            let len = u16::from_le_bytes([h[4], h[5]]) as usize;
            let kind = h[6];
            let Some(part) = block.get(at + 7..at + 7 + len) else { break };
            if !(1..=4).contains(&kind) {
                break;
            }
            if kind <= 2 {
                whole.clear();
            }
            whole.extend_from_slice(part);
            if kind == 1 || kind == 4 {
                search(&whole, keys);
                whole.clear();
            }
            at += 7 + len;
        }
    }
}

fn varint(data: &[u8], at: &mut usize) -> Option<usize> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *data.get(*at)?;
        *at += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return usize::try_from(v).ok();
        }
    }
    None
}

fn snappy(data: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    let total = varint(data, &mut at).filter(|n| *n <= 256 << 20)?;
    let mut out: Vec<u8> = Vec::with_capacity(total.min(1 << 20));
    let le = |at: usize, n: usize| data.get(at..at + n).map(|b| b.iter().rev().fold(0usize, |v, x| v << 8 | *x as usize));
    while at < data.len() {
        let tag = data[at] as usize;
        at += 1;
        let (len, offset) = match tag & 3 {
            0 => {
                let mut len = tag >> 2;
                if len >= 60 {
                    let n = len - 59;
                    len = le(at, n)?;
                    at += n;
                }
                out.extend_from_slice(data.get(at..at.checked_add(len + 1)?)?);
                at += len + 1;
                continue;
            }
            1 => {
                at += 1;
                (((tag >> 2) & 7) + 4, (tag >> 5) << 8 | le(at - 1, 1)?)
            }
            2 => {
                at += 2;
                ((tag >> 2) + 1, le(at - 2, 2)?)
            }
            _ => {
                at += 4;
                ((tag >> 2) + 1, le(at - 4, 4)?)
            }
        };
        let from = out.len().checked_sub(offset).filter(|_| offset != 0)?;
        for i in from..from + len {
            out.push(out[i]);
        }
        if out.len() > total {
            return None;
        }
    }
    (out.len() == total).then_some(out)
}

/// A block with its compression byte.
fn block(file: &[u8], offset: usize, size: usize) -> Option<Vec<u8>> {
    let end = offset.checked_add(size)?;
    let raw = file.get(offset..end)?;
    match file.get(end)? {
        0 => Some(raw.to_vec()),
        1 => snappy(raw),
        _ => None,
    }
}

/// Sorted table: footer -> index block -> data blocks.
fn scan_table(file: &[u8], keys: &mut Keys) -> Option<()> {
    let footer = file.get(file.len().checked_sub(48)?..)?;
    if footer[40..] != 0xdb47_7524_8b80_fb57u64.to_le_bytes() {
        return None;
    }
    let mut at = 0;
    for _ in 0..2 {
        varint(footer, &mut at)?;
    }
    let (offset, size) = (varint(footer, &mut at)?, varint(footer, &mut at)?);
    let index = block(file, offset, size)?;
    let restarts = u32::from_le_bytes(index.get(index.len().checked_sub(4)?..)?.try_into().ok()?) as usize;
    let end = index.len().checked_sub(restarts.checked_mul(4)?.checked_add(4)?)?;
    let mut at = 0;
    while at < end {
        varint(&index, &mut at)?;
        let (rest, len) = (varint(&index, &mut at)?, varint(&index, &mut at)?);
        at = at.checked_add(rest)?;
        let mut h = at;
        let (offset, size) = (varint(&index, &mut h)?, varint(&index, &mut h)?);
        at = at.checked_add(len)?;
        if let Some(b) = block(file, offset, size) {
            search(&b, keys);
        }
    }
    Some(())
}

pub fn scan_dir(dir: &Path) -> Keys {
    let mut keys = Keys::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "log" | "ldb" | "sst") {
            continue;
        }
        let Ok(data) = std::fs::read(&path) else { continue };
        if ext == "log" {
            scan_log(&data, &mut keys);
        } else {
            scan_table(&data, &mut keys);
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(fill: u8) -> Vec<u8> {
        let mut k = PREFIX.to_vec();
        k.extend([fill; 32]);
        k.extend(MIDDLE);
        k.extend([fill ^ 0xff; 64]);
        assert_eq!(k.len(), KEY_LEN);
        k
    }

    #[test]
    fn log_records_split_over_blocks() {
        // One record that crosses the 32 KiB boundary inside the key.
        let mut rec = vec![b'x'; 32 * 1024 - 7 - 50];
        rec.extend(key(7));
        let first = 32 * 1024 - 7;
        let mut file = vec![0, 0, 0, 0];
        file.extend((first as u16).to_le_bytes());
        file.push(2);
        file.extend(&rec[..first]);
        file.extend([0, 0, 0, 0]);
        file.extend(((rec.len() - first) as u16).to_le_bytes());
        file.push(4);
        file.extend(&rec[first..]);
        let mut keys = Keys::new();
        scan_log(&file, &mut keys);
        assert_eq!(keys.values().collect::<Vec<_>>(), [&key(7)]);
        assert_eq!(keys.keys().next().unwrap()[0], 4);
    }

    #[test]
    fn snappy_blocks() {
        // literal "abcd", copy of 8 bytes from offset 4, literal "!".
        assert_eq!(snappy(&[13, 3 << 2, b'a', b'b', b'c', b'd', (7 << 2) | 2, 4, 0, 0, b'!']).unwrap(), b"abcdabcdabcd!");
        assert_eq!(snappy(&[5, 0, b'a', (3 << 2) | 2, 9, 0]), None, "offset before the start");
        assert_eq!(snappy(&[200]), None);
    }

    #[test]
    fn tables() {
        let mut data = b"\x00\x01\x8a\x01k".to_vec();
        data.extend(key(3));
        data.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        let n = data.len();
        let mut file = data;
        file.extend([0, 0, 0, 0, 0]);
        let index_at = file.len();
        // shared 0, key "k", value = handle (offset 0, size n as varint)
        let handle = [0u8, (n as u8 & 0x7f) | 0x80, (n >> 7) as u8];
        let mut index = vec![0, 1, handle.len() as u8, b'k'];
        index.extend(handle);
        index.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        let size = index.len();
        file.extend(&index);
        file.extend([0, 0, 0, 0, 0]);
        let mut footer = vec![0, 0, (index_at as u8 & 0x7f) | 0x80, (index_at >> 7) as u8, size as u8];
        footer.resize(40, 0);
        footer.extend(0xdb47_7524_8b80_fb57u64.to_le_bytes());
        file.extend(footer);
        let mut keys = Keys::new();
        assert!(scan_table(&file, &mut keys).is_some());
        assert_eq!(keys.values().collect::<Vec<_>>(), [&key(3)]);
        assert!(scan_table(b"short", &mut keys).is_none());
    }
}
