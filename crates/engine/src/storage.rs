//! Small, bounded per-game key/value storage. A commit replaces the older of
//! two generations, so an interrupted or corrupt write still leaves a reader.
//! Read a store once, manipulate it on the game thread and batch related changes.
//! Large read-only assets should continue to use the streaming asset API.
use crate::assets::fingerprint;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec::Vec};
use core::fmt;
#[cfg(feature = "std")]
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"RELAYKV1";
const MAX_KEYS: usize = 4096;
const MAX_KEY: usize = 128;
const HEADER: usize = 28;
pub const MAX_BUDGET: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    InvalidNamespace,
    InvalidKey,
    Quota,
    Corrupt,
    Stale,
    Io,
    Unavailable,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidNamespace => {
                "storage name must contain 1–48 ASCII letters, digits, '-' or '_'"
            }
            Self::InvalidKey => {
                "storage key must contain 1–128 UTF-8 bytes without control characters"
            }
            Self::Quota => "storage quota or entry limit exceeded",
            Self::Corrupt => "no valid storage generation",
            Self::Stale => "storage was changed by another writer, reopen it",
            Self::Io => "storage I/O failed",
            Self::Unavailable => "storage unavailable on this host",
        })
    }
}
impl core::error::Error for Error {}
type Result<T> = core::result::Result<T, Error>;
// A transaction clones keys and retains value references until they change.
type Map = BTreeMap<String, Arc<[u8]>>;
const MAX_FILE: usize = HEADER + MAX_BUDGET + 6 * MAX_KEYS;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stamp {
    generation: u64,
    digest: u64,
    used: usize,
}
enum Backend {
    Memory,
    #[cfg(feature = "std")]
    Directory(PathBuf),
    #[cfg(target_os = "none")]
    Sd(alloc::ffi::CString),
    #[cfg(all(feature = "host", target_family = "wasm"))]
    Web(alloc::ffi::CString),
}
pub struct Storage {
    backend: Backend,
    values: Map,
    stamp: Stamp,
    limit: usize,
    used: usize,
    recovered: bool,
}
pub struct Edit<'a> {
    values: &'a mut Map,
    limit: usize,
    used: usize,
}
fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > MAX_KEY || key.chars().any(char::is_control) {
        return Err(Error::InvalidKey);
    }
    Ok(())
}
impl Edit<'_> {
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.values.get(key).map(AsRef::as_ref)
    }
    pub fn put(&mut self, key: &str, value: &[u8]) -> Result<()> {
        validate_key(key)?;
        let used = if let Some(prev) = self.values.get(key) {
            self.used - prev.len()
        } else {
            if self.values.len() >= MAX_KEYS {
                return Err(Error::Quota);
            }
            self.used + key.len()
        };
        self.used = used
            .checked_add(value.len())
            .filter(|&n| n <= self.limit)
            .ok_or(Error::Quota)?;
        self.values.insert(key.into(), Arc::from(value));
        Ok(())
    }
    pub fn remove(&mut self, key: &str) -> bool {
        if let Some(v) = self.values.remove(key) {
            self.used -= key.len() + v.len();
            true
        } else {
            false
        }
    }
}

