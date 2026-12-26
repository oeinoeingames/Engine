//! Immutable per-fragment textures shared by world geometry. RGBA colors carry
//! sRGB base color and linear roughness. RGBA normals carry a linear RGB tangent
//! normal and metallic factor. AO tiles use XY normal and B visibility. Optional auxiliary maps use sRGB emission and
//! linear opacity. Map channels modulate the instance material.
use crate::{MeshError, Vec2, Vec3};
use alloc::vec::Vec;

#[derive(Clone)]
pub struct SurfaceMaps {
    width: u32,
    height: u32,
    color: Vec<u8>,
    normal: Vec<u8>,
    aux: Option<Vec<u8>>,
    key: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Texel {
    pub color: Vec3,
    pub roughness: f32,
    pub normal: Vec3,
    pub metallic: f32,
}
impl Texel {
    fn lerp(self, b: Self, t: f32) -> Self {
        Self {
            color: self.color.lerp(b.color, t),
            normal: self.normal.lerp(b.normal, t),
            roughness: self.roughness + (b.roughness - self.roughness) * t,
            metallic: self.metallic + (b.metallic - self.metallic) * t,
        }
    }
}

impl SurfaceMaps {
    pub fn new(
        width: u32,
        height: u32,
        color: Vec<u8>,
        normal: Vec<u8>,
    ) -> Result<Self, MeshError> {
        Self::from_maps(width, height, color, normal, None)
    }

    pub fn new_with_aux(
        width: u32,
        height: u32,
        color: Vec<u8>,
        normal: Vec<u8>,
        aux: Vec<u8>,
    ) -> Result<Self, MeshError> {
        Self::from_maps(width, height, color, normal, Some(aux))
    }

