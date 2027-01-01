//! Host-only asset conversion. The game binary never decodes PNG, WebP, glTF or WAV.
use anyhow::{bail, ensure, Context, Result};
#[cfg(feature = "webp-tools")]
use image::{codecs::webp::WebPDecoder, DynamicImage, ImageDecoder};
use std::{
    fs,
    io::{BufReader, BufWriter, Read},
    path::{Path, PathBuf},
};

pub fn asset_path(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_relative(),
        "asset paths must be relative to the project"
    );
    let file = root
        .join(path)
        .canonicalize()
        .with_context(|| format!("missing asset {}", path.display()))?;
    ensure!(
        file.starts_with(root) && file.is_file(),
        "asset outside project or not a file: {}",
        path.display()
    );
    ensure!(
        file.metadata()?.len() <= 512 * 1024 * 1024,
        "source asset larger than 512 MiB"
    );
    Ok(file)
}

/// Reads a 2D source image as RGBA8. The format comes from the file contents.
pub fn read_image(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let mut magic = Vec::with_capacity(12);
    fs::File::open(path)?.take(12).read_to_end(&mut magic)?;
    if is_webp(&magic) {
        read_webp(path)
    } else {
        read_png(path)
    }
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice())
}

/// The file itself, if it is a lossy WebP whose bytes a package can reuse.
#[cfg(feature = "webp-tools")]
pub fn lossy_webp(path: &Path) -> Result<Option<Vec<u8>>> {
    let bytes = fs::read(path)?;
    if !is_webp(&bytes) {
        return Ok(None);
    }
    // Chunks are a four byte name, a length and a payload padded to even size.
    let mut at = 12;
    while let Some(head) = bytes.get(at..at + 8) {
        match &head[..4] {
            b"VP8 " => return Ok(Some(bytes)),
            b"VP8L" => break,
            _ => {}
        }
        let size = u32::from_le_bytes(head[4..].try_into()?) as usize;
        at = at.saturating_add(8 + size + size % 2);
    }
    Ok(None)
}

#[cfg(not(feature = "webp-tools"))]
fn read_webp(_: &Path) -> Result<(u32, u32, Vec<u8>)> {
    anyhow::bail!("this build cannot import WebP images")
}

#[cfg(feature = "webp-tools")]
fn read_webp(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let decoder = WebPDecoder::new(BufReader::new(fs::File::open(path)?))?;
    ensure!(!decoder.has_animation(), "animated WebP is not supported");
    let (width, height) = decoder.dimensions();
    ensure!(
        width <= 8192 && height <= 8192,
        "WebP dimensions exceed 8192"
    );
    let rgba = DynamicImage::from_decoder(decoder)?.into_rgba8();
    Ok((width, height, rgba.into_raw()))
}

fn read_png(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(BufReader::new(fs::File::open(path)?));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let meta = reader.info();
    ensure!(
        meta.width <= 8192 && meta.height <= 8192,
        "PNG dimensions exceed 8192"
    );
    let mut buf = vec![0; reader.output_buffer_size().context("image too large")?];
    let frame = reader.next_frame(&mut buf)?;
    let source = &buf[..frame.buffer_size()];
    let mut rgba = Vec::with_capacity(frame.width as usize * frame.height as usize * 4);
    for p in source.chunks_exact(frame.color_type.samples()) {
        use png::ColorType::*;
        let color = match frame.color_type {
            Grayscale => [p[0], p[0], p[0], 255],
            GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
            Rgb => [p[0], p[1], p[2], 255],
            Rgba => [p[0], p[1], p[2], p[3]],
            Indexed => bail!("unexpanded indexed image"),
        };
        rgba.extend_from_slice(&color);
    }
    Ok((frame.width, frame.height, rgba))
}
pub fn mip(w: u32, h: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let row_size = nw as usize * 4;
    let mut bytes = vec![0; row_size * nh as usize];
    engine::jobs::Jobs::default().for_each_chunk(&mut bytes, row_size * 128, |offset, rows| {
        for (row, pixels) in rows.chunks_exact_mut(row_size).enumerate() {
            let y = (offset / row_size + row) as u32;
            for x in 0..nw {
                let mut sum = [0u32; 4];
                let mut n = 0;
                for sy in y * 2..(y * 2 + 2).min(h) {
                    for sx in x * 2..(x * 2 + 2).min(w) {
                        let i = (sy * w + sx) as usize * 4;
                        let a = src[i + 3] as u32;
                        for c in 0..3 {
                            sum[c] += src[i + c] as u32 * a
                        }
                        sum[3] += a;
                        n += 1;
                    }
                }
                let dst = &mut pixels[x as usize * 4..][..4];
                for c in 0..3 {
                    dst[c] = (sum[c] / sum[3].max(1)) as u8;
                }
                dst[3] = (sum[3] / n) as u8;
            }
        }
    });
    (nw, nh, bytes)
}
pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let mut encoder = png::Encoder::new(BufWriter::new(fs::File::create(path)?), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(())
}
pub fn wav(path: &Path) -> Result<Vec<u8>> {
    let mut reader = hound::WavReader::open(path)?;
    let info = reader.spec();
    ensure!(
        matches!(info.channels, 1 | 2) && (8000..=192000).contains(&info.sample_rate),
        "expected mono/stereo WAV at 8–192 kHz"
    );
    let frames = reader.duration() as usize;
    ensure!(
        frames > 0 && frames <= info.sample_rate as usize * 1800,
        "WAV duration must be within 30 minutes"
    );
    let data = match info.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(info.bits_per_sample as i32 - 1);
            reader
                .samples::<i32>()
                .map(|sample| sample.map(|v| v as f32 / scale))
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    ensure!(
        data.len() == frames * info.channels as usize && data.iter().all(|v| v.is_finite()),
        "invalid WAV sample data"
    );
    let count = (frames * 48000).div_ceil(info.sample_rate as usize);
    let mut output = vec![0; count * 8];
    engine::jobs::Jobs::default().for_each_chunk(&mut output, 8 * 32768, |offset, out| {
        for (i, stereo) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let scaled = (offset / 8 + i) * info.sample_rate as usize;
            let j = scaled / 48000;
            let mix = (scaled % 48000) as f32 / 48000.;
            for channel in 0..2 {
                let read =
                    |n: usize| data[n * info.channels as usize + channel % info.channels as usize];
                let sample = read(j) * (1. - mix) + read((j + 1).min(frames - 1)) * mix;
                stereo[channel * 4..channel * 4 + 4]
                    .copy_from_slice(&sample.clamp(-1., 1.).to_le_bytes());
            }
        }
    });
    Ok(output)
}

