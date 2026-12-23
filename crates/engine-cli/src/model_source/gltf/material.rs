use super::validation::{uri_bytes, view_bytes};
use crate::model_source::{
    atlas::{Binding, Images, Normal, Scalar, Surface, Transform, Wrap},
    Material, Pending, SourceFiles, MAX_MATERIALS,
};
use ::gltf::{
    image::Source,
    material::AlphaMode,
    texture::{self, WrappingMode},
};
use anyhow::{ensure, Context, Result};
use image::{ImageFormat, RgbaImage};
use std::{collections::HashMap, path::Path, sync::Arc};

pub(super) struct Materials<'a, 'root> {
    source: &'a Path,
    buffers: &'a [Vec<u8>],
    files: &'a mut SourceFiles<'root>,
    slots: HashMap<Option<usize>, usize>,
    images: HashMap<usize, Arc<RgbaImage>>,
    decoder: Images,
}

impl<'a, 'root> Materials<'a, 'root> {
    pub fn new(
        source: &'a Path,
        buffers: &'a [Vec<u8>],
        files: &'a mut SourceFiles<'root>,
    ) -> Self {
        Self {
            source,
            buffers,
            files,
            slots: HashMap::new(),
            images: HashMap::new(),
            decoder: Images::default(),
        }
    }

    pub fn surface(
        &mut self,
        material: ::gltf::Material<'_>,
        pending: &mut Pending,
    ) -> Result<usize> {
        if let Some(&slot) = self.slots.get(&material.index()) {
            return Ok(slot);
        }
        ensure!(self.slots.len() < MAX_MATERIALS, "too many glTF materials");
        let pbr = material.pbr_metallic_roughness();
        let name = material.name().map_or_else(
            || {
                material
                    .index()
                    .map_or_else(|| "Default".into(), |index| format!("Material {index}"))
            },
            str::to_owned,
        );
        let [r, g, b, alpha] = pbr.base_color_factor();
        let strength = material.emissive_strength().unwrap_or(1.);
        let emission = material.emissive_factor().map(|n| n * strength);
        let roughness = pbr.roughness_factor();
        let metallic = pbr.metallic_factor();
        ensure!(
            [r, g, b, alpha, roughness, metallic]
                .into_iter()
                .all(|x| (0. ..=1.).contains(&x))
                && emission.into_iter().all(|x| x.is_finite() && x >= 0.)
                && strength.is_finite()
                && strength >= 0.,
            "invalid glTF material factors"
        );
        let mut surface = Surface::with_material(Material {
            name: name.clone(),
            albedo: [r, g, b],
            roughness,
            metallic,
            emission,
            ..Material::default()
        });
        surface.base = pbr
            .base_color_texture()
            .map(|info| self.info(info, pending))
            .transpose()?;
        if let Some(info) = pbr.metallic_roughness_texture() {
            let binding = self.info(info, pending)?;
            surface.roughness = Some((binding.clone(), Scalar::Green));
            surface.metallic = Some((binding, Scalar::Blue));
        }
        if let Some(info) = material.normal_texture() {
            let strength = info.scale();
            ensure!(
                strength.is_finite() && strength.abs() <= 128.,
                "invalid glTF normal strength"
            );
            let transform = info.extension_value("KHR_texture_transform");
            let (transform, uv_set) = texture_transform(transform, info.tex_coord())?;
            surface.normal = Some((
                self.binding(info.texture(), uv_set, transform, pending)?,
                Normal::Tangent {
                    strength,
                    flip_y: false,
                },
            ));
        }
        surface.emission = material
            .emissive_texture()
            .map(|info| self.info(info, pending))
            .transpose()?;
        if let Some(info) = material.occlusion_texture() {
            let strength = info.strength();
            ensure!(
                (0.0..=1.0).contains(&strength),
                "invalid glTF occlusion strength"
            );
            if strength > 0. {
                let transform = info.extension_value("KHR_texture_transform");
                let (transform, uv_set) = texture_transform(transform, info.tex_coord())?;
                surface.visibility = Some((
                    self.binding(info.texture(), uv_set, transform, pending)?,
                    Scalar::Red,
                    strength,
                ));
            }
        }
        match material.alpha_mode() {
            AlphaMode::Opaque => {}
            AlphaMode::Mask | AlphaMode::Blend => {
                let cutoff = material.alpha_cutoff().unwrap_or(0.5);
                ensure!((0. ..=1.).contains(&cutoff), "invalid glTF alpha cutoff");
                surface.material.alpha_cutoff = cutoff;
                surface.alpha_factor = Some(alpha);
                surface.use_base_alpha = true;
                if material.alpha_mode() == AlphaMode::Blend {
                    pending.model.warnings.push(format!(
                        "{name}: glTF alpha blend approximated with a {cutoff} cutout"
                    ));
                }
            }
        }
        let slot = pending.surfaces.len();
        pending.surfaces.push(surface);
        self.slots.insert(material.index(), slot);
        Ok(slot)
    }

