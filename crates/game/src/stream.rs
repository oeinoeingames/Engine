//! Read small static assets once and stream PCM in 1024-frame windows.
//! All I/O is on the producer thread, away from the mixer callback.
use crate::{Chart, Config, Content};
use alloc::vec::Vec;
use engine::{
    assets::{fingerprint, id, Entry, Kind, PackError, ReadAt, Stream},
    graphics::Texture,
    memory::{Budget, FrameArena, MIB},
};

/// 1024 stereo 32-bit frames at each package checksum boundary.
pub const PCM_BLOCK_BYTES: usize = 1024 * 8;

pub(crate) trait Pcm {
    fn read(&mut self, offset: usize, bytes: &mut [u8]) -> Result<usize, PackError>;
}
impl<R: ReadAt> Pcm for Stream<R> {
    fn read(&mut self, offset: usize, bytes: &mut [u8]) -> Result<usize, PackError> {
        self.chunk(id("music"), 0, offset, bytes)
    }
}
pub(crate) enum Music<'a> {
    InMemory(&'a [u8]),
    Streamed {
        source: &'a mut dyn Pcm,
        size: usize,
        checksum: u64,
        scratch: FrameArena,
        checksums: Option<&'a [u8]>,
        cached: Option<usize>,
    },
}
impl Music<'_> {
    pub fn checksum(&self) -> u64 {
        match self {
            Self::InMemory(data) => fingerprint(data),
            Self::Streamed { checksum, .. } => *checksum,
        }
    }
    pub fn bytes(&self) -> usize {
        match self {
            Self::InMemory(b) => b.len(),
            Self::Streamed { size, .. } => *size,
        }
    }
    pub fn read(&mut self, sample: u64, out: &mut [f32]) -> Result<(), PackError> {
        let start = usize::try_from(sample)
            .ok()
            .and_then(|s| s.checked_mul(8))
            .ok_or(PackError::Size)?;
        let end = start
            .checked_add(core::mem::size_of_val(out))
            .ok_or(PackError::Size)?;
        if end > self.bytes() {
            return Err(PackError::Size);
        }
        match self {
            Self::InMemory(data) => decode(&data[start..end], out),
            Self::Streamed {
                source,
                size,
                scratch,
                checksums,
                cached,
                ..
            } => {
                let mut pos = start;
                while pos < end {
                    let block = pos / PCM_BLOCK_BYTES;
                    let base = block * PCM_BLOCK_BYTES;
                    let len = (*size - base).min(PCM_BLOCK_BYTES);
                    // The arena is dedicated to a single block. A seek may span
                    // two blocks or begin midway through the final short block.
                    scratch.reset();
                    let data = scratch.reserve(len, 4).ok_or(PackError::Size)?;
                    if *cached != Some(block) {
                        *cached = None;
                        if source.read(base, data)? != len {
                            return Err(PackError::Io);
                        }
                        if let Some(index) = checksums {
                            let sum = index
                                .get(block * 8..block * 8 + 8)
                                .ok_or(PackError::Layout)?;
                            if fingerprint(data).to_le_bytes() != sum {
                                return Err(PackError::Checksum(id("music")));
                            }
                        }
                        *cached = Some(block);
                    }
                    let next = end.min(base + len);
                    decode(
                        &data[pos - base..next - base],
                        &mut out[(pos - start) / 4..(next - start) / 4],
                    )?;
                    pos = next;
                }
                Ok(())
            }
        }
    }
}

fn decode(bytes: &[u8], out: &mut [f32]) -> Result<(), PackError> {
    for (dst, src) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
        let value = f32::from_le_bytes(*src);
        if !value.is_finite() {
            return Err(PackError::Layout);
        }
        *dst = value;
    }
    Ok(())
}

