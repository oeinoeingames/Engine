//! Host-only Blender interchange import. Runtime packages contain the converted data.
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

mod atlas;
mod gltf;
mod obj;
#[cfg(test)]
mod tests;

const MAX_INDICES: usize = 300_000;
const MAX_NODES: usize = 10_000;
const MAX_PARTS: usize = 4096;
const MAX_MATERIALS: usize = 1024;
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Imported {
    pub nodes: Vec<Node>,
    pub parts: Vec<Part>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
    pub atlas: Option<Atlas>,
    pub warnings: Vec<String>,
}

use engine::scene::model::{Material, Node, Part, Skin};

#[derive(Debug)]
pub struct Clip {
    pub name: String,
    pub tracks: Vec<Track>,
}

#[derive(Debug)]
pub struct Track {
    pub node: usize,
    pub property: String,
    pub interpolation: String,
    pub times: Vec<f32>,
    pub values: Vec<[f32; 4]>,
}

#[derive(Debug)]
pub struct Atlas {
    pub width: u32,
    pub height: u32,
    pub color: Vec<u8>,
    pub normal: Vec<u8>,
    pub aux: Vec<u8>,
}

pub fn load(root: &Path, path: &Path, max_texture: u32) -> Result<Imported> {
    ensure!(
        root.is_absolute() && path.is_absolute() && root.is_dir(),
        "model importer requires an absolute project root and source"
    );
    let root = root.canonicalize()?;
    let path = path.canonicalize()?;
    ensure!(path.starts_with(&root), "model source outside project");
    ensure!(path.is_file(), "model source must be a regular file");
    ensure!(
        (1..=8192).contains(&max_texture),
        "invalid texture size limit"
    );
    let mut files = SourceFiles {
        root: &root,
        bytes: 0,
    };
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let bytes = files.read(&path)?;
    let mut pending = match ext.to_ascii_lowercase().as_str() {
        "obj" => obj::read(&mut files, &path, &bytes),
        "gltf" | "glb" => gltf::read(&mut files, &path, &bytes),
        _ => bail!("expected a Blender-exported OBJ, glTF, or GLB"),
    }
    .with_context(|| format!("importing {}", path.display()))?;
    ensure!(
        !pending.model.parts.is_empty(),
        "model has no triangles in the selected scene. {}",
        pending.model.warnings.join(". ")
    );
    pending.finish(max_texture)?;
    Ok(pending.model)
}

#[derive(Default)]
struct Pending {
    model: Imported,
    surfaces: Vec<atlas::Surface>,
    materials: Vec<usize>,
    morph_bytes: usize,
}

impl Pending {
    fn add_part(&mut self, part: Part, material: usize) -> Result<()> {
        ensure!(
            self.model.parts.len() < MAX_PARTS,
            "too many mesh parts (limit {MAX_PARTS})"
        );
        self.model.parts.push(part);
        self.materials.push(material);
        Ok(())
    }

    fn finish(&mut self, limit: u32) -> Result<()> {
        self.model.atlas = atlas::build(&mut self.surfaces, limit, &mut self.model.warnings)?;
        for (part, &slot) in self.model.parts.iter_mut().zip(&self.materials) {
            let surface = &self.surfaces[slot];
            part.material = surface.material.clone();
            for uv in &mut part.uv {
                *uv = surface.map_uv(*uv);
                ensure!(uv.iter().all(|n| n.is_finite()), "nonfinite transformed UV");
            }
        }
        Ok(())
    }
}

struct SourceFiles<'a> {
    root: &'a Path,
    bytes: usize,
}

impl SourceFiles<'_> {
    fn resolve(&self, source: &Path, reference: &str) -> Result<PathBuf> {
        let reference = reference.replace('\\', "/");
        let relative = Path::new(&reference);
        ensure!(
            !reference.is_empty() && !reference.contains([':', '\0']) && relative.is_relative(),
            "asset reference must be a project-local relative path: {reference}"
        );
        let file = source
            .parent()
            .context("asset has no directory")?
            .join(relative)
            .canonicalize()
            .with_context(|| format!("missing model asset {reference}"))?;
        ensure!(
            file.starts_with(self.root),
            "model asset outside project: {reference}"
        );
        ensure!(file.is_file(), "model asset is not a file: {reference}");
        Ok(file)
    }

    fn read(&mut self, path: &Path) -> Result<Vec<u8>> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let metadata = file.metadata()?;
        let limit = MAX_FILE.min((MAX_SOURCE_BYTES - self.bytes) as u64);
        ensure!(
            metadata.is_file() && metadata.len() <= limit,
            "model source byte limit exceeded"
        );
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= limit,
            "model source byte limit exceeded"
        );
        self.bytes += bytes.len();
        Ok(bytes)
    }
}

