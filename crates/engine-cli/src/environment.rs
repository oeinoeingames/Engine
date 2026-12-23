//! Offline equirectangular import. GGX prefiltering runs during cooking only.
//! The sixth level is a cosine-weighted diffuse approximation.
use anyhow::{ensure, Context, Result};
use engine::scene::{Environment, Vec3};
use half::f16;
use image::{ImageFormat, ImageReader};
use std::{
    f32::consts::{PI, TAU},
    path::Path,
};

struct Panorama {
    width: u32,
    height: u32,
    rgb: Vec<Vec3>,
}
impl Panorama {
    fn open(path: &Path) -> Result<Self> {
        let open = || -> Result<_> { Ok(ImageReader::open(path)?.with_guessed_format()?) };
        let reader = open()?;
        let hdr = matches!(
            reader.format(),
            Some(ImageFormat::Hdr | ImageFormat::OpenExr)
        );
        let (width, height) = reader
            .into_dimensions()
            .context("reading panorama dimensions")?;
        ensure!(
            width > 0
                && height > 0
                && width <= 16384
                && height <= 8192
                && width * height <= 33_554_432,
            "panorama dimensions exceed the import limit"
        );
        ensure!(
            width == 2 * height,
            "environment image must be a 2:1 equirectangular panorama"
        );
        let pixels = open()?.decode()?.into_rgb32f();
        let linear = |v: f32| {
            if hdr {
                v.clamp(0., 65504.)
            } else if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let mut rgb = Vec::with_capacity((width * height) as usize);
        for p in pixels.pixels() {
            ensure!(
                p.0.iter().all(|x| x.is_finite()),
                "nonfinite panorama pixel"
            );
            rgb.push(p.0.map(linear).into());
        }
        Ok(Self { width, height, rgb })
    }
    fn sample(&self, Vec3(x, y, z): Vec3) -> Vec3 {
        let u = (z.atan2(x) / TAU + 0.5) * self.width as f32 - 0.5;
        let v = (y.clamp(-1., 1.).acos() / PI * self.height as f32 - 0.5)
            .clamp(0., (self.height - 1) as f32);
        let x0 = (u.floor() as i32).rem_euclid(self.width as i32) as u32;
        let x1 = (x0 + 1) % self.width;
        let y0 = v as u32;
        let y1 = (y0 + 1).min(self.height - 1);
        let texel = |x, y| self.rgb[(y * self.width + x) as usize];
        let row = |y| texel(x0, y).lerp(texel(x1, y), u - u.floor());
        row(y0).lerp(row(y1), v - v.floor())
    }
}
fn kernel(level: u32) -> Vec<(Vec3, f32)> {
    let n = if level == 5 { 256u32 } else { 64 };
    let alpha2 = (level as f32 / 5.).powi(4);
    let mut samples = Vec::with_capacity(n as usize);
    let mut weight = 0.;
    for i in 0..n {
        let (s, c) = (TAU * (i as f32 / n as f32)).sin_cos();
        let v = i.reverse_bits() as f32 / (1u64 << 32) as f32;
        let z = if level == 5 {
            (1. - v).sqrt()
        } else {
            2. * (1. - v) / (1. + (alpha2 - 1.) * v) - 1.
        };
        if z > 0. {
            let r = (1. - z * z).max(0.).sqrt();
            let w = if level == 5 { 1. } else { z };
            samples.push((Vec3(r * c, r * s, z), w));
            weight += w;
        }
    }
    for (_, w) in &mut samples {
        *w /= weight;
    }
    samples
}
pub fn load(path: &Path, resolution: u32, intensity: f32, yaw_degrees: f32) -> Result<Environment> {
    ensure!(
        (32..=1024).contains(&resolution) && resolution.is_power_of_two(),
        "environment resolution must be a power of two in 32..1024"
    );
    ensure!(
        (0.0..=256.).contains(&intensity) && yaw_degrees.is_finite(),
        "invalid environment intensity or yaw"
    );
    let image = Panorama::open(path)?;
    filter(
        &image,
        resolution,
        intensity,
        yaw_degrees.rem_euclid(360.).to_radians(),
    )
}
fn filter(image: &Panorama, height: u32, intensity: f32, yaw: f32) -> Result<Environment> {
    let width = height * 2;
    let mut data = vec![0u16; (width * height * 8) as usize];
    for level in 0..=5 {
        let (w, h) = (width >> level, height >> level);
        let y_offset = 2 * (height - h);
        let samples = kernel(level);
        // Independent contiguous rows, bounded even on high-core hosts.
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(8);
        let stride = width as usize * 4;
        let start = y_offset as usize * stride;
        let level_data = &mut data[start..start + h as usize * stride];
        let rows = (h as usize).div_ceil(threads);
        std::thread::scope(|scope| {
            for (batch, chunk) in level_data.chunks_mut(rows * stride).enumerate() {
                let samples = &samples;
                scope.spawn(move || {
                    for (i, row) in chunk.chunks_mut(stride).enumerate() {
                        let y = batch * rows + i;
                        let v = if h == 1 {
                            0.5
                        } else {
                            y as f32 / (h - 1) as f32
                        };
                        let (sy, cy) = (v * PI).sin_cos();
                        for x in 0..w {
                            let (sz, cx) = ((x as f32 / (w - 1) as f32 - 0.5) * TAU).sin_cos();
                            let normal = Vec3(cx * sy, cy, sz * sy);
                            let tangent = Vec3(-sz, 0., cx);
                            let bitangent = normal.cross(tangent);
                            let color = if level == 0 {
                                image.sample(normal)
                            } else {
                                let mut sum = Vec3::ZERO;
                                for &(Vec3(a, b, c), weight) in samples {
                                    sum += image.sample(tangent * a + bitangent * b + normal * c)
                                        * weight;
                                }
                                sum
                            };
                            let base = x as usize * 4;
                            for (out, c) in row[base..base + 3].iter_mut().zip(color.to_array()) {
                                *out = f16::from_f32(c.clamp(0., 65504.)).to_bits();
                            }
                            row[base + 3] = f16::ONE.to_bits();
                        }
                    }
                });
            }
        });
    }
    Environment::new(width, height, data, intensity, yaw)
        .map_err(|_| anyhow::anyhow!("invalid environment atlas"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn constant_hdr_preserved_at_all_roughness_levels() {
        let pano = Panorama {
            width: 4,
            height: 2,
            rgb: vec![Vec3(8., 0.25, 1.); 8],
        };
        let env = filter(&pano, 32, 2., 0.).unwrap();
        let bytes = env.encode();
        let copy = Environment::decode(&bytes).unwrap();
        assert_eq!(env.key(), copy.key());
        for i in 0..=10 {
            assert_eq!(copy.sample(Vec3::X, i as f32 / 2.), Vec3(16., 0.5, 2.));
        }
        assert!(Environment::decode(&bytes[1..]).is_err());
    }
    #[test]
    fn wrap_yaw_and_roughness() {
        let mut p = Panorama {
            width: 32,
            height: 16,
            rgb: vec![Vec3::ZERO; 512],
        };
        for y in 5..11 {
            for x in 13..19 {
                p.rgb[y * 32 + x] = Vec3::X * 6.;
            }
        }
        let env = filter(&p, 32, 1., PI).unwrap();
        assert!(env.sample(-Vec3::X, 0.).0 > 5.);
        assert!(env.sample(Vec3::X, 0.).0 < 0.1);
        assert!(env.sample(-Vec3::X, 4.).0 < 5.);
    }
}