pub struct StreamedProject<R> {
    stream: Stream<R>,
    config: Config,
    chart: Chart,
    image: Option<(Entry, Vec<u8>)>,
    mesh: Option<Vec<u8>>,
    environment: Option<Vec<u8>>,
    aux: Option<Vec<u8>>,
    surface: Option<(Entry, Vec<u8>, Vec<u8>)>,
    music: Option<Entry>,
    checksums: Option<Vec<u8>>,
    resident: usize,
}
fn read<R: ReadAt>(
    stream: &mut Stream<R>,
    entry: Entry,
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    if entry.size.max(entry.loaded_size()) > limit {
        return Err("asset size exceeds streaming budget");
    }
    let mut data = Vec::new();
    data.try_reserve_exact(entry.size)
        .map_err(|_| "asset allocation failed")?;
    data.resize(entry.size, 0);
    stream
        .chunk(entry.id, entry.level, 0, &mut data)
        .map_err(|_| "asset checksum or I/O failure")?;
    if entry.kind == Kind::TextureWebp {
        return decode_webp(entry, &data);
    }
    Ok(data)
}
#[cfg(feature = "webp")]
fn decode_webp(entry: Entry, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    const BAD: &str = "invalid WebP texture";
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(data)).map_err(|_| BAD)?;
    if decoder.is_animated() || decoder.dimensions() != (entry.width, entry.height) {
        return Err(BAD);
    }
    let alpha = decoder.has_alpha();
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(entry.loaded_size())
        .map_err(|_| "asset allocation failed")?;
    rgba.resize(entry.loaded_size(), 255);
    let pixels = entry.loaded_size() / 4;
    let used = if alpha { rgba.len() } else { pixels * 3 };
    decoder.read_image(&mut rgba[..used]).map_err(|_| BAD)?;
    if !alpha {
        // Widen RGB to RGBA in place, from the end so nothing is overwritten early.
        for i in (0..pixels).rev() {
            rgba.copy_within(i * 3..i * 3 + 3, i * 4);
            rgba[i * 4 + 3] = 255;
        }
    }
    Ok(rgba)
}
#[cfg(all(feature = "webp-host", not(feature = "webp")))]
fn decode_webp(entry: Entry, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    unsafe extern "C" {
        fn engine_webp_decode(
            data: *const u8,
            size: usize,
            out: *mut u8,
            width: u32,
            height: u32,
        ) -> i32;
    }
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(entry.loaded_size())
        .map_err(|_| "asset allocation failed")?;
    rgba.resize(entry.loaded_size(), 0);
    // SAFETY: the directory parser fixed loaded_size at width * height * 4,
    // which is all the host writes. Both slices outlive the call.
    let status = unsafe {
        engine_webp_decode(
            data.as_ptr(),
            data.len(),
            rgba.as_mut_ptr(),
            entry.width,
            entry.height,
        )
    };
    if status != 0 {
        return Err("invalid WebP texture");
    }
    Ok(rgba)
}
#[cfg(not(any(feature = "webp", feature = "webp-host")))]
fn decode_webp(_: Entry, _: &[u8]) -> Result<Vec<u8>, &'static str> {
    Err("this build has no WebP decoder")
}
impl<R: ReadAt> StreamedProject<R> {
    pub fn open(reader: R, total: usize, limit: usize) -> Result<Self, &'static str> {
        let mut stream = Stream::new(reader, total).map_err(|_| "invalid package directory")?;
        let lookup = |name, kind| -> Result<Option<Entry>, &'static str> {
            match stream.directory().lookup(id(name), 0) {
                Some(e) if e.kind != kind && !(kind == Kind::Texture && e.is_texture()) => {
                    Err("invalid package asset kind")
                }
                e => Ok(e),
            }
        };
        let config = lookup("config", Kind::Json)?.ok_or("missing config")?;
        let chart = lookup("chart", Kind::Json)?.ok_or("missing chart")?;
        let mesh = lookup("model", Kind::Mesh)?;
        let environment = lookup("environment", Kind::Data)?;
        let has_aux = lookup("aux", Kind::Texture)?.is_some();
        let music = lookup("music", Kind::Music)?;
        let index = lookup("music-blocks", Kind::Data)?;
        if let Some(i) = index {
            let bytes = music.ok_or("orphan PCM index")?.size;
            if i.size != bytes.div_ceil(PCM_BLOCK_BYTES) * 8 {
                return Err("invalid PCM index length");
            }
        }
        let has_image = lookup("background", Kind::Texture)?.is_some();
        let material = lookup("albedo", Kind::Texture)?.is_some();
        if has_aux && !material {
            return Err("orphan material auxiliary map");
        }
        if material != lookup("normal", Kind::Texture)?.is_some() {
            return Err("missing material map");
        }
        let mut config: Config = serde_json::from_slice(&read(&mut stream, config, 1024 * 64)?)
            .map_err(|_| "invalid config")?;
        config.resolve_budget();
        config.budget_mib = (limit / MIB).min(config.budget_mib as usize) as u32;
        config.validate()?;
        let cap = config.budget_mib as usize * MIB;
        let budget = Budget::new(cap);
        let chart_size = chart.size;
        let chart: Chart =
            serde_json::from_slice(&read(&mut stream, chart, (cap / 4).min(16 * MIB))?)
                .map_err(|_| "invalid chart")?;
        chart.validate()?;
        let mut resident = chart_size + core::mem::size_of_val(stream.directory().entries()) + 8192;
        // Hand-authored version 1 packages can omit the index. The CLI
        // includes it for all WAV imports, costing eight bytes per block.
        let checksums = if let Some(e) = index {
            resident += e.size;
            Some(read(&mut stream, e, cap / 4)?)
        } else {
            None
        };
        let fixed = 12 * MIB + resident + chart.notes.len() * 32;
        let mut spare = budget.usable().saturating_sub(fixed);
        let mesh = if let Some(e) = mesh {
            let bytes = read(&mut stream, e, spare.min(64 * MIB))?;
            let cost = e.size + crate::content::geometry_bytes(&bytes);
            spare = spare
                .checked_sub(cost)
                .ok_or("model exceeds transition budget")?;
            resident += e.size;
            Some(bytes)
        } else {
            None
        };
        let environment = if let Some(e) = environment {
            let bytes = read(&mut stream, e, (spare / 4).min(32 * MIB + 24))?;
            spare -= e.size * 4;
            resident += e.size;
            Some(bytes)
        } else {
            None
        };
        let mut aux = None;
        let map_count = if has_aux { 3 } else { 2 };
        let surface = if material {
            let directory = stream.directory();
            let e = directory
                .fitting(
                    id("albedo"),
                    (spare / (map_count * 4)).min(budget.cache / map_count),
                )
                .ok_or("no material mip fits the available memory")?;
            let n = directory
                .lookup(id("normal"), e.level)
                .ok_or("incomplete material mip")?;
            if !e.is_texture()
                || !n.is_texture()
                || e.width != n.width
                || e.height != n.height
                || e.width > 2048
                || e.height > 2048
            {
                return Err("invalid material mip");
            }
            if has_aux {
                let a = directory
                    .lookup(id("aux"), e.level)
                    .ok_or("missing auxiliary mip")?;
                if a.width != e.width || a.height != e.height || !a.is_texture() {
                    return Err("invalid auxiliary mip");
                }
                aux = Some(read(&mut stream, a, cap)?);
            }
            resident += e.loaded_size() * map_count;
            spare -= e.loaded_size() * map_count * 4;
            Some((e, read(&mut stream, e, cap)?, read(&mut stream, n, cap)?))
        } else {
            None
        };
        let image = if has_image {
            // Coarser mips avoid allocating an oversized source on small heaps.
            let e = stream
                .directory()
                .fitting(id("background"), spare.min(budget.cache))
                .ok_or("no texture mip fits the available memory")?;
            if !e.is_texture() {
                return Err("invalid mip type");
            }
            resident += e.loaded_size();
            Some((e, read(&mut stream, e, spare)?))
        } else {
            None
        };
        Ok(Self {
            stream,
            config,
            chart,
            image,
            mesh,
            environment,
            aux,
            surface,
            music,
            checksums,
            resident,
        })
    }
    pub fn content(&mut self) -> Result<Content<'_>, &'static str> {
        let music = if let Some(e) = self.music {
            Some(Music::Streamed {
                source: &mut self.stream,
                size: e.size,
                checksum: e.checksum,
                checksums: self.checksums.as_deref(),
                cached: None,
                scratch: FrameArena::new(PCM_BLOCK_BYTES + 4)
                    .ok_or("PCM staging allocation failed")?,
            })
        } else {
            None
        };
        let background = self
            .image
            .as_ref()
            .and_then(|(e, data)| Texture::new(e.width, e.height, data));
        let surface = if let Some((e, c, n)) = &self.surface {
            Some((
                Texture::new(e.width, e.height, c).ok_or("invalid albedo")?,
                Texture::new(e.width, e.height, n).ok_or("invalid normal map")?,
            ))
        } else {
            None
        };
        let aux = match (&self.surface, &self.aux) {
            (Some((e, _, _)), Some(a)) => {
                Some(Texture::new(e.width, e.height, a).ok_or("invalid auxiliary texture")?)
            }
            _ => None,
        };
        let result = Content {
            visual: crate::content::Visual {
                surface,
                aux,
                mesh: self.mesh.as_deref(),
                environment: self.environment.as_deref(),
                #[cfg(feature = "3d")]
                prepared: Default::default(),
            },
            config: self.config.clone(),
            chart: self.chart.clone(),
            music,
            background,
            pack_size: self.resident,
        };
        result.validate()?;
        Ok(result)
    }
    pub fn surface_mip(&self) -> Option<u32> {
        self.surface.as_ref().map(|(e, _, _)| e.level)
    }
    pub fn loaded_mip(&self) -> Option<u32> {
        self.image.as_ref().map(|(e, _)| e.level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::assets::{encode, Asset};
    #[test]
    fn indexed_seek_across_blocks_and_final_short_frame() {
        let song: Vec<_> = (0..2052).flat_map(|v| (v as f32).to_le_bytes()).collect();
        let sums: Vec<_> = song
            .chunks(PCM_BLOCK_BYTES)
            .flat_map(|b| fingerprint(b).to_le_bytes())
            .collect();
        let data = encode(&mut [Asset::data("music", Kind::Music, &song)]).unwrap();
        let mut source = Stream::new(data.as_slice(), data.len()).unwrap();
        let mut music = Music::Streamed {
            source: &mut source,
            size: song.len(),
            checksum: fingerprint(&song),
            scratch: FrameArena::new(PCM_BLOCK_BYTES + 4).unwrap(),
            checksums: Some(&sums),
            cached: None,
        };
        let mut out = [0.; 6];
        music.read(1023, &mut out).unwrap();
        assert_eq!(out, [2046., 2047., 2048., 2049., 2050., 2051.]);
        music.read(1025, &mut out[..2]).unwrap();
        assert_eq!(out[..2], [2050., 2051.]);
        music.read(0, &mut out).unwrap();
        assert_eq!(out, [0., 1., 2., 3., 4., 5.]);
        assert_eq!(music.read(u64::MAX, &mut out), Err(PackError::Size));
        assert_eq!(music.read(1024, &mut out), Err(PackError::Size));
        assert_eq!(
            decode(&f32::NAN.to_le_bytes(), &mut out[..1]),
            Err(PackError::Layout)
        );
    }

    #[cfg(feature = "webp")]
    #[test]
    fn webp_textures_load_as_rgba_and_budget_by_decoded_size() {
        let config = serde_json::to_vec(&Config::default()).unwrap();
        let chart = serde_json::to_vec(&Chart::demo()).unwrap();
        let webp = |w: u32, h: u32, pixel: &[u8], color| {
            let mut out = Vec::new();
            image_webp::WebPEncoder::new(&mut out)
                .encode(&pixel.repeat((w * h) as usize), w, h, color)
                .unwrap();
            out
        };
        // Level 0 keeps alpha, including color under transparent pixels. Level 1 is RGB only.
        let big = webp(1600, 1000, &[9, 8, 7, 0], image_webp::ColorType::Rgba8);
        let small = webp(800, 500, &[1, 2, 3], image_webp::ColorType::Rgb8);
        let entry = |level, width, height, bytes| Asset {
            id: id("background"),
            kind: Kind::TextureWebp,
            level,
            width,
            height,
            bytes,
        };
        let data = encode(&mut [
            Asset::data("config", Kind::Json, &config),
            Asset::data("chart", Kind::Json, &chart),
            entry(0, 1600, 1000, &big),
            entry(1, 800, 500, &small),
        ])
        .unwrap();
        for (budget, level, pixel) in [(32, 1, [1, 2, 3, 255]), (256, 0, [9, 8, 7, 0])] {
            let stream = StreamedProject::open(data.as_slice(), data.len(), budget * MIB).unwrap();
            assert_eq!(stream.loaded_mip(), Some(level));
            let bytes = &stream.image.as_ref().unwrap().1;
            assert!(bytes.as_chunks::<4>().0.iter().all(|p| *p == pixel));
        }
    }
}
