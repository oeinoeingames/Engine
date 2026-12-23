use super::{float, floats, full_name, split_statement, words, Statements};
use crate::model_source::{
    atlas::{Binding, Images, Normal, Scalar, Surface, Transform, Wrap},
    Material, Pending, SourceFiles, MAX_MATERIALS,
};
use anyhow::{bail, ensure, Context, Result};
use image::RgbaImage;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MapKind {
    Base,
    Roughness,
    Metal,
    Emission,
    Alpha,
    InvertedAlpha,
    Normal,
    Bump,
    Occlusion,
    Shine,
    Specular,
}

struct Map {
    path: String,
    transform: Transform,
    clamp: bool,
    channel: Option<Scalar>,
    bump: f32,
}

#[derive(Default)]
struct Definition {
    from: PathBuf,
    diffuse: Option<[f32; 3]>,
    specular: Option<[f32; 3]>,
    emission: Option<[f32; 3]>,
    roughness: Option<f32>,
    shine: Option<f32>,
    metallic: Option<f32>,
    alpha: Option<f32>,
    maps: HashMap<MapKind, Map>,
    unsupported: HashSet<String>,
}

pub(super) struct Libraries {
    definitions: HashMap<String, Definition>,
    slots: HashMap<String, usize>,
    decoder: Images,
    textures: HashMap<PathBuf, Arc<RgbaImage>>,
}

impl Libraries {
    pub fn new() -> Self {
        Self {
            definitions: HashMap::new(),
            slots: HashMap::new(),
            decoder: Images::default(),
            textures: HashMap::new(),
        }
    }

