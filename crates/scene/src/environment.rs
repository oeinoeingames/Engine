use alloc::vec::Vec;
use core::f32::consts::{PI, TAU};

use crate::{MeshError, Vec3};

/// Six linear RGBA16Float equirectangular levels packed into a single atlas.
/// Width and height describe the base level. The atlas is twice as tall.
#[derive(Clone)]
pub struct Environment {
    width: u32,
    height: u32,
    rgba16: Vec<u16>,
    key: u64,
    intensity: f32,
    yaw: f32,
}

impl Environment {
    pub fn new(
        width: u32,
        height: u32,
        rgba16: Vec<u16>,
        intensity: f32,
        yaw: f32,
    ) -> Result<Self, MeshError> {
        if !(32..=1024).contains(&height)
            || !height.is_power_of_two()
            || width != 2 * height
            || rgba16.len() != width as usize * height as usize * 8
            || rgba16.iter().any(|&value| value & 0x7c00 == 0x7c00)
            || !intensity.is_finite()
            || intensity < 0.0
            || !yaw.is_finite()
        {
            return Err(MeshError::InvalidTexture);
        }
        let mut key = 0xcbf29ce484222325u64;
        for byte in rgba16.iter().flat_map(|value| value.to_le_bytes()) {
            key = (key ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        Ok(Self {
            width,
            height,
            rgba16,
            key: key.max(1),
            intensity,
            yaw,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw half-float components in row-major RGBA order.
    pub fn pixels(&self) -> &[u16] {
        &self.rgba16
    }

    /// The native cache identifies texels by this key and the atlas dimensions.
    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn intensity(&self) -> f32 {
        self.intensity
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn resident_bytes(&self) -> usize {
        self.rgba16.capacity() * core::mem::size_of::<u16>()
    }

    pub fn sample(&self, direction: Vec3, level: f32) -> Vec3 {
        let Vec3(x, y, z) = direction.normalize_or(Vec3::X);
        let u = 0.5 + (libm::atan2f(z, x) + self.yaw) / TAU;
        let u = u - libm::floorf(u);
        let v = libm::acosf(y.clamp(-1.0, 1.0)) / PI;
        let level = level.clamp(0.0, 5.0);
        let first = level as u32;
        let next = (first + 1).min(5);
        let sample = self.sample_level(u, v, first);
        let mix = level - first as f32;
        let radiance = if mix > 0.0 {
            sample.lerp(self.sample_level(u, v, next), mix)
        } else {
            sample
        };
        radiance * self.intensity
    }

    fn sample_level(&self, u: f32, v: f32, level: u32) -> Vec3 {
        let width = self.width >> level;
        let height = self.height >> level;
        let origin_y = 2 * (self.height - height);
        let x = u * (width - 1) as f32;
        let y = v * (height - 1) as f32;
        let (x0, y0) = (x as u32, y as u32);
        let x1 = (x0 + 1).min(width - 1);
        let y1 = (y0 + 1).min(height - 1);
        let texel = |x: u32, y: u32| {
            let start = ((origin_y + y) * self.width + x) as usize * 4;
            let rgb = &self.rgba16[start..start + 3];
            Vec3(half(rgb[0]), half(rgb[1]), half(rgb[2]))
        };
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        texel(x0, y0)
            .lerp(texel(x1, y0), fx)
            .lerp(texel(x0, y1).lerp(texel(x1, y1), fx), fy)
    }
}

fn half(value: u16) -> f32 {
    let bits = u32::from(value);
    let sign = (bits & 0x8000) << 16;
    let exponent = (bits >> 10) & 0x1f;
    let mantissa = bits & 0x03ff;
    if exponent == 0 {
        // Half subnormals are signed multiples of 2^-24.
        (mantissa as f32 * (1.0 / 16_777_216.0)).copysign(f32::from_bits(sign))
    } else {
        f32::from_bits(sign | ((exponent + 112) << 23) | (mantissa << 13))
    }
}

impl Environment {
    /// Portable cooked atlas. A little-endian header is followed by RGBA16F.
    pub fn encode(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(24 + self.rgba16.len() * 2);
        data.extend(*b"RENV0001");
        data.extend(self.width.to_le_bytes());
        data.extend(self.height.to_le_bytes());
        data.extend(self.intensity.to_le_bytes());
        data.extend(self.yaw.to_le_bytes());
        data.extend(self.rgba16.iter().flat_map(|c| c.to_le_bytes()));
        data
    }
    pub fn decode(data: &[u8]) -> Result<Self, MeshError> {
        if data.len() < 24 || &data[..8] != b"RENV0001" {
            return Err(MeshError::InvalidTexture);
        }
        let number = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        let (w, h) = (number(8), number(12));
        if !(32..=1024).contains(&h)
            || !h.is_power_of_two()
            || w != 2 * h
            || data.len() != 24 + w as usize * h as usize * 16
        {
            return Err(MeshError::InvalidTexture);
        }
        let components = data[24..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        Self::new(
            w,
            h,
            components,
            f32::from_bits(number(16)),
            f32::from_bits(number(20)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn atlas() -> Vec<u16> {
        let mut pixels = vec![0; 64 * 64 * 4];
        for level in 0..6 {
            let w = 64 >> level;
            let h = 32 >> level;
            let start = 64 - h * 2;
            for y in start..start + h {
                for x in 0..w {
                    let offset = (y * 64 + x) * 4;
                    pixels[offset] = if x < w / 2 { 0x3c00 } else { 0x4000 };
                    pixels[offset + 1] = if level == 0 { 0x3c00 } else { 0x4200 };
                }
            }
        }
        pixels
    }

    #[test]
    fn atlas_interpolates_equirectangular_texels_and_levels() {
        let image = Environment::new(64, 32, atlas(), 2.0, 0.0).unwrap();
        assert_eq!(image.sample(Vec3::X, 0.0), Vec3(3.0, 2.0, 0.0));
        assert_eq!(image.sample(Vec3::X, 0.5), Vec3(3.0, 4.0, 0.0));
        assert_eq!(image.sample(Vec3::Y, 5.0), Vec3(3.0, 6.0, 0.0));
        let rotated = Environment::new(64, 32, atlas(), 1.0, PI * 0.5).unwrap();
        assert_eq!(rotated.sample(Vec3::X, 0.0), Vec3(2.0, 1.0, 0.0));
        assert_eq!(image.key(), rotated.key());
        assert_ne!(image.key(), 0);
        assert_eq!(image.pixels().len(), 64 * 64 * 4);
    }

    #[test]
    fn atlas_rejects_invalid_half_data_and_layout() {
        let mut invalid = atlas();
        invalid[0] = 0x7e00;
        assert!(Environment::new(64, 32, invalid, 1.0, 0.0).is_err());
        assert!(Environment::new(32, 16, vec![0; 32 * 32 * 4], 1.0, 0.0).is_err());
        assert!(Environment::new(64, 32, atlas(), -1.0, 0.0).is_err());
        assert!(Environment::new(64, 32, atlas(), 1.0, f32::NAN).is_err());
        assert_eq!(half(0x0001), 1.0 / 16_777_216.0);
        assert_eq!(half(0xb800), -0.5);
        assert_eq!(half(0x7bff), 65_504.0);
    }
}
