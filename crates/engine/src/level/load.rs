use super::*;
use alloc::{collections::BTreeSet, string::ToString, vec};
use serde::de::DeserializeOwned;

type Edges<'a> = BTreeMap<&'a str, Vec<Edge<'a>>>;

struct Edge<'a> {
    target: &'a str,
    file: &'a str,
    field: String,
}

struct Loader<F> {
    read: F,
    errors: Vec<Diagnostic>,
}

impl<F: FnMut(&str) -> Option<Vec<u8>>> Loader<F> {
    fn error(&mut self, file: &str, field: &str, message: impl Into<String>) {
        self.errors.push(Diagnostic {
            file: file.into(),
            field: field.into(),
            message: message.into(),
        });
    }

    fn read<T: DeserializeOwned>(
        &mut self,
        file: &str,
        reference: Option<(&str, &str)>,
    ) -> Option<T> {
        let Some(bytes) = (self.read)(file) else {
            let (source, field) = reference.unwrap_or((file, "$"));
            self.error(source, field, format!("cannot read file {file:?}"));
            return None;
        };
        match serde_json::from_slice(&bytes) {
            Ok(document) => Some(document),
            Err(error) => {
                self.error(file, "$", error.to_string());
                None
            }
        }
    }

    fn version(&mut self, file: &str, version: u32) {
        if version != VERSION {
            self.error(
                file,
                "version",
                format!("unsupported version {version}; expected {VERSION}"),
            );
        }
    }

    fn id<'a>(&mut self, unique: &mut BTreeSet<&'a str>, file: &str, field: &str, id: &'a str) {
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            || matches!(id, "." | "..")
        {
            self.error(file, field, format!("invalid ID {id:?}"));
        } else if !unique.insert(id) {
            self.error(file, field, format!("duplicate ID {id:?}"));
        }
    }

    fn path(&mut self, file: &str, field: &str, path: &str) -> bool {
        let valid = !path.split('/').any(|segment| {
            matches!(segment, "" | "." | "..")
                || segment.ends_with(['.', ' '])
                || segment
                    .chars()
                    .any(|c| c.is_control() || r#"\:*?"<>|"#.contains(c))
        });
        if !valid {
            self.error(
                file,
                field,
                format!("invalid relative content path {path:?}"),
            );
        }
        valid
    }

    fn files<T: DeserializeOwned>(
        &mut self,
        index: &str,
        field: &str,
        entries: &[FileEntry],
    ) -> BTreeMap<String, (String, T)> {
        let mut ids = BTreeSet::new();
        let mut result = BTreeMap::new();
        for (i, entry) in entries.iter().enumerate() {
            self.id(&mut ids, index, &format!("{field}[{i}].id"), &entry.id);
            let field = format!("{field}[{i}].path");
            if self.path(index, &field, &entry.path) {
                let path = content_path(index, &entry.path);
                if let Some(document) = self.read(&path, Some((index, &field))) {
                    result.entry(entry.id.clone()).or_insert((path, document));
                }
            }
        }
        result
    }

    fn target(
        &mut self,
        file: &str,
        field: &str,
        target: &SceneTarget,
        scenes: &BTreeMap<String, (String, SceneFile)>,
    ) {
        match scenes.get(&target.scene) {
            None => self.error(
                file,
                &format!("{field}.scene"),
                format!("unknown scene {:?}", target.scene),
            ),
            Some((_, scene)) if !scene.spawns.iter().any(|spawn| spawn.id == target.spawn) => self
                .error(
                    file,
                    &format!("{field}.spawn"),
                    format!(
                        "unknown spawn {:?} in scene {:?}",
                        target.spawn, target.scene
                    ),
                ),
            _ => {}
        }
    }

    // Validate every edge, then walk dependencies iteratively so deep authored
    // hierarchies do not consume the runtime stack.
    fn dependency_order<'a>(&mut self, edges: &Edges<'a>, kind: &str) -> Vec<&'a str> {
        let mut active = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut ordered = Vec::new();
        for root in edges.keys().copied() {
            if visited.contains(root) {
                continue;
            }
            active.insert(root);
            let mut stack = vec![(root, edges[root].iter())];
            while let Some((id, children)) = stack.last_mut() {
                if let Some(edge) = children.next() {
                    if active.contains(edge.target) {
                        self.error(
                            edge.file,
                            &edge.field,
                            format!("{kind} cycle at {:?}", edge.target),
                        );
                    } else if !edges.contains_key(edge.target) {
                        self.error(
                            edge.file,
                            &edge.field,
                            format!("unknown {kind} {:?}", edge.target),
                        );
                    } else if !visited.contains(edge.target) {
                        active.insert(edge.target);
                        stack.push((edge.target, edges[edge.target].iter()));
                    }
                } else {
                    active.remove(id);
                    visited.insert(*id);
                    ordered.push(*id);
                    stack.pop();
                }
            }
        }
        ordered
    }

    fn finite(&mut self, file: &str, field: &str, values: [f32; 3]) {
        if values.iter().any(|value| !value.is_finite()) {
            self.error(file, field, "transform values must be finite");
        }
    }

    fn object(&mut self, file: &str, field: &str, data: &ObjectFile, assets: &Edges<'_>) {
        let field = |name| {
            if field.is_empty() {
                String::from(name)
            } else {
                format!("{field}.{name}")
            }
        };
        for (name, values) in [
            ("position", data.position),
            ("rotation", data.rotation),
            ("scale", data.scale),
        ] {
            if let Some(values) = values {
                self.finite(file, &field(name), values);
            }
        }
        if let Some(asset) = data
            .asset
            .as_ref()
            .filter(|asset| !assets.contains_key(asset.as_str()))
        {
            self.error(file, &field("asset"), format!("unknown asset {asset:?}"));
        }
    }
}