    pub fn read(
        &mut self,
        files: &mut SourceFiles<'_>,
        file: &Path,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        let bytes = files.read(file)?;
        let mut name = String::new();
        for statement in Statements::new(&bytes)? {
            let (line, statement) = statement?;
            let (kind, args) = split_statement(&statement);
            if kind.is_empty() {
                continue;
            }
            let loc = || format!("{}:{line} ({kind})", file.display());
            if kind == "newmtl" {
                name = full_name(args).with_context(loc)?;
                ensure!(!name.is_empty(), "{}: missing material name", loc());
                ensure!(
                    self.definitions.len() < MAX_MATERIALS,
                    "too many OBJ materials"
                );
                let definition = Definition {
                    from: file.to_owned(),
                    ..Definition::default()
                };
                if self.definitions.insert(name.clone(), definition).is_some() {
                    warnings.push(format!(
                        "duplicate MTL material {name}, using its last definition"
                    ));
                }
                continue;
            }
            let material = self
                .definitions
                .get_mut(&name)
                .with_context(|| format!("{}: statement before newmtl", loc()))?;
            let mut fields = args.split_ascii_whitespace();
            let mut scalar = || float(fields.next().context("missing scalar")?);
            match kind {
                "Kd" => material.diffuse = Some(floats(&mut fields).with_context(loc)?),
                "Ks" => material.specular = Some(floats(&mut fields).with_context(loc)?),
                "Ke" => material.emission = Some(floats(&mut fields).with_context(loc)?),
                "Ns" => material.shine = Some(scalar().with_context(loc)?),
                "Pr" => material.roughness = Some(scalar().with_context(loc)?),
                "Pm" => material.metallic = Some(scalar().with_context(loc)?),
                "d" => {
                    let field = fields.next().context("missing MTL dissolve factor")?;
                    let value = if field == "-halo" {
                        material.unsupported.insert("d -halo".into());
                        fields.next().context("missing MTL halo dissolve factor")?
                    } else {
                        field
                    };
                    material.alpha = Some(float(value).with_context(loc)?);
                }
                "Tr" => material.alpha = Some(1. - scalar().with_context(loc)?),
                // Common Blender defaults do not carry extra PBR information.
                "Ka" | "illum" => {}
                "Ni" => {
                    if !matches!(scalar().with_context(loc)?, 1. | 1.5) {
                        material.unsupported.insert(kind.to_owned());
                    }
                }
                "Ps" | "Pc" | "aniso" | "Pt" => {
                    if scalar().with_context(loc)? != 0. {
                        material.unsupported.insert(kind.to_owned());
                    }
                }
                "Pcr" | "anisor" => {
                    // Relevant only when clearcoat or anisotropy is enabled.
                    scalar().with_context(loc)?;
                }
                _ => {
                    let slot = match kind.to_ascii_lowercase().as_str() {
                        "map_kd" => Some(MapKind::Base),
                        "map_ao" | "map_occlusion" => Some(MapKind::Occlusion),
                        "map_pr" => Some(MapKind::Roughness),
                        "map_pm" => Some(MapKind::Metal),
                        "map_ke" => Some(MapKind::Emission),
                        "map_d" => Some(MapKind::Alpha),
                        "map_tr" => Some(MapKind::InvertedAlpha),
                        "norm" | "map_norm" | "map_kn" | "map_normal" => Some(MapKind::Normal),
                        "bump" | "map_bump" => Some(MapKind::Bump),
                        "map_ns" => Some(MapKind::Shine),
                        "map_ks" => Some(MapKind::Specular),
                        _ => None,
                    };
                    if let Some(slot) = slot {
                        let map = parse_map(args, &mut material.unsupported).with_context(loc)?;
                        if material.maps.insert(slot, map).is_some() {
                            warnings.push(format!(
                                "{name} contains multiple {kind} maps, using the last one"
                            ));
                        }
                    } else {
                        material.unsupported.insert(kind.to_owned());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn surface(
        &mut self,
        files: &mut SourceFiles<'_>,
        pending: &mut Pending,
        name: &str,
    ) -> Result<usize> {
        if let Some(&slot) = self.slots.get(name) {
            return Ok(slot);
        }
        let mut surface = Surface::default();
        if !name.is_empty() {
            let def = self
                .definitions
                .remove(name)
                .with_context(|| format!("OBJ uses undefined material {name}"))?;
            let clamp = |v: f32| v.clamp(0., 1.);
            let shiny = |v: f32| (2. / (2. + v.max(0.))).sqrt();
            surface.material = Material {
                name: name.to_owned(),
                albedo: def
                    .diffuse
                    .unwrap_or_else(|| {
                        if def.maps.contains_key(&MapKind::Base) {
                            [1.; 3]
                        } else {
                            [0.8; 3]
                        }
                    })
                    .map(clamp),
                roughness: def
                    .roughness
                    .map(clamp)
                    .or_else(|| def.shine.map(shiny))
                    .unwrap_or(1.),
                metallic: def
                    .metallic
                    .map(clamp)
                    .unwrap_or_else(|| f32::from(def.maps.contains_key(&MapKind::Metal))),
                emission: def
                    .emission
                    .unwrap_or_else(|| {
                        if def.maps.contains_key(&MapKind::Emission) {
                            [1.; 3]
                        } else {
                            [0.; 3]
                        }
                    })
                    .map(|v| v.max(0.)),
                ..Material::default()
            };
            let mut unsupported: Vec<_> = def.unsupported.iter().collect();
            unsupported.sort();
            for statement in unsupported {
                pending
                    .model
                    .warnings
                    .push(format!("{name}: unsupported MTL feature {statement}"));
            }
            if def.specular.is_some_and(|v| v != [0.5; 3]) {
                pending.model.warnings.push(format!("{name}: MTL Ks specular color is approximated by the fixed dielectric response"));
            }

            let mut read = |kind| -> Result<Option<(Binding, &Map)>> {
                let Some(map) = def.maps.get(&kind) else {
                    return Ok(None);
                };
                let path = files.resolve(&def.from, &map.path)?;
                let image = if let Some(image) = self.textures.get(&path) {
                    Arc::clone(image)
                } else {
                    let bytes = files.read(&path)?;
                    let image = self
                        .decoder
                        .decode(&bytes, Some(&path), None)
                        .with_context(|| format!("MTL texture {}", path.display()))?;
                    self.textures.insert(path, Arc::clone(&image));
                    image
                };
                let binding = Binding {
                    image,
                    uv_set: 0,
                    transform: map.transform,
                    wrap: [if map.clamp { Wrap::Clamp } else { Wrap::Repeat }; 2],
                };
                Ok(Some((binding, map)))
            };
            surface.base = read(MapKind::Base)?.map(|(binding, _)| binding);
            let surface_map = |map: Option<(Binding, &Map)>, channel| {
                map.map(|(binding, map)| (binding, map.channel.unwrap_or(channel)))
            };
            surface.visibility = surface_map(read(MapKind::Occlusion)?, Scalar::Red)
                .map(|(map, channel)| (map, channel, 1.));
            surface.roughness = if let Some(map) = read(MapKind::Roughness)? {
                surface.material.roughness = def.roughness.map(clamp).unwrap_or(1.);
                surface_map(Some(map), Scalar::Luma)
            } else if let Some((binding, _)) = read(MapKind::Shine)? {
                surface.material.roughness = 1.;
                Some((binding, Scalar::Shininess))
            } else if let Some((binding, _)) = read(MapKind::Specular)? {
                pending.model.warnings.push(format!(
                    "{name}: MTL map_Ks approximated as inverse grayscale roughness"
                ));
                Some((binding, Scalar::InvertLuma))
            } else {
                None
            };
            surface.metallic = surface_map(read(MapKind::Metal)?, Scalar::Luma);
            surface.emission = read(MapKind::Emission)?.map(|(binding, _)| binding);
            surface.use_base_alpha = true;
            surface.opacity = if let Some((binding, map)) = read(MapKind::Alpha)? {
                let same_binding = surface.base.as_ref().is_some_and(|base| {
                    Arc::ptr_eq(&base.image, &binding.image)
                        && base.transform == binding.transform
                        && base.wrap == binding.wrap
                });
                let channel = map.channel.unwrap_or_else(|| {
                    if same_binding && binding.image.pixels().any(|p| p[3] != 255) {
                        Scalar::Alpha
                    } else {
                        Scalar::Luma
                    }
                });
                if same_binding && channel == Scalar::Alpha {
                    surface.use_base_alpha = false;
                }
                Some((binding, channel))
            } else {
                read(MapKind::InvertedAlpha)?.map(|(binding, _)| (binding, Scalar::InvertLuma))
            };
            surface.normal = if let Some((binding, map)) = read(MapKind::Normal)? {
                Some((
                    binding,
                    Normal::Tangent {
                        strength: map.bump,
                        flip_y: true,
                    },
                ))
            } else if let Some((binding, map)) = read(MapKind::Bump)? {
                let normal = if map.channel.is_none() && looks_like_normal(&binding.image) {
                    pending.model.warnings.push(format!(
                        "{name}: RGB bump map interpreted as a tangent-space normal"
                    ));
                    Normal::Tangent {
                        strength: map.bump,
                        flip_y: true,
                    }
                } else {
                    Normal::Height {
                        strength: map.bump,
                        channel: map.channel.unwrap_or(Scalar::Luma),
                    }
                };
                Some((binding, normal))
            } else {
                None
            };
            let alpha = def.alpha.map(clamp).unwrap_or(1.);
            if alpha < 1.
                || surface.opacity.is_some()
                || surface
                    .base
                    .as_ref()
                    .is_some_and(|map| map.image.pixels().any(|p| p[3] != 255))
            {
                surface.material.alpha_cutoff = 0.5;
                surface.alpha_factor = Some(alpha);
                pending.model.warnings.push(format!(
                    "{name}: MTL opacity approximated with a 0.5 cutout"
                ));
            }
            for (a, b) in [
                (MapKind::Roughness, MapKind::Shine),
                (MapKind::Roughness, MapKind::Specular),
                (MapKind::Shine, MapKind::Specular),
                (MapKind::Alpha, MapKind::InvertedAlpha),
                (MapKind::Normal, MapKind::Bump),
            ] {
                if def.maps.contains_key(&a) && def.maps.contains_key(&b) {
                    pending
                        .model
                        .warnings
                        .push(format!("{name}: {b:?} map superseded by {a:?}"));
                }
            }
        }
        let slot = pending.surfaces.len();
        pending.surfaces.push(surface);
        self.slots.insert(name.to_owned(), slot);
        Ok(slot)
    }
}

fn looks_like_normal(image: &RgbaImage) -> bool {
    let mut count = 0;
    let mut blue = 0;
    for p in image.pixels().step_by((image.len() / 4 / 256).max(1)) {
        count += 1;
        if p[2] > p[0].saturating_add(20) && p[2] > p[1].saturating_add(20) {
            blue += 1;
        }
    }
    blue * 4 > count * 3
}

fn parse_map(input: &str, unsupported: &mut HashSet<String>) -> Result<Map> {
    let words = words(input)?;
    let mut fields = words.iter().map(String::as_str).peekable();
    let mut scale = [1.; 3];
    let mut offset = [0.; 3];
    let mut clamp = false;
    let mut channel = None;
    let mut bump = 1.;
    while fields.peek().is_some_and(|word| word.starts_with('-')) {
        let key = fields.next().unwrap();
        match key {
            "-s" | "-o" | "-t" => {
                let mut values = if key == "-s" { [1.; 3] } else { [0.; 3] };
                values[0] = float(fields.next().context("texture option missing value")?)?;
                for value in &mut values[1..] {
                    let Some(number) = fields.peek().and_then(|v| v.parse::<f32>().ok()) else {
                        break;
                    };
                    ensure!(number.is_finite(), "nonfinite texture option");
                    *value = number;
                    fields.next();
                }
                match key {
                    "-s" => scale = values,
                    "-o" => offset = values,
                    _ => {
                        unsupported.insert(key.into());
                    }
                }
                if values[2] != if key == "-s" { 1. } else { 0. } {
                    unsupported.insert(format!("{key} W"));
                }
            }
            "-clamp" => {
                clamp = match fields.next() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => bail!("invalid -clamp texture value"),
                }
            }
            "-bm" => {
                bump = float(fields.next().context("missing bump strength")?)?.clamp(-128., 128.)
            }
            "-imfchan" => {
                channel = Some(match fields.next() {
                    Some("r") => Scalar::Red,
                    Some("g") => Scalar::Green,
                    Some("b") => Scalar::Blue,
                    Some("a" | "m") => Scalar::Alpha,
                    Some("l") => Scalar::Luma,
                    Some("z") => {
                        unsupported.insert("-imfchan z".into());
                        Scalar::Luma
                    }
                    _ => bail!("invalid -imfchan texture value"),
                });
            }
            "-mm" => {
                for _ in 0..2 {
                    float(fields.next().context("missing -mm texture value")?)?;
                }
                unsupported.insert(key.into());
            }
            "-blendu" | "-blendv" | "-boost" | "-texres" | "-type" | "-cc" | "-colorspace" => {
                fields.next().context("texture option missing value")?;
                unsupported.insert(key.into());
            }
            _ => bail!("unknown MTL texture option {key}"),
        }
    }
    let path = fields.collect::<Vec<_>>().join(" ");
    ensure!(!path.is_empty(), "missing texture path");
    let transform = Transform {
        scale: [scale[0], scale[1]],
        // Convert the bottom-origin MTL offset along with the OBJ texture coordinates.
        offset: [offset[0], 1. - scale[1] - offset[1]],
        rotation: 0.,
    }
    .validate()?;
    Ok(Map {
        path,
        transform,
        clamp,
        channel,
        bump,
    })
}