impl Storage {
    pub fn memory(limit: usize) -> Result<Self> {
        Self::open_backend(Backend::Memory, limit)
    }
    /// Opens an isolated namespace in the user's application data directory
    /// (sdmc:/switch/relay/ on libnx, or localStorage in a browser). The limit counts key and value bytes.
    pub fn open(namespace: &str, limit: usize) -> Result<Self> {
        if namespace.is_empty()
            || namespace.len() > 48
            || !namespace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::InvalidNamespace);
        }
        #[cfg(all(feature = "host", target_family = "wasm"))]
        {
            let name = alloc::ffi::CString::new(namespace).map_err(|_| Error::InvalidNamespace)?;
            Self::open_backend(Backend::Web(name), limit)
        }
        #[cfg(all(feature = "std", not(target_family = "wasm")))]
        {
            let data = if cfg!(target_os = "windows") {
                std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
            } else if cfg!(target_os = "macos") {
                std::env::home_dir().map(|d| d.join("Library/Application Support"))
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::home_dir().map(|d| d.join(".local/share")))
            };
            Self::directory(
                data.ok_or(Error::Unavailable)?
                    .join("Relay")
                    .join(namespace),
                limit,
            )
        }
        #[cfg(target_os = "none")]
        {
            Self::open_backend(
                Backend::Sd(
                    alloc::ffi::CString::new(namespace).map_err(|_| Error::InvalidNamespace)?,
                ),
                limit,
            )
        }
        #[cfg(not(any(
            all(feature = "std", not(target_family = "wasm")),
            all(feature = "host", target_family = "wasm"),
            target_os = "none"
        )))]
        {
            let _ = limit;
            Err(Error::Unavailable)
        }
    }
    #[cfg(feature = "std")]
    pub fn directory(root: impl AsRef<Path>, limit: usize) -> Result<Self> {
        Self::open_backend(Backend::Directory(root.as_ref().to_owned()), limit)
    }
    fn open_backend(backend: Backend, limit: usize) -> Result<Self> {
        if limit == 0 || limit > MAX_BUDGET {
            return Err(Error::Quota);
        }
        let (stamp, values, recovered) = backend.read_latest(limit)?;
        Ok(Self {
            backend,
            values,
            stamp,
            used: stamp.used,
            limit,
            recovered,
        })
    }
    pub fn generation(&self) -> u64 {
        self.stamp.generation
    }
    pub fn recovered(&self) -> bool {
        self.recovered
    }
    pub fn used_bytes(&self) -> usize {
        self.used
    }
    pub fn limit_bytes(&self) -> usize {
        self.limit
    }
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.values.get(key).map(AsRef::as_ref)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.values.keys().map(String::as_str)
    }
    pub fn put(&mut self, key: &str, value: &[u8]) -> Result<()> {
        self.transaction(|edit| edit.put(key, value))
    }
    pub fn remove(&mut self, key: &str) -> Result<bool> {
        self.transaction(|edit| Ok(edit.remove(key)))
    }
    /// Commit all changes together, or none if the closure or write fails.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Edit<'_>) -> Result<T>) -> Result<T> {
        let mut values = self.values.clone();
        let mut edit = Edit {
            values: &mut values,
            limit: self.limit,
            used: self.used,
        };
        let result = f(&mut edit)?;
        let used = edit.used;
        if !self.recovered && values == self.values {
            // A stale handle putting its old value cannot silently report success.
            if !matches!(self.backend, Backend::Memory) {
                self.backend.check_stamp(self.stamp)?;
            }
            return Ok(result);
        }
        let generation = self.stamp.generation.checked_add(1).ok_or(Error::Corrupt)?;
        self.stamp = self.backend.commit(self.stamp, generation, &values, used)?;
        self.values = values;
        self.used = used;
        self.recovered = false;
        Ok(result)
    }
}