    fn from_maps(
        width: u32,
        height: u32,
        color: Vec<u8>,
        normal: Vec<u8>,
        aux: Option<Vec<u8>>,
    ) -> Result<Self, MeshError> {
        if !(1..=2048).contains(&width)
            || !(1..=2048).contains(&height)
            || color.len() != width as usize * height as usize * 4
            || color.len() != normal.len()
            || aux.as_ref().is_some_and(|aux| aux.len() != color.len())
        {
            return Err(MeshError::InvalidTexture);
        }
        let mut key = 0xcbf29ce484222325u64;
        for &v in color.iter().chain(&normal).chain(aux.iter().flatten()) {
            key = (key ^ v as u64).wrapping_mul(0x100000001b3);
        }
        Ok(Self {
            width,
            height,
            color,
            normal,
            aux,
            key: key.max(1),
        })
    }
    /// Recover the atlas allocation for a second baking pass without
    /// retaining duplicate textures. Rebuilding computes a new revision key.
    pub fn into_channels(self) -> (Vec<u8>, Vec<u8>, Option<Vec<u8>>) {
        (self.color, self.normal, self.aux)
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn color(&self) -> &[u8] {
        &self.color
    }
    pub fn normal(&self) -> &[u8] {
        &self.normal
    }
    pub fn aux(&self) -> Option<&[u8]> {
        self.aux.as_deref()
    }
    /// For native upload cache lookup in combination with the two dimensions.
    pub fn key(&self) -> u64 {
        self.key
    }
    pub fn resident_bytes(&self) -> usize {
        self.color.capacity() + self.normal.capacity() + self.aux.as_ref().map_or(0, Vec::capacity)
    }

    pub(crate) fn sample(&self, uv: Vec2) -> Texel {
        self.filter(
            uv,
            |offset| {
                let color = &self.color[offset..offset + 4];
                let normal = &self.normal[offset..offset + 4];
                Texel {
                    color: Vec3(linear(color[0]), linear(color[1]), linear(color[2])),
                    roughness: color[3] as f32 / 255.,
                    normal: Vec3(normal[0] as f32, normal[1] as f32, normal[2] as f32)
                        * (2. / 255.)
                        - Vec3::ONE,
                    metallic: normal[3] as f32 / 255.,
                }
            },
            Texel::lerp,
        )
    }

    pub(crate) fn emission(&self, uv: Vec2) -> Vec3 {
        let Some(aux) = &self.aux else {
            return Vec3::ONE;
        };
        self.filter(
            uv,
            |offset| {
                Vec3(
                    linear(aux[offset]),
                    linear(aux[offset + 1]),
                    linear(aux[offset + 2]),
                )
            },
            Vec3::lerp,
        )
    }

    pub(crate) fn opacity(&self, uv: Vec2) -> f32 {
        let Some(aux) = &self.aux else {
            return 1.0;
        };
        self.filter(
            uv,
            |offset| aux[offset + 3] as f32 / 255.0,
            |a, b, t| a + (b - a) * t,
        )
    }

    fn filter<T>(&self, uv: Vec2, texel: impl Fn(usize) -> T, lerp: impl Fn(T, T, f32) -> T) -> T {
        fn axis(v: f32, len: u32) -> (usize, usize, f32) {
            let x = fract(v) * len as f32 - 0.5;
            let base = libm::floorf(x);
            let lo = (base as i64).rem_euclid(len as i64) as usize;
            (lo, (lo + 1) % len as usize, x - base)
        }
        let (x, x1, s) = axis(uv.0, self.width);
        let (y, y1, t) = axis(uv.1, self.height);
        let texel = |x: usize, y: usize| texel((x + y * self.width as usize) * 4);
        lerp(
            lerp(texel(x, y), texel(x1, y), s),
            lerp(texel(x, y1), texel(x1, y1), s),
            t,
        )
    }

    /// The stage's brushed panels have a recessed rim, grooves and four screws.
    pub(crate) fn deck() -> Self {
        const N: i32 = 128;
        let mut color = Vec::with_capacity((N * N * 4) as usize);
        let mut normal = Vec::with_capacity(color.capacity());
        let height = |x: i32, y: i32| {
            let x = x.rem_euclid(N);
            let y = y.rem_euclid(N);
            let u = x.min(N - 1 - x);
            let v = y.min(N - 1 - y);
            let edge = u.min(v);
            let d = (u - 8) * (u - 8) + (v - 8) * (v - 8);
            if d <= 3 {
                0.4
            } else if d <= 10 {
                0.0
            } else if edge < 4 {
                0.23 * edge as f32
            } else if edge == 5 || (u == 13 && v > 20) {
                0.68
            } else {
                1.0
            }
        };
        for y in 0..N {
            for x in 0..N {
                let grain = (((x / 6 + 71 * y) * 317) % 19) as f32;
                let shade = (137. + height(x, y) * 90. + grain).min(255.) as u8;
                color.extend_from_slice(&[shade, shade, shade, (193. + 2. * grain) as u8]);
                let v = Vec3(
                    height(x - 1, y) - height(x + 1, y),
                    height(x, y - 1) - height(x, y + 1),
                    1.,
                )
                .normalize_or(Vec3::Z);
                for n in v.to_array() {
                    normal.push(((n + 1.) * 127.5 + 0.5) as u8);
                }
                normal.push(255);
            }
        }
        Self::new(N as u32, N as u32, color, normal).unwrap()
    }
}

pub(crate) fn fract(value: f32) -> f32 {
    if value.is_finite() {
        value - libm::floorf(value)
    } else {
        0.0
    }
}

pub(crate) fn mapped_uv(Vec2(u, v): Vec2, mapped: f32, [x, y, w, h]: [f32; 4]) -> Vec2 {
    if mapped <= 1.5 {
        Vec2(u, v)
    } else if mapped < 2.5 || (mapped > 3.5 && mapped < 4.5) {
        Vec2(x + fract(u) * w, y + fract(v) * h)
    } else {
        Vec2(x + u.clamp(0.0, 1.0) * w, y + v.clamp(0.0, 1.0) * h)
    }
}

pub(crate) fn linear(v: u8) -> f32 {
    let c = v as f32 / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        libm::powf((c + 0.055) / 1.055, 2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    #[test]
    fn aux_opacity_stays_linear_and_affects_the_cache_key() {
        let color = vec![255; 8];
        let normal = vec![255; 8];
        let aux = vec![0, 255, 0, 0, 128, 0, 255, 255];
        assert!(
            SurfaceMaps::new_with_aux(2, 1, color.clone(), normal.clone(), vec![0; 4]).is_err()
        );
        let base = SurfaceMaps::new(2, 1, color.clone(), normal.clone()).unwrap();
        let maps = SurfaceMaps::new_with_aux(2, 1, color, normal, aux.clone()).unwrap();
        assert_eq!(maps.aux(), Some(aux.as_slice()));
        assert_eq!(base.aux(), None);
        assert_eq!(base.opacity(Vec2::ZERO), 1.0);
        assert_ne!(base.key(), maps.key());
        assert_eq!(maps.opacity(Vec2(0.5, 0.5)), 0.5);
        assert_eq!(
            maps.emission(Vec2(0.5, 0.5)),
            Vec3(linear(128) * 0.5, 0.5, 0.5)
        );
    }

    #[test]
    fn interpolates_wrapped_srgb_in_linear_light() {
        let color = vec![255, 0, 0, 0, 0, 255, 0, 255];
        let normal = vec![128, 128, 255, 255, 128, 128, 255, 0];
        assert!(SurfaceMaps::new(1, 1, color.clone(), normal.clone()).is_err());
        let maps = SurfaceMaps::new(2, 1, color, normal).unwrap();
        let t = maps.sample(Vec2(0., 1.));
        assert_eq!(t.color, Vec3(0.5, 0.5, 0.));
        assert_eq!((t.roughness, t.metallic), (0.5, 0.5));
        assert!(t.normal.2 > 0.999);
        assert_eq!(maps.sample(Vec2(-0.25, 0.)).color, Vec3::Y);
        assert_ne!(maps.key(), 0);
    }
}
