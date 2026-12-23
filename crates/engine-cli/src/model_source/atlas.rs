use super::{Atlas, Material};
use anyhow::{ensure, Context, Result};
use image::{ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::{io::Cursor, path::Path, sync::Arc};

const GUTTER: u32 = 2;
const MAX_DECODED: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Transform {
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    pub rotation: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            scale: [1.; 2],
            offset: [0.; 2],
            rotation: 0.,
        }
    }
}

impl Transform {
    fn apply(self, uv: [f32; 2]) -> [f32; 2] {
        let x = self.scale[0] * uv[0];
        let y = self.scale[1] * uv[1];
        let (s, c) = self.rotation.sin_cos();
        [
            c * x - s * y + self.offset[0],
            s * x + c * y + self.offset[1],
        ]
    }

    pub fn validate(self) -> Result<Self> {
        ensure!(
            self.scale
                .into_iter()
                .chain(self.offset)
                .chain([self.rotation])
                .all(|v| v.is_finite() && v.abs() <= 1e6),
            "invalid texture transform"
        );
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wrap {
    Repeat,
    Clamp,
    Mirror,
}

#[derive(Clone)]
pub(super) struct Binding {
    pub image: Arc<RgbaImage>,
    pub uv_set: u32,
    pub transform: Transform,
    pub wrap: [Wrap; 2],
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Scalar {
    Red,
    Green,
    Blue,
    Luma,
    InvertLuma,
    Shininess,
    Alpha,
}

impl Scalar {
    fn sample(self, p: [f32; 4]) -> f32 {
        let luma = || p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722;
        match self {
            Self::Red => p[0],
            Self::Green => p[1],
            Self::Blue => p[2],
            Self::Luma => luma(),
            Self::InvertLuma => 1. - luma(),
            Self::Shininess => (2. / (2. + luma() * 1000.)).sqrt(),
            Self::Alpha => p[3],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Normal {
    Tangent { strength: f32, flip_y: bool },
    Height { strength: f32, channel: Scalar },
}

#[derive(Default)]
pub(super) struct Surface {
    pub material: Material,
    pub base: Option<Binding>,
    pub roughness: Option<(Binding, Scalar)>,
    pub metallic: Option<(Binding, Scalar)>,
    pub normal: Option<(Binding, Normal)>,
    pub visibility: Option<(Binding, Scalar, f32)>,
    pub emission: Option<Binding>,
    pub opacity: Option<(Binding, Scalar)>,
    pub alpha_factor: Option<f32>,
    pub use_base_alpha: bool,
    geometry: Transform,
    mirrored: [bool; 2],
}

impl Surface {
    fn bindings(&self) -> impl Iterator<Item = &Binding> {
        [
            self.base.as_ref(),
            self.normal.as_ref().map(|(map, _)| map),
            self.visibility.as_ref().map(|(map, _, _)| map),
            self.roughness.as_ref().map(|(map, _)| map),
            self.metallic.as_ref().map(|(map, _)| map),
            self.emission.as_ref(),
            self.opacity.as_ref().map(|(map, _)| map),
        ]
        .into_iter()
        .flatten()
    }

    pub fn uv_set(&self) -> Option<u32> {
        self.bindings().next().map(|map| map.uv_set)
    }

    pub fn with_material(material: Material) -> Self {
        Self {
            material,
            ..Self::default()
        }
    }

    pub fn map_uv(&self, uv: [f32; 2]) -> [f32; 2] {
        let uv = self.geometry.apply(uv);
        std::array::from_fn(|i| if self.mirrored[i] { uv[i] * 0.5 } else { uv[i] })
    }

    fn prepare(&mut self, warnings: &mut Vec<String>) -> Option<[u32; 2]> {
        let Some(first) = self.bindings().next() else {
            return self
                .alpha_factor
                .filter(|&a| a < self.material.alpha_cutoff)
                .map(|_| {
                    self.material.mapped = 3;
                    [1, 1]
                });
        };
        let (uv_set, transform, wrap) = (first.uv_set, first.transform, first.wrap);
        let mixed_transform = self.bindings().any(|map| map.transform != transform);
        if self.bindings().any(|map| map.uv_set != uv_set) {
            warnings.push(format!(
                "{} uses multiple UV sets, using TEXCOORD_{uv_set} for the atlas",
                self.material.name
            ));
        }
        if self.bindings().any(|map| map.wrap != wrap)
            || (wrap[0] == Wrap::Clamp) != (wrap[1] == Wrap::Clamp)
        {
            warnings.push(format!(
                "{} mixes texture address modes, approximated in a shared atlas tile",
                self.material.name
            ));
        }
        if mixed_transform {
            warnings.push(format!(
                "{} uses different texture transforms, baked within one UV tile",
                self.material.name
            ));
        } else {
            self.geometry = transform;
            for map in [
                self.base.as_mut(),
                self.normal.as_mut().map(|(map, _)| map),
                self.visibility.as_mut().map(|(map, _, _)| map),
                self.roughness.as_mut().map(|(map, _)| map),
                self.metallic.as_mut().map(|(map, _)| map),
                self.emission.as_mut(),
                self.opacity.as_mut().map(|(map, _)| map),
            ]
            .into_iter()
            .flatten()
            {
                map.transform = Transform::default();
            }
        }
        self.material.mapped = if wrap == [Wrap::Clamp; 2] { 3 } else { 2 };
        if self.visibility.is_some() {
            // Keep RGB normal data untouched on tiles without an AO texture.
            self.material.mapped += 2;
        }
        self.mirrored = wrap.map(|mode| mode == Wrap::Mirror);

        let mut size = [1, 1];
        for map in self.bindings() {
            let multiplier = |axis: usize| {
                if mixed_transform {
                    map.transform.scale[axis].abs().clamp(1., 4.)
                } else {
                    1.
                }
            };
            size[0] = size[0].max((map.image.width() as f32 * multiplier(0)).ceil() as u32);
            size[1] = size[1].max((map.image.height() as f32 * multiplier(1)).ceil() as u32);
        }
        Some(std::array::from_fn(|i| {
            size[i] * if self.mirrored[i] { 2 } else { 1 }
        }))
    }

    fn pixel(&self, uv: [f32; 2]) -> [[u8; 4]; 3] {
        let uv = std::array::from_fn(|i| uv[i] * if self.mirrored[i] { 2. } else { 1. });
        let base = self
            .base
            .as_ref()
            .map_or([1.; 4], |map| map.sample(uv, true));
        let emission = self
            .emission
            .as_ref()
            .map_or([1.; 4], |map| map.sample(uv, true));
        let roughness = scalar(&self.roughness, uv);
        let metallic = scalar(&self.metallic, uv);
        let alpha = self.alpha_factor.map_or(1., |factor| {
            let base_alpha = if self.use_base_alpha { base[3] } else { 1. };
            factor * base_alpha * scalar(&self.opacity, uv)
        });
        let normal = self.normal.as_ref().map_or([0., 0., 1.], |(map, method)| {
            let n = match *method {
                Normal::Tangent { strength, flip_y } => {
                    let [x, y, z, _] = map.sample(uv, false);
                    [
                        (2. * x - 1.) * strength,
                        (2. * y - 1.) * strength * if flip_y { -1. } else { 1. },
                        2. * z - 1.,
                    ]
                }
                Normal::Height { strength, channel } => {
                    let [u, v] = uv;
                    let du = 1. / map.image.width() as f32;
                    let dv = 1. / map.image.height() as f32;
                    let h = |at| channel.sample(map.sample(at, false));
                    [
                        strength * (h([u - du, v]) - h([u + du, v])),
                        strength * (h([u, v - dv]) - h([u, v + dv])),
                        1.,
                    ]
                }
            };
            let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
            if len > 1e-8 {
                n.map(|v| v / len)
            } else {
                [0., 0., 1.]
            }
        });
        [
            [byte(base[0]), byte(base[1]), byte(base[2]), byte(roughness)],
            [
                byte(normal[0] * 0.5 + 0.5),
                byte(normal[1] * 0.5 + 0.5),
                byte(self.visibility.as_ref().map_or(
                    normal[2] * 0.5 + 0.5,
                    |(map, channel, strength)| {
                        1. - strength * (1. - channel.sample(map.sample(uv, false)))
                    },
                )),
                byte(metallic),
            ],
            [
                byte(emission[0]),
                byte(emission[1]),
                byte(emission[2]),
                byte(alpha),
            ],
        ]
    }
}

fn scalar(map: &Option<(Binding, Scalar)>, uv: [f32; 2]) -> f32 {
    map.as_ref()
        .map_or(1., |(map, c)| c.sample(map.sample(uv, false)))
}

fn byte(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255.).round() as u8
}

pub(super) fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

impl Binding {
    fn sample(&self, uv: [f32; 2], srgb: bool) -> [f32; 4] {
        let uv = self.transform.apply(uv);
        let size = [self.image.width() as i32, self.image.height() as i32];
        let coords = std::array::from_fn::<_, 2, _>(|i| {
            let normalized = match self.wrap[i] {
                Wrap::Clamp => uv[i].clamp(0., 1.),
                Wrap::Repeat => uv[i].rem_euclid(1.),
                Wrap::Mirror => 1. - (uv[i].rem_euclid(2.) - 1.).abs(),
            };
            normalized * size[i] as f32 - 0.5
        });
        let index = |i: usize, pos: i32| match self.wrap[i] {
            Wrap::Repeat => pos.rem_euclid(size[i]) as u32,
            Wrap::Clamp | Wrap::Mirror => pos.clamp(0, size[i] - 1) as u32,
        };
        let lo = coords.map(|n| n.floor() as i32);
        let f = std::array::from_fn::<_, 2, _>(|i| coords[i] - lo[i] as f32);
        let get = |dx, dy| {
            self.image
                .get_pixel(index(0, lo[0] + dx), index(1, lo[1] + dy))
                .0
        };
        let a = get(0, 0);
        if f[0] < 1e-4 && f[1] < 1e-4 {
            return a.map(|v| f32::from(v) / 255.);
        }
        let b = get(1, 0);
        let c = get(0, 1);
        let d = get(1, 1);
        std::array::from_fn(|i| {
            let color = srgb && i < 3;
            let decode = |v: u8| {
                let v = f32::from(v) / 255.;
                if color {
                    srgb_to_linear(v)
                } else {
                    v
                }
            };
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let top = mix(decode(a[i]), decode(b[i]), f[0]);
            let bottom = mix(decode(c[i]), decode(d[i]), f[0]);
            let v = mix(top, bottom, f[1]);
            if color {
                linear_to_srgb(v)
            } else {
                v
            }
        })
    }
}

#[derive(Default)]
pub(super) struct Images {
    bytes: usize,
}

impl Images {
    pub fn decode(
        &mut self,
        bytes: &[u8],
        path_hint: Option<&Path>,
        format: Option<ImageFormat>,
    ) -> Result<Arc<RgbaImage>> {
        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        if let Some(format) = format
            .or(reader.format())
            .or_else(|| path_hint.and_then(|p| ImageFormat::from_path(p).ok()))
        {
            reader.set_format(format);
        }
        let remaining = MAX_DECODED - self.bytes;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(remaining as u64);
        reader.limits(limits);
        let decoder = reader.into_decoder().context("reading texture encoding")?;
        let (w, h) = decoder.dimensions();
        let bytes = (w as u64) * (h as u64) * 4;
        ensure!(
            w > 0
                && h > 0
                && w <= 8192
                && h <= 8192
                && bytes <= remaining as u64
                && decoder.total_bytes() <= remaining as u64,
            "decoded texture exceeds the image budget"
        );
        let rgba = image::DynamicImage::from_decoder(decoder)
            .context("decoding texture")?
            .into_rgba8();
        self.bytes += bytes as usize;
        Ok(Arc::new(rgba))
    }
}

#[derive(Clone, Copy)]
struct Tile {
    index: usize,
    size: [u32; 2],
    origin: [u32; 2],
}

fn pack(tiles: &mut [Tile], limit: u32) -> Option<[u32; 2]> {
    let mut x = 0;
    let mut y = 0;
    let mut shelf = 0;
    let mut width = 0;
    for tile in tiles {
        let [w, h] = tile.size.map(|n| n + 2 * GUTTER);
        if x + w > limit {
            x = 0;
            y += shelf;
            shelf = 0;
        }
        if y + h > limit {
            return None;
        }
        tile.origin = [x + GUTTER, y + GUTTER];
        x += w;
        width = width.max(x);
        shelf = shelf.max(h);
    }
    Some([width, y + shelf])
}

pub(super) fn build(
    surfaces: &mut [Surface],
    limit: u32,
    warnings: &mut Vec<String>,
) -> Result<Option<Atlas>> {
    let mut tiles: Vec<_> = surfaces
        .iter_mut()
        .enumerate()
        .filter_map(|(index, surface)| {
            surface.prepare(warnings).map(|size| Tile {
                index,
                size,
                origin: [0; 2],
            })
        })
        .collect();
    if tiles.is_empty() {
        return Ok(None);
    }
    let limit = limit.min(4096);
    ensure!(
        limit > 2 * GUTTER,
        "atlas limit is too small for texture gutters"
    );
    let interior = limit - 2 * GUTTER;
    let mut reduced = false;
    for tile in &mut tiles {
        let max = tile.size[0].max(tile.size[1]);
        if max > interior {
            reduced = true;
            tile.size = tile.size.map(|n| ((n * interior) / max).max(1));
        }
    }
    tiles.sort_by_key(|tile| std::cmp::Reverse((tile.size[1], tile.size[0])));
    let [width, height] = loop {
        if let Some(dimensions) = pack(&mut tiles, limit) {
            break dimensions;
        }
        ensure!(
            tiles.iter().any(|tile| tile.size != [1; 2]),
            "material tiles do not fit within the atlas limit"
        );
        reduced = true;
        for tile in &mut tiles {
            tile.size = tile.size.map(|n| n.div_ceil(2));
        }
    };
    if reduced {
        warnings.push(format!(
            "texture tiles downscaled to fit the {limit}px atlas limit"
        ));
    }
    let len = (width * height * 4) as usize;
    let mut atlas = Atlas {
        width,
        height,
        color: vec![255; len],
        normal: vec![255; len],
        aux: vec![255; len],
    };
    for tile in tiles {
        let [x, y] = tile.origin;
        let [w, h] = tile.size;
        let surface = &mut surfaces[tile.index];
        surface.material.rect = [
            x as f32 / width as f32,
            y as f32 / height as f32,
            w as f32 / width as f32,
            h as f32 / height as f32,
        ];
        for row in 0..h {
            for col in 0..w {
                let uv = [(col as f32 + 0.5) / w as f32, (row as f32 + 0.5) / h as f32];
                let [color, normal, aux] = surface.pixel(uv);
                let i = (((y + row) * width + x + col) * 4) as usize;
                atlas.color[i..i + 4].copy_from_slice(&color);
                atlas.normal[i..i + 4].copy_from_slice(&normal);
                atlas.aux[i..i + 4].copy_from_slice(&aux);
            }
        }
        for plane in [&mut atlas.color, &mut atlas.normal, &mut atlas.aux] {
            for row in y - GUTTER..y + h + GUTTER {
                for col in x - GUTTER..x + w + GUTTER {
                    if (y..y + h).contains(&row) && (x..x + w).contains(&col) {
                        continue;
                    }
                    let source =
                        ((row.clamp(y, y + h - 1) * width + col.clamp(x, x + w - 1)) * 4) as usize;
                    let target = ((row * width + col) * 4) as usize;
                    plane.copy_within(source..source + 4, target);
                }
            }
        }
    }
    Ok(Some(atlas))
}