fn encode(generation: u64, values: &Map, used: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(HEADER + 6 * values.len() + used);
    data.extend(MAGIC);
    data.extend(generation.to_le_bytes());
    data.extend((values.len() as u32).to_le_bytes());
    for (k, v) in values {
        data.extend((k.len() as u16).to_le_bytes());
        data.extend((v.len() as u32).to_le_bytes());
        data.extend(k.as_bytes());
        data.extend_from_slice(v);
    }
    data.extend(fingerprint(&data).to_le_bytes());
    data
}
fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (out, rest) = input.split_at_checked(n).ok_or(Error::Corrupt)?;
    *input = rest;
    Ok(out)
}
// Validate a generation without copying its values. Bank selection and stale
// writer checks must be independent of the caller's current quota.
fn scan(data: &[u8], bank: u32, mut output: Option<&mut Map>) -> Result<Stamp> {
    if data.len() < HEADER || !data.starts_with(MAGIC) {
        return Err(Error::Corrupt);
    }
    let (mut src, digest) = data.split_at(data.len() - 8);
    if fingerprint(src).to_le_bytes() != digest {
        return Err(Error::Corrupt);
    }
    src = &src[8..];
    let generation = u64::from_le_bytes(take(&mut src, 8)?.try_into().unwrap());
    let count = u32::from_le_bytes(take(&mut src, 4)?.try_into().unwrap()) as usize;
    if generation == 0 || generation % 2 != u64::from(bank) || count > MAX_KEYS {
        return Err(Error::Corrupt);
    }
    let mut used = 0;
    let mut previous = None;
    for _ in 0..count {
        let n = u16::from_le_bytes(take(&mut src, 2)?.try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(take(&mut src, 4)?.try_into().unwrap()) as usize;
        let k = core::str::from_utf8(take(&mut src, n)?).map_err(|_| Error::Corrupt)?;
        validate_key(k).map_err(|_| Error::Corrupt)?;
        let v = take(&mut src, size)?;
        used += n + size;
        // All RELAYKV1 writers serialize in strictly ascending key order.
        if used > MAX_BUDGET || previous.is_some_and(|name: &str| name >= k) {
            return Err(Error::Corrupt);
        }
        previous = Some(k);
        if let Some(values) = &mut output {
            values.insert(k.into(), Arc::from(v));
        }
    }
    if !src.is_empty() {
        return Err(Error::Corrupt);
    }
    Ok(Stamp {
        generation,
        digest: u64::from_le_bytes(digest.try_into().unwrap()),
        used,
    })
}

impl Backend {
    fn latest(&self) -> Result<(Stamp, bool)> {
        let mut latest = Stamp::default();
        let mut broken = false;
        // Release each encoded bank before looking at the next one.
        for bank in 0..=1 {
            let entry = self
                .read(bank)
                .and_then(|data| data.map(|b| scan(&b, bank, None)).transpose());
            match entry {
                Ok(Some(s)) if s.generation > latest.generation => latest = s,
                Ok(_) => (),
                Err(Error::Corrupt) => broken = true,
                Err(e) => return Err(e),
            }
        }
        if broken && latest.generation == 0 {
            return Err(Error::Corrupt);
        }
        Ok((latest, broken))
    }
    fn read_latest(&self, limit: usize) -> Result<(Stamp, Map, bool)> {
        let (stamp, broken) = self.latest()?;
        if stamp.used > limit {
            return Err(Error::Quota);
        }
        let mut values = Map::new();
        if stamp.generation != 0 {
            let bank = (stamp.generation % 2) as u32;
            let bytes = self.read(bank)?.ok_or(Error::Stale)?;
            if scan(&bytes, bank, Some(&mut values))? != stamp {
                return Err(Error::Stale);
            }
        }
        Ok((stamp, values, broken))
    }
    fn check_stamp(&self, old: Stamp) -> Result<()> {
        if self.latest()?.0 != old {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn read(&self, bank: u32) -> Result<Option<Vec<u8>>> {
        let _ = bank;
        match self {
            Self::Memory => Ok(None),
            #[cfg(feature = "std")]
            Self::Directory(dir) => {
                let file = match fs::File::open(dir.join(alloc::format!("data.{bank}"))) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(_) => return Err(Error::Io),
                };
                let len = file.metadata().map_err(|_| Error::Io)?.len();
                if len > MAX_FILE as u64 {
                    return Err(Error::Corrupt);
                }
                let mut bytes = alloc::vec![0;len as usize];
                let mut file = file;
                file.read_exact(&mut bytes).map_err(|_| Error::Io)?;
                if file.read(&mut [0]).map_err(|_| Error::Io)? != 0 {
                    return Err(Error::Stale);
                }
                Ok(Some(bytes))
            }
            #[cfg(all(feature = "host", target_family = "wasm"))]
            Self::Web(name) => {
                let size = crate::web::store_read(name, bank, &mut []);
                let size = usize::try_from(size).map_err(|_| Error::Io)?;
                if size == 0 {
                    return Ok(None);
                }
                if size > MAX_FILE {
                    return Err(Error::Corrupt);
                }
                let mut bytes = alloc::vec![0;size];
                if crate::web::store_read(name, bank, &mut bytes) != size as i32 {
                    return Err(Error::Io);
                }
                Ok(Some(bytes))
            }
            #[cfg(target_os = "none")]
            Self::Sd(name) => {
                // SAFETY: name is a validated C string. The first call queries the
                // size, then the C helper respects the exact output capacity.
                let size =
                    unsafe { engine_store_read(name.as_ptr(), bank, core::ptr::null_mut(), 0) };
                if size < 0 {
                    return Err(Error::Io);
                }
                if size == 0 {
                    return Ok(None);
                }
                if size as usize > MAX_FILE {
                    return Err(Error::Corrupt);
                }
                let mut bytes = alloc::vec![0;size as usize];
                if unsafe {
                    engine_store_read(name.as_ptr(), bank, bytes.as_mut_ptr(), size as u32)
                } != size
                {
                    return Err(Error::Io);
                }
                Ok(Some(bytes))
            }
        }
    }
    fn commit(&self, old: Stamp, generation: u64, values: &Map, used: usize) -> Result<Stamp> {
        if matches!(self, Self::Memory) {
            return Ok(Stamp {
                generation,
                used,
                digest: 0,
            });
        }
        #[cfg(feature = "std")]
        let _guard = if let Self::Directory(dir) = self {
            fs::create_dir_all(dir).map_err(|_| Error::Io)?;
            let lock = fs::File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("writer.lock"))
                .map_err(|_| Error::Io)?;
            lock.lock().map_err(|_| Error::Io)?;
            Some(lock)
        } else {
            None
        };
        // Check under the writer lock before allocating the output buffer.
        self.check_stamp(old)?;
        let bank = (generation % 2) as u32;
        let data = encode(generation, values, used);
        let digest = u64::from_le_bytes(data[data.len() - 8..].try_into().unwrap());
        let _ = bank;
        match self {
            Self::Memory => (),
            #[cfg(feature = "std")]
            Self::Directory(dir) => replace_file(&dir.join(alloc::format!("data.{bank}")), &data)
                .map_err(|_| Error::Io)?,
            #[cfg(all(feature = "host", target_family = "wasm"))]
            Self::Web(name) => {
                if crate::web::store_write(name, bank, &data) != 0 {
                    return Err(Error::Io);
                }
            }
            #[cfg(target_os = "none")]
            Self::Sd(name) => {
                // SAFETY: single game-thread SD writer, both buffers live through the call.
                if unsafe {
                    engine_store_write(name.as_ptr(), bank, data.as_ptr(), data.len() as u32)
                } != 0
                {
                    return Err(Error::Io);
                }
            }
        }
        Ok(Stamp {
            generation,
            digest,
            used,
        })
    }
}
#[cfg(target_os = "none")]
unsafe extern "C" {
    fn engine_store_read(
        name: *const core::ffi::c_char,
        bank: u32,
        data: *mut u8,
        capacity: u32,
    ) -> i32;
    fn engine_store_write(
        name: *const core::ffi::c_char,
        bank: u32,
        data: *const u8,
        count: u32,
    ) -> i32;
}

/// Atomic publication for SDK exports and explicit, user-selected JSON files.
#[cfg(feature = "std")]
pub fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use core::sync::atomic::{AtomicU64, Ordering};
    static ID: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    for _ in 0..64 {
        let tmp = dir.join(alloc::format!(
            ".relay-{}-{}.tmp",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        if tmp == path {
            continue;
        }
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)?;
            #[cfg(unix)]
            fs::File::open(dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        return result;
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transactional_boundaries_and_binary_keys() {
        let mut s = Storage::memory(16).unwrap();
        s.transaction(|t| {
            t.put("별", &[1, 0, 255])?;
            t.put("a", b"")
        })
        .unwrap();
        assert_eq!(s.get("별"), Some(&[1, 0, 255][..]));
        assert!(s.contains("a"));
        assert_eq!(s.used_bytes(), 7);
        assert_eq!(
            s.transaction(|t| {
                t.remove("a");
                t.put("x", &[0; 17])
            }),
            Err(Error::Quota)
        );
        assert!(s.contains("a"));
        assert_eq!(s.generation(), 1);
        assert_eq!(s.put("\0", b"x"), Err(Error::InvalidKey));
        assert!(s.remove("a").unwrap());
        assert!(!s.remove("a").unwrap());
        assert!(matches!(
            Storage::open("../bad", 64),
            Err(Error::InvalidNamespace)
        ));
    }
    #[test]
    fn bad_generation_and_truncation_are_rejected() {
        let values = Map::from([(String::from("name"), Arc::from(&b"value"[..]))]);
        let data = encode(3, &values, 9);
        for i in 0..data.len() {
            assert!(scan(&data[..i], 1, None).is_err());
        }
        assert!(scan(&data, 0, None).is_err());
        let mut decoded = Map::new();
        let stamp = scan(&data, 1, Some(&mut decoded)).unwrap();
        assert_eq!(stamp.used, 9);
        assert_eq!(decoded, values);
    }
    #[cfg(feature = "std")]
    #[test]
    fn disk_restart_recovery_and_stale_handles() {
        let root = std::env::temp_dir().join(alloc::format!(
            "relay-store-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let open = || Storage::directory(&root, 256).unwrap();
        let mut first = open();
        let mut stale = open();
        first.put("a/b", b"one").unwrap();
        assert_eq!(stale.put("x", b"other"), Err(Error::Stale));
        let mut no_op = open();
        first.put("a/b", b"two").unwrap();
        assert_eq!(no_op.put("a/b", b"one"), Err(Error::Stale));
        assert_eq!(open().get("a/b"), Some(&b"two"[..]));
        assert!(!root.join("a").exists());
        fs::write(root.join("data.0"), b"broken").unwrap();
        let mut old = open();
        assert!(old.recovered());
        assert_eq!(old.get("a/b"), Some(&b"one"[..]));
        old.put("a/b", b"fixed").unwrap();
        assert!(!open().recovered());
        fs::write(root.join("data.0"), b"bad").unwrap();
        fs::write(root.join("data.1"), b"bad").unwrap();
        assert!(matches!(
            Storage::directory(&root, 256),
            Err(Error::Corrupt)
        ));
        fs::remove_dir_all(&root).unwrap();
        let mut store = Storage::directory(&root, 64 * 1024).unwrap();
        store.put("large", &[7; 40_000]).unwrap();
        assert!(matches!(Storage::directory(&root, 1024), Err(Error::Quota)));
        assert!(store.remove("large").unwrap());
        let mut small = Storage::directory(&root, 1024).unwrap();
        assert_eq!((small.generation(), small.used_bytes()), (2, 0));
        small.put("ok", b"yes").unwrap();
        small.put("ok", b"new").unwrap();
        fs::File::create(root.join("data.0"))
            .unwrap()
            .set_len(MAX_FILE as u64 + 1)
            .unwrap();
        let recovered = open();
        assert!(recovered.recovered());
        assert_eq!(recovered.get("ok"), Some(b"yes".as_slice()));
        fs::remove_dir_all(root).unwrap();
    }
}
