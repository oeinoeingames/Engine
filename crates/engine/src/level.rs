//! Versioned game content loaded through the same project-relative paths on every host.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::fmt;
use serde::{Deserialize, Serialize};

use crate::world::{Entity, World};

mod load;
mod transform;

pub use transform::WorldTransform;

pub const VERSION: u32 = 1;
pub type Properties = serde_json::Map<String, serde_json::Value>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub file: String,
    pub field: String,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.field, self.message)
    }
}

impl core::error::Error for Diagnostic {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneTarget {
    pub scene: String,
    pub spawn: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetEntry {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<ModelEnvironment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
}

/// Authored HDR settings used when a model is cooked from GLB.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEnvironment {
    pub path: String,
    #[serde(default = "default_environment_intensity")]
    pub intensity: f32,
    /// Rotation around the vertical axis, in degrees.
    #[serde(default)]
    pub yaw: f32,
}

fn default_environment_intensity() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    pub version: u32,
    pub start: SceneTarget,
    pub scenes: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefabs: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AssetEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    pub id: String,
    pub position: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub trigger: String,
    pub target: SceneTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneFile {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Properties::is_empty")]
    pub properties: Properties,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spawns: Vec<Spawn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

/// Instance transforms are local to the parent. Rotations are XYZ Euler radians.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectFile {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "Properties::is_empty")]
    pub properties: Properties,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabFile {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "Properties::is_empty")]
    pub properties: Properties,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Object {
    pub id: String,
    pub parent: Option<String>,
    pub kind: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    pub world_transform: WorldTransform,
    pub asset: Option<String>,
    pub properties: Properties,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scene {
    pub id: String,
    pub file: String,
    pub properties: Properties,
    pub objects: Vec<Object>,
    pub spawns: Vec<Spawn>,
    pub transitions: Vec<Transition>,
}

impl Scene {
    pub fn object(&self, id: &str) -> Option<&Object> {
        self.objects.iter().find(|object| object.id == id)
    }

    pub fn spawn(&self, id: &str) -> Option<&Spawn> {
        self.spawns.iter().find(|spawn| spawn.id == id)
    }

    pub fn transition(&self, trigger: &str) -> Option<&SceneTarget> {
        self.transitions
            .iter()
            .find(|transition| transition.trigger == trigger)
            .map(|transition| &transition.target)
    }

    /// Attach resolved authored objects to new world entities in file order.
    /// The map lets the caller link authored IDs to its game-specific components.
    pub fn spawn_into(&self, world: &mut World) -> BTreeMap<String, Entity> {
        self.objects
            .iter()
            .map(|object| {
                let entity = world.spawn();
                let _ = world.insert(entity, object.clone());
                (object.id.clone(), entity)
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct LevelProject {
    pub start: SceneTarget,
    index_file: String,
    index: ProjectFile,
    scenes: BTreeMap<String, Scene>,
}

impl LevelProject {
    /// Load an index and its scene and prefab files. The callback receives paths
    /// relative to the caller's content root, including the index's directory.
    pub fn load(
        index_file: &str,
        read: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, Vec<Diagnostic>> {
        load::project(index_file, read)
    }

    pub fn index(&self) -> &ProjectFile {
        &self.index
    }

    pub fn scene(&self, id: &str) -> Option<&Scene> {
        self.scenes.get(id)
    }

    pub fn asset(&self, id: &str) -> Option<&AssetEntry> {
        self.index.assets.iter().find(|asset| asset.id == id)
    }

    /// Resolve an index-relative path into a path for the original loader.
    pub fn content_path(&self, path: &str) -> String {
        content_path(&self.index_file, path)
    }

    /// Check runtime asset files after validating IDs and dependency graphs.
    /// Source assets are intentionally optional in runtime packages.
    pub fn validate_assets(
        &self,
        mut exists: impl FnMut(&str) -> bool,
    ) -> Result<(), Vec<Diagnostic>> {
        let diagnostics: Vec<_> = self
            .index
            .assets
            .iter()
            .enumerate()
            .filter_map(|(index, asset)| {
                let path = self.content_path(&asset.path);
                (!exists(&path)).then(|| Diagnostic {
                    file: self.index_file.clone(),
                    field: format!("assets[{index}].path"),
                    message: format!("missing asset file {path:?}"),
                })
            })
            .collect();
        if diagnostics.is_empty() {
            Ok(())
        } else {
            Err(diagnostics)
        }
    }
}

fn content_path(index_file: &str, path: &str) -> String {
    match index_file.rsplit_once('/') {
        Some((directory, _)) => format!("{directory}/{path}"),
        None => path.into(),
    }
}

#[cfg(test)]
mod tests;