impl From<&PrefabFile> for ObjectFile {
    fn from(prefab: &PrefabFile) -> Self {
        Self {
            kind: prefab.kind.clone(),
            position: prefab.position,
            rotation: prefab.rotation,
            scale: prefab.scale,
            asset: prefab.asset.clone(),
            properties: prefab.properties.clone(),
            ..Self::default()
        }
    }
}

fn resolve(object: &ObjectFile, inherited: Option<&Object>) -> Object {
    let mut instance = inherited.cloned().unwrap_or_else(|| Object {
        id: String::new(),
        parent: None,
        kind: "object".into(),
        position: [0.; 3],
        rotation: [0.; 3],
        scale: [1.; 3],
        world_transform: WorldTransform::IDENTITY,
        asset: None,
        properties: Properties::new(),
    });
    instance.id.clone_from(&object.id);
    instance.parent.clone_from(&object.parent);
    if let Some(kind) = &object.kind {
        instance.kind.clone_from(kind);
    }
    if let Some(position) = object.position {
        instance.position = position;
    }
    if let Some(rotation) = object.rotation {
        instance.rotation = rotation;
    }
    if let Some(scale) = object.scale {
        instance.scale = scale;
    }
    if object.asset.is_some() {
        instance.asset.clone_from(&object.asset);
    }
    merge_properties(&mut instance.properties, &object.properties);
    instance
}