    fn info(&mut self, info: texture::Info<'_>, pending: &mut Pending) -> Result<Binding> {
        let mut uv_set = info.tex_coord();
        let mut transform = Transform::default();
        if let Some(mapping) = info.texture_transform() {
            uv_set = mapping.tex_coord().unwrap_or(uv_set);
            transform = Transform {
                scale: mapping.scale(),
                offset: mapping.offset(),
                rotation: mapping.rotation(),
            }
            .validate()?;
        }
        self.binding(info.texture(), uv_set, transform, pending)
    }

    fn binding(
        &mut self,
        texture: texture::Texture<'_>,
        uv_set: u32,
        transform: Transform,
        pending: &mut Pending,
    ) -> Result<Binding> {
        let image = texture.source();
        let image = if let Some(cached) = self.images.get(&image.index()) {
            Arc::clone(cached)
        } else {
            let data;
            let (bytes, format, path) = match image.source() {
                Source::View { view, mime_type } => {
                    let data = view_bytes(&view, self.buffers)
                        .context("embedded glTF image range missing")?;
                    (data, ImageFormat::from_mime_type(mime_type), None)
                }
                Source::Uri { uri, mime_type } => {
                    let (bytes, embedded_mime) = uri_bytes(self.files, self.source, uri)?;
                    data = bytes;
                    (
                        data.as_slice(),
                        mime_type
                            .or(embedded_mime)
                            .and_then(ImageFormat::from_mime_type),
                        (!uri.starts_with("data:")).then(|| Path::new(uri)),
                    )
                }
            };
            let decoded = self
                .decoder
                .decode(bytes, path, format)
                .with_context(|| format!("glTF image {}", image.index()))?;
            self.images.insert(image.index(), Arc::clone(&decoded));
            decoded
        };
        let sampler = texture.sampler();
        if sampler.mag_filter() == Some(texture::MagFilter::Nearest)
            || matches!(
                sampler.min_filter(),
                Some(
                    texture::MinFilter::Nearest
                        | texture::MinFilter::NearestMipmapNearest
                        | texture::MinFilter::NearestMipmapLinear
                )
            )
        {
            let message = format!(
                "glTF texture {} nearest filtering approximated by atlas linear filtering",
                texture.index()
            );
            if !pending.model.warnings.contains(&message) {
                pending.model.warnings.push(message);
            }
        }
        let wrap = [sampler.wrap_s(), sampler.wrap_t()].map(|mode| match mode {
            WrappingMode::ClampToEdge => Wrap::Clamp,
            WrappingMode::MirroredRepeat => Wrap::Mirror,
            WrappingMode::Repeat => Wrap::Repeat,
        });
        Ok(Binding {
            image,
            uv_set,
            transform,
            wrap,
        })
    }
}

fn texture_transform(value: Option<&serde_json::Value>, uv_set: u32) -> Result<(Transform, u32)> {
    let Some(value) = value else {
        return Ok((Transform::default(), uv_set));
    };
    let vector = |key, default| -> Result<[f32; 2]> {
        let Some(value) = value.get(key) else {
            return Ok(default);
        };
        let list = value
            .as_array()
            .context("invalid texture transform vector")?;
        ensure!(list.len() == 2, "invalid texture transform vector size");
        Ok([
            list[0]
                .as_f64()
                .context("invalid texture transform value")? as f32,
            list[1]
                .as_f64()
                .context("invalid texture transform value")? as f32,
        ])
    };
    let rotation = value
        .get("rotation")
        .map_or(Ok(0.), |v| v.as_f64().context("invalid texture rotation"))?
        as f32;
    let coordinate = value.get("texCoord").map_or(Ok(uv_set), |v| {
        Ok::<_, anyhow::Error>(u32::try_from(
            v.as_u64().context("invalid texture UV set")?,
        )?)
    })?;
    let transform = Transform {
        scale: vector("scale", [1.; 2])?,
        offset: vector("offset", [0.; 2])?,
        rotation,
    }
    .validate()?;
    Ok((transform, coordinate))
}