fn identity_node(name: String) -> Node {
    Node {
        name,
        parent: None,
        translation: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
    }
}

fn triangle_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f64; 3] {
    let u: [f64; 3] = std::array::from_fn(|i| f64::from(b[i]) - f64::from(a[i]));
    let v: [f64; 3] = std::array::from_fn(|i| f64::from(c[i]) - f64::from(a[i]));
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

fn unit(n: [f64; 3]) -> Result<[f32; 3]> {
    let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
    ensure!(length.is_finite() && length > 0., "zero or invalid normal");
    Ok(n.map(|v| (v / length) as f32))
}

fn add(a: &mut [f64; 3], b: [f64; 3]) {
    for (a, b) in a.iter_mut().zip(b) {
        *a += b;
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Imported {
    /// Convert validated interchange channel names to closed runtime enums.
    pub fn cook(
        self,
        explicit_maps: bool,
    ) -> Result<(engine::scene::ModelData, Option<Atlas>, Vec<String>)> {
        use engine::scene::model as runtime;
        let mut clips = Vec::with_capacity(self.clips.len());
        for clip in self.clips {
            let mut tracks = Vec::with_capacity(clip.tracks.len());
            for track in clip.tracks {
                use runtime::{Interpolation, Property};
                let property = match track.property.as_str() {
                    "translation" => Property::Translation,
                    "rotation" => Property::Rotation,
                    "scale" => Property::Scale,
                    "weights" => Property::Weights,
                    _ => bail!("unsupported animation channel"),
                };
                let interpolation = match track.interpolation.as_str() {
                    "STEP" => Interpolation::Step,
                    "LINEAR" => Interpolation::Linear,
                    "CUBICSPLINE" => Interpolation::CubicSpline,
                    _ => bail!("unsupported animation interpolation"),
                };
                tracks.push(runtime::Track {
                    property,
                    interpolation,
                    node: track.node,
                    times: track.times,
                    values: track.values,
                });
            }
            clips.push(runtime::Clip {
                name: clip.name,
                tracks,
            });
        }
        let mut parts = self.parts;
        let mut warnings = self.warnings;
        let atlas = if explicit_maps {
            if self.atlas.is_some() {
                warnings.push("Project albedo/normal override the imported texture atlas".into());
            }
            for p in &mut parts {
                p.material.mapped = 1;
                p.material.rect = [0., 0., 1., 1.];
                p.material.albedo = [1.; 3];
                p.material.roughness = 1.;
                p.material.metallic = 1.;
                p.material.alpha_cutoff = 0.;
            }
            None
        } else {
            self.atlas
        };
        let data = runtime::ModelData {
            nodes: self.nodes,
            parts,
            skins: self.skins,
            clips,
        };
        data.validate().map_err(anyhow::Error::msg)?;
        Ok((data, atlas, warnings))
    }
}

pub fn describe(
    data: &engine::scene::ModelData,
    maps: Option<&Atlas>,
    warnings: &[String],
) -> serde_json::Value {
    use serde_json::json;
    json!({
        "nodes":data.nodes.len(),"parts":data.parts.len(),
        "colored_vertices":data.parts.iter().map(|p|p.colors.len()).sum::<usize>(),
        "morph_targets":data.parts.iter().map(|p|p.targets.len()).sum::<usize>(),
        "triangles":data.parts.iter().map(|p|p.indices.len()/3).sum::<usize>(),
        "vertices":data.parts.iter().map(|p|p.positions.len()).sum::<usize>(),
        "materials":data.parts.iter().map(|p|&p.material.name).collect::<std::collections::BTreeSet<_>>(),
        "skins":data.skins.iter().map(|s|json!({"name":s.name,"joints":s.joints.len()})).collect::<Vec<_>>(),
        "clips":data.clips.iter().map(|c|json!({"name":c.name,"duration":c.duration(),"tracks":c.tracks.len()})).collect::<Vec<_>>(),
        "atlas":maps.map(|a|json!({"width":a.width,"height":a.height,"bytes":a.color.len()*3})),
        "warnings":warnings
    })
}