/// A surface's alpha is a material factor, so average it separately from RGB.
/// Decode sRGB before filtering color, then renormalize tangent normals.
pub fn surface_mip(w: u32, h: u32, source: &[u8], normal: bool) -> (u32, u32, Vec<u8>) {
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let stride = nw as usize * 4;
    let mut bytes = vec![0; stride * nh as usize];
    let decode: [f32; 256] = std::array::from_fn(|i| {
        let v = i as f32 / 255.;
        if normal {
            v * 2. - 1.
        } else if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    engine::jobs::Jobs::default().for_each_chunk(&mut bytes, stride * 128, |base, rows| {
        for (row, output) in rows.chunks_exact_mut(stride).enumerate() {
            let y = (base / stride + row) as u32;
            for x in 0..nw {
                let mut count = 0.;
                let mut sum = [0.; 4];
                for sy in y * 2..(y * 2 + 2).min(h) {
                    for sx in x * 2..(x * 2 + 2).min(w) {
                        let pixel = &source[((sy * w + sx) * 4) as usize..];
                        for c in 0..3 {
                            sum[c] += decode[pixel[c] as usize];
                        }
                        sum[3] += pixel[3] as f32;
                        count += 1.;
                    }
                }
                let len = sum[..3].iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
                let out = &mut output[x as usize * 4..];
                for c in 0..3 {
                    let v = sum[c] / count;
                    let value = if normal {
                        sum[c] / len * 0.5 + 0.5
                    } else if v <= 0.0031308 {
                        12.92 * v
                    } else {
                        1.055 * v.powf(1. / 2.4) - 0.055
                    };
                    out[c] = (value * 255.).round() as u8;
                }
                out[3] = (sum[3] / count).round() as u8;
            }
        }
    });
    (nw, nh, bytes)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_surface_maps_preserves_independent_material_channels() {
        let (_, _, c) = surface_mip(2, 1, &[255, 0, 0, 0, 0, 255, 0, 255], false);
        assert_eq!(c, [188, 188, 0, 128]);
        let (_, _, n) = surface_mip(2, 1, &[255, 128, 128, 0, 128, 255, 128, 255], true);
        assert_eq!(n[3], 128);
        assert!((217..=218).contains(&n[0]) && n[0] == n[1]);
    }

    #[cfg(feature = "webp-tools")]
    #[test]
    fn lossy_and_lossless_webp_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.webp");
        let pixels = [200u8; 16 * 16 * 4];
        let encoder = webp::Encoder::from_rgba(&pixels, 16, 16);
        fs::write(&file, &*encoder.encode(80.)).unwrap();
        assert!(lossy_webp(&file).unwrap().is_some());
        fs::write(&file, &*encoder.encode_lossless()).unwrap();
        assert!(lossy_webp(&file).unwrap().is_none());
        write_png(&file, 16, 16, &pixels).unwrap();
        assert!(lossy_webp(&file).unwrap().is_none());
    }
    #[cfg(feature = "webp-tools")]
    #[test]
    fn webp_and_png_decode_to_the_same_rgba() {
        let dir = tempfile::tempdir().unwrap();
        let rgba = [10, 20, 30, 255, 40, 50, 60, 128];
        let mut webp = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
            .encode(&rgba, 2, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        // The extension is deliberately wrong: the contents decide the format.
        let (a, b) = (dir.path().join("a.png"), dir.path().join("b.png"));
        fs::write(&a, webp).unwrap();
        write_png(&b, 2, 1, &rgba).unwrap();
        let expected = (2, 1, rgba.to_vec());
        assert_eq!(read_image(&a).unwrap(), expected);
        assert_eq!(read_image(&b).unwrap(), expected);
    }
}
