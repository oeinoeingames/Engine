//! Versioned pack, shared by desktop and Switch. All offsets are little endian.
//! Directory entries are sorted by (stable id, mip/LOD) and payloads align to 8.
use alloc::vec::Vec;

const MAGIC: &[u8; 8] = b"RELAYPK1";
const HEADER: usize = 16;
const ENTRY: usize = 48;
pub const MAX_ENTRIES: usize = 65536;
pub type AssetId = u64;
pub fn id(name: &str) -> AssetId {
    fingerprint(name.as_bytes())
}
pub fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(14695981039346656037u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(1099511628211)
    })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Data = 0,
    Texture = 1,
    Music = 2,
    Mesh = 3,
    Json = 4,
    /// A texture stored as lossless WebP. `width` and `height` are the decoded size.
    TextureWebp = 5,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub id: AssetId,
    pub kind: Kind,
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub offset: usize,
    pub size: usize,
    pub checksum: u64,
}
impl Entry {
    pub fn is_texture(&self) -> bool {
        matches!(self.kind, Kind::Texture | Kind::TextureWebp)
    }
    /// Bytes the asset occupies once loaded. Textures are RGBA8 in memory.
    pub fn loaded_size(&self) -> usize {
        if self.is_texture() {
            self.width as usize * self.height as usize * 4
        } else {
            self.size
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackError {
    Version,
    Size,
    Duplicate,
    Order,
    UnknownKind,
    Layout,
    Checksum(AssetId),
    Io,
}

pub struct Asset<'a> {
    pub id: AssetId,
    pub kind: Kind,
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub bytes: &'a [u8],
}
impl Asset<'_> {
    pub fn data<'a>(name: &str, kind: Kind, bytes: &'a [u8]) -> Asset<'a> {
        Asset {
            id: id(name),
            kind,
            level: 0,
            width: 0,
            height: 0,
            bytes,
        }
    }
}
fn align(n: usize) -> Result<usize, PackError> {
    n.checked_add(7).map(|v| v & !7).ok_or(PackError::Size)
}
pub fn encode(items: &mut [Asset<'_>]) -> Result<Vec<u8>, PackError> {
    if items.len() > MAX_ENTRIES {
        return Err(PackError::Size);
    }
    items.sort_unstable_by_key(|item| (item.id, item.level));
    if items
        .windows(2)
        .any(|w| (w[0].id, w[0].level) == (w[1].id, w[1].level))
    {
        return Err(PackError::Duplicate);
    }
    let header = HEADER + ENTRY * items.len();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(items.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(ENTRY as u32).to_le_bytes());
    let mut pos = header;
    for a in items.iter() {
        bytes.extend_from_slice(&a.id.to_le_bytes());
        for v in [a.kind as u32, a.level, a.width, a.height] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [pos as u64, a.bytes.len() as u64, fingerprint(a.bytes)] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        pos = align(pos.checked_add(a.bytes.len()).ok_or(PackError::Size)?)?;
    }
    bytes
        .try_reserve_exact(pos - header)
        .map_err(|_| PackError::Size)?;
    for a in items {
        bytes.extend_from_slice(a.bytes);
        bytes.resize(align(bytes.len())?, 0);
    }
    Pack::open(&bytes)?;
    Ok(bytes)
}
fn u32_at(buf: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(buf[i..i + 4].try_into().unwrap())
}
fn u64_at(buf: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(buf[i..i + 8].try_into().unwrap())
}
#[derive(Debug)]
pub struct Directory {
    entries: Vec<Entry>,
}
impl Directory {
    pub fn header_size(header: &[u8]) -> Result<usize, PackError> {
        if header.len() < HEADER || &header[..8] != MAGIC || u32_at(header, 12) != ENTRY as u32 {
            return Err(PackError::Version);
        }
        let count = u32_at(header, 8) as usize;
        if count > MAX_ENTRIES {
            return Err(PackError::Size);
        }
        Ok(HEADER + count * ENTRY)
    }
    pub fn parse(header: &[u8], total: usize) -> Result<Self, PackError> {
        let n = Self::header_size(header)?;
        if header.len() < n || total < n {
            return Err(PackError::Size);
        }
        let mut pos = n;
        let mut entries = Vec::with_capacity((n - HEADER) / ENTRY);
        let mut prev = None;
        for record in header[HEADER..n].as_chunks::<ENTRY>().0 {
            let kind = match u32_at(record, 8) {
                0 => Kind::Data,
                1 => Kind::Texture,
                2 => Kind::Music,
                3 => Kind::Mesh,
                4 => Kind::Json,
                5 => Kind::TextureWebp,
                _ => return Err(PackError::UnknownKind),
            };
            let e = Entry {
                id: u64_at(record, 0),
                kind,
                level: u32_at(record, 12),
                width: u32_at(record, 16),
                height: u32_at(record, 20),
                offset: u64_at(record, 24).try_into().map_err(|_| PackError::Size)?,
                size: u64_at(record, 32).try_into().map_err(|_| PackError::Size)?,
                checksum: u64_at(record, 40),
            };
            let key = (e.id, e.level);
            if prev.is_some_and(|p| p >= key) {
                return Err(PackError::Order);
            }
            prev = Some(key);
            if e.offset != pos {
                return Err(PackError::Layout);
            }
            pos = align(pos.checked_add(e.size).ok_or(PackError::Size)?)?;
            if pos > total {
                return Err(PackError::Size);
            }
            if e.is_texture()
                && (e.width == 0
                    || e.height == 0
                    || e.width > 16384
                    || e.height > 16384
                    || e.size == 0
                    || (kind == Kind::Texture && e.loaded_size() != e.size))
            {
                return Err(PackError::Layout);
            }
            if kind == Kind::Music && (e.size == 0 || !e.size.is_multiple_of(8)) {
                return Err(PackError::Layout);
            }
            entries.push(e);
        }
        if pos != total {
            return Err(PackError::Size);
        }
        Ok(Self { entries })
    }
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn lookup(&self, id: AssetId, level: u32) -> Option<Entry> {
        let i = self
            .entries
            .binary_search_by_key(&(id, level), |e| (e.id, e.level))
            .ok()?;
        Some(self.entries[i])
    }
    /// Choose the finest available detail that fits the free bytes.
    pub fn fitting(&self, id: AssetId, budget: usize) -> Option<Entry> {
        let first = self.entries.partition_point(|e| e.id < id);
        self.entries[first..]
            .iter()
            .take_while(|e| e.id == id)
            .find(|e| e.loaded_size() <= budget)
            .copied()
    }
}
#[derive(Debug)]
pub struct Pack<'a> {
    dir: Directory,
    bytes: &'a [u8],
}
impl<'a> Pack<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, PackError> {
        let dir = Directory::parse(bytes, bytes.len())?;
        for e in dir.entries() {
            if fingerprint(&bytes[e.offset..e.offset + e.size]) != e.checksum {
                return Err(PackError::Checksum(e.id));
            }
        }
        Ok(Self { dir, bytes })
    }
    pub fn directory(&self) -> &Directory {
        &self.dir
    }
    pub fn get(&self, name: &str, level: u32) -> Option<(Entry, &'a [u8])> {
        let e = self.dir.lookup(id(name), level)?;
        Some((e, &self.bytes[e.offset..e.offset + e.size]))
    }
}
/// The caller supplies block storage. Implement with ROMFS reads or a desktop file.
pub trait ReadAt {
    fn read_exact_at(&mut self, offset: usize, output: &mut [u8]) -> Result<(), PackError>;
}
impl ReadAt for &[u8] {
    fn read_exact_at(&mut self, offset: usize, output: &mut [u8]) -> Result<(), PackError> {
        let end = offset.checked_add(output.len()).ok_or(PackError::Size)?;
        output.copy_from_slice(self.get(offset..end).ok_or(PackError::Io)?);
        Ok(())
    }
}
#[cfg(feature = "std")]
impl ReadAt for std::fs::File {
    fn read_exact_at(&mut self, offset: usize, output: &mut [u8]) -> Result<(), PackError> {
        use std::io::{Read, Seek, SeekFrom};
        self.seek(SeekFrom::Start(offset as u64))
            .and_then(|_| self.read_exact(output))
            .map_err(|_| PackError::Io)
    }
}
pub struct Stream<R> {
    dir: Directory,
    source: R,
}
impl<R: ReadAt> Stream<R> {
    pub fn new(mut source: R, total: usize) -> Result<Self, PackError> {
        let mut prefix = [0; HEADER];
        source.read_exact_at(0, &mut prefix)?;
        let size = Directory::header_size(&prefix)?;
        if size > total {
            return Err(PackError::Size);
        }
        let mut header = alloc::vec![0;size];
        source.read_exact_at(0, &mut header)?;
        Ok(Self {
            dir: Directory::parse(&header, total)?,
            source,
        })
    }
    pub fn directory(&self) -> &Directory {
        &self.dir
    }
    pub fn chunk(
        &mut self,
        id: AssetId,
        level: u32,
        start: usize,
        output: &mut [u8],
    ) -> Result<usize, PackError> {
        let e = self.dir.lookup(id, level).ok_or(PackError::Layout)?;
        let n = e
            .size
            .checked_sub(start)
            .ok_or(PackError::Size)?
            .min(output.len());
        self.source
            .read_exact_at(e.offset + start, &mut output[..n])?;
        if start == 0 && n == e.size && fingerprint(&output[..n]) != e.checksum {
            return Err(PackError::Checksum(id));
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_stream() {
        let mut items = [
            Asset::data("a", Kind::Data, b"abcdef"),
            Asset::data("a", Kind::Data, b"xy"),
        ];
        items[1].level = 1;
        let bytes = encode(&mut items).unwrap();
        let p = Pack::open(&bytes).unwrap();
        assert_eq!(p.directory().fitting(id("a"), 3).unwrap().level, 1);
        assert_eq!(p.get("a", 0).unwrap().1, b"abcdef");
        let mut stream = Stream::new(bytes.as_slice(), bytes.len()).unwrap();
        let mut dst = [0; 10];
        assert_eq!(stream.chunk(id("a"), 0, 3, &mut dst).unwrap(), 3);
        assert_eq!(&dst[..3], b"def");
        assert!(stream.chunk(id("a"), 0, 7, &mut dst).is_err());
    }
    #[test]
    fn malformed_packs_fail_closed() {
        let mut bytes = encode(&mut [Asset::data("a", Kind::Data, b"payload")]).unwrap();
        for i in 0..bytes.len() {
            assert!(Pack::open(&bytes[..i]).is_err())
        }
        bytes[HEADER + ENTRY] ^= 1;
        assert!(matches!(Pack::open(&bytes), Err(PackError::Checksum(_))));
        bytes[HEADER + 32..HEADER + 40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(Pack::open(&bytes).is_err());
        assert!(matches!(
            encode(&mut [
                Asset::data("a", Kind::Data, b""),
                Asset::data("a", Kind::Json, b"")
            ]),
            Err(PackError::Duplicate)
        ));
    }
}