fn merge_properties(base: &mut Properties, overrides: &Properties) {
    for (key, value) in overrides {
        if let (Some(serde_json::Value::Object(base)), serde_json::Value::Object(overrides)) =
            (base.get_mut(key), value)
        {
            merge_properties(base, overrides);
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}

pub(super) fn project(
    index_file: &str,
    read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<LevelProject, Vec<Diagnostic>> {
    let mut loader = Loader {
        read,
        errors: Vec::new(),
    };
    if !loader.path(index_file, "$", index_file) {
        return Err(loader.errors);
    }
    let Some(index): Option<ProjectFile> = loader.read(index_file, None) else {
        return Err(loader.errors);
    };
    loader.version(index_file, index.version);
    if !loader.errors.is_empty() {
        return Err(loader.errors);
    }

    let mut asset_ids = BTreeSet::new();
    let mut assets = Edges::new();
    for (i, asset) in index.assets.iter().enumerate() {
        loader.id(
            &mut asset_ids,
            index_file,
            &format!("assets[{i}].id"),
            &asset.id,
        );
        loader.path(index_file, &format!("assets[{i}].path"), &asset.path);
        if let Some(source) = &asset.source {
            loader.path(index_file, &format!("assets[{i}].source"), source);
        }
        if let Some(environment) = &asset.environment {
            let field = format!("assets[{i}].environment");
            loader.path(index_file, &format!("{field}.path"), &environment.path);
            let from_glb = asset
                .source
                .as_deref()
                .and_then(|source| source.rsplit('/').next())
                .and_then(|name| name.rsplit_once('.'))
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("glb"));
            if !from_glb {
                loader.error(index_file, &field, "environment requires a GLB source");
            }
            if !environment.intensity.is_finite() || environment.intensity < 0. {
                loader.error(
                    index_file,
                    &format!("{field}.intensity"),
                    "environment intensity must be finite and nonnegative",
                );
            }
            if !environment.yaw.is_finite() {
                loader.error(
                    index_file,
                    &format!("{field}.yaw"),
                    "environment yaw must be finite",
                );
            }
        }
        let mut dependencies = BTreeSet::new();
        let edges = asset
            .dependencies
            .iter()
            .enumerate()
            .map(|(j, target)| {
                let field = format!("assets[{i}].dependencies[{j}]");
                loader.id(&mut dependencies, index_file, &field, target);
                Edge {
                    target,
                    file: index_file,
                    field,
                }
            })
            .collect();
        assets.entry(&asset.id).or_insert(edges);
    }
    loader.dependency_order(&assets, "asset dependency");

    let raw_prefabs: BTreeMap<_, (_, PrefabFile)> =
        loader.files(index_file, "prefabs", &index.prefabs);
    let mut edges = Edges::new();
    for (id, (file, prefab)) in &raw_prefabs {
        loader.version(file, prefab.version);
        edges.insert(
            id,
            prefab
                .extends
                .iter()
                .map(|target| Edge {
                    target,
                    file,
                    field: "extends".into(),
                })
                .collect(),
        );
    }
    let mut prefabs = BTreeMap::new();
    for id in loader.dependency_order(&edges, "prefab") {
        let (file, prefab) = &raw_prefabs[id];
        let data = ObjectFile::from(prefab);
        loader.object(file, "", &data, &assets);
        let inherited = prefab.extends.as_deref().and_then(|id| prefabs.get(id));
        let resolved = resolve(&data, inherited);
        prefabs.insert(id, resolved);
    }

    let raw_scenes: BTreeMap<_, (_, SceneFile)> = loader.files(index_file, "scenes", &index.scenes);
    loader.target(index_file, "start", &index.start, &raw_scenes);
    let mut scenes = BTreeMap::new();
    for (id, (file, scene)) in &raw_scenes {
        loader.version(file, scene.version);
        let mut ids = BTreeSet::new();
        let mut parents = Edges::new();
        let mut objects: Vec<_> = scene
            .objects
            .iter()
            .enumerate()
            .map(|(i, object)| {
                let field = format!("objects[{i}]");
                loader.id(&mut ids, file, &format!("{field}.id"), &object.id);
                loader.object(file, &field, object, &assets);
                parents.entry(&object.id).or_insert_with(|| {
                    object
                        .parent
                        .iter()
                        .map(|target| Edge {
                            target,
                            file,
                            field: format!("{field}.parent"),
                        })
                        .collect()
                });
                let inherited = object.prefab.as_deref().and_then(|id| prefabs.get(id));
                if let Some(prefab) = object.prefab.as_ref().filter(|_| inherited.is_none()) {
                    loader.error(
                        file,
                        &format!("{field}.prefab"),
                        format!("unknown prefab {prefab:?}"),
                    );
                }
                resolve(object, inherited)
            })
            .collect();
        let object_indices: BTreeMap<_, _> = scene
            .objects
            .iter()
            .enumerate()
            .rev()
            .map(|(i, object)| (object.id.as_str(), i))
            .collect();
        for id in loader.dependency_order(&parents, "parent object") {
            let i = object_indices[id];
            let parent = scene.objects[i]
                .parent
                .as_deref()
                .and_then(|id| object_indices.get(id))
                .map_or(WorldTransform::IDENTITY, |&p| objects[p].world_transform);
            let object = &mut objects[i];
            object.world_transform =
                parent.compose_local(object.position, object.rotation, object.scale);
            if !object.world_transform.is_finite() {
                loader.error(
                    file,
                    &format!("objects[{i}]"),
                    "world transform values must be finite",
                );
            }
        }

        let mut spawns = BTreeSet::new();
        for (i, spawn) in scene.spawns.iter().enumerate() {
            loader.id(&mut spawns, file, &format!("spawns[{i}].id"), &spawn.id);
            loader.finite(file, &format!("spawns[{i}].position"), spawn.position);
        }
        let mut triggers = BTreeSet::new();
        for (i, transition) in scene.transitions.iter().enumerate() {
            let field = format!("transitions[{i}].trigger");
            loader.id(&mut triggers, file, &field, &transition.trigger);
            if !ids.contains(transition.trigger.as_str()) {
                loader.error(
                    file,
                    &field,
                    format!("unknown trigger object {:?}", transition.trigger),
                );
            }
            loader.target(
                file,
                &format!("transitions[{i}].target"),
                &transition.target,
                &raw_scenes,
            );
        }
        scenes.insert(
            id.clone(),
            Scene {
                id: id.clone(),
                file: file.clone(),
                properties: scene.properties.clone(),
                objects,
                spawns: scene.spawns.clone(),
                transitions: scene.transitions.clone(),
            },
        );
    }

    if !loader.errors.is_empty() {
        return Err(loader.errors);
    }
    Ok(LevelProject {
        start: index.start.clone(),
        index_file: index_file.into(),
        index,
        scenes,
    })
}
