//! Reading and validating `properties.physics`.

use alloc::{format, string::String, vec, vec::Vec};

use scene::{BodyDesc, BodyKind, ColliderDesc, CollisionFilter, HeightField, Pose, Quat, Shape};
use serde_json::{Map, Value};

use super::{Geometry, LevelPhysics};
use crate::level::{Diagnostic, Object, Scene, WorldTransform};

use scene::{PhysicsWorld, Vec3};

const FIELDS: [&str; 11] = [
    "body",
    "shape",
    "density",
    "friction",
    "restitution",
    "layer",
    "mask",
    "trigger",
    "bullet",
    "lock",
    "rolling_resistance",
];

/// Collects diagnostics under one object's `physics` property.
struct Report<'a> {
    file: &'a str,
    base: String,
    errors: &'a mut Vec<Diagnostic>,
}

impl Report<'_> {
    fn add(&mut self, field: &str, message: impl Into<String>) {
        self.errors.push(Diagnostic {
            file: self.file.into(),
            field: if field.is_empty() {
                self.base.clone()
            } else {
                format!("{}.{field}", self.base)
            },
            message: message.into(),
        });
    }

    fn known(&mut self, map: &Map<String, Value>, prefix: &str, fields: &[&str]) {
        for key in map.keys() {
            if !fields.contains(&key.as_str()) {
                self.add(&format!("{prefix}{key}"), "unknown field");
            }
        }
    }

    fn number(
        &mut self,
        map: &Map<String, Value>,
        prefix: &str,
        key: &str,
        default: Option<f32>,
        range: (f32, f32),
    ) -> f32 {
        let field = format!("{prefix}{key}");
        let Some(value) = map.get(key) else {
            return default.unwrap_or_else(|| {
                self.add(&field, "missing");
                1.0
            });
        };
        match value.as_f64().map(|v| v as f32) {
            Some(v) if v >= range.0 && v <= range.1 => v,
            _ => {
                self.add(
                    &field,
                    format!("expected a number from {} to {}", range.0, range.1),
                );
                1.0
            }
        }
    }

    fn integer(&mut self, map: &Map<String, Value>, key: &str, default: u32) -> u32 {
        let Some(value) = map.get(key) else {
            return default;
        };
        value
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| {
                self.add(key, "expected an unsigned 32-bit integer");
                default
            })
    }

    fn flag(&mut self, map: &Map<String, Value>, key: &str) -> bool {
        match map.get(key) {
            None => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => {
                self.add(key, "expected true or false");
                false
            }
        }
    }
}

fn vector(value: &Value) -> Option<Vec3> {
    let parts = value.as_array().filter(|a| a.len() == 3)?;
    let at = |i: usize| parts[i].as_f64().map(|v| v as f32);
    Some(Vec3(at(0)?, at(1)?, at(2)?)).filter(|v| v.is_finite())
}

/// Position, rotation and signed scale of a transform without shear.
fn decompose(t: WorldTransform) -> Result<(Pose, Vec3), &'static str> {
    let column = |i: usize| Vec3(t.basis[0][i], t.basis[1][i], t.basis[2][i]);
    let columns = [column(0), column(1), column(2)];
    let mut scale = columns.map(Vec3::length);
    if scale.iter().any(|&s| !(s > 1.0e-6 && s.is_finite())) {
        return Err("scale must not be zero");
    }
    let mut axes = [0, 1, 2].map(|i| columns[i] / scale[i]);
    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
        if libm::fabsf(axes[a].dot(axes[b])) > 1.0e-4 {
            return Err("sheared transforms cannot be used for collision");
        }
    }
    // Keep a proper rotation and move any mirroring into the X scale.
    if axes[0].cross(axes[1]).dot(axes[2]) < 0.0 {
        axes[0] = -axes[0];
        scale[0] = -scale[0];
    }
    let rotation = Quat::from_axes(axes[0], axes[1], axes[2]);
    Ok((
        Pose::new(t.position.into(), rotation),
        Vec3(scale[0], scale[1], scale[2]),
    ))
}

fn same(a: f32, b: f32) -> bool {
    libm::fabsf(a.abs() - b.abs()) <= 1.0e-4 * a.abs().max(b.abs())
}

fn scaled(mut geometry: Geometry, scale: Vec3) -> Geometry {
    for p in &mut geometry.positions {
        *p = *p * scale;
    }
    // Mirroring turns faces inside out.
    if scale.0 * scale.1 * scale.2 < 0.0 {
        for triangle in geometry.indices.as_chunks_mut::<3>().0 {
            triangle.swap(1, 2);
        }
    }
    geometry
}

fn shape(
    report: &mut Report<'_>,
    map: &Map<String, Value>,
    scale: Vec3,
    object: &Object,
    geometry: &mut dyn FnMut(&Object) -> Option<Geometry>,
) -> Option<Shape> {
    let Some(kind) = map.get("type").and_then(Value::as_str) else {
        report.add("shape.type", "expected a shape name");
        return None;
    };
    let fields: &[&str] = match kind {
        "sphere" => &["type", "radius"],
        "capsule" | "cylinder" => &["type", "radius", "half_height"],
        "box" => &["type", "half"],
        "hull" => &["type", "points"],
        "mesh" => &["type"],
        "heightfield" => &["type", "columns", "rows", "spacing", "heights"],
        _ => {
            report.add("shape.type", format!("unknown shape {kind:?}"));
            return None;
        }
    };
    report.known(map, "shape.", fields);
    let errors = report.errors.len();
    let size = |report: &mut Report<'_>, key: &str, low: f32| {
        report.number(map, "shape.", key, None, (low, 1.0e6))
    };
    let uniform = same(scale.0, scale.1) && same(scale.1, scale.2);
    let result = match kind {
        "sphere" => {
            let radius = size(report, "radius", 1.0e-4);
            if !uniform {
                report.add("shape", "a sphere needs the same scale on every axis");
            }
            Some(Shape::sphere(radius * scale.0.abs()))
        }
        "capsule" => {
            let radius = size(report, "radius", 1.0e-4);
            let half = size(report, "half_height", 0.0);
            if !uniform {
                report.add("shape", "a capsule needs the same scale on every axis");
            }
            Some(Shape::capsule(radius * scale.0.abs(), half * scale.1.abs()))
        }
        "cylinder" => {
            let radius = size(report, "radius", 1.0e-4);
            let half = size(report, "half_height", 1.0e-4);
            if !same(scale.0, scale.2) {
                report.add("shape", "a cylinder needs the same X and Z scale");
            }
            Shape::cylinder(radius * scale.0.abs(), half * scale.1.abs())
        }
        "box" => {
            let half = map.get("half").and_then(vector);
            match half.filter(|h| h.0 >= 0.0 && h.1 >= 0.0 && h.2 >= 0.0) {
                Some(half) => {
                    let s = Vec3(scale.0.abs(), scale.1.abs(), scale.2.abs());
                    Some(Shape::cuboid(half * s))
                }
                None => {
                    report.add("shape.half", "expected three non-negative numbers");
                    None
                }
            }
        }
        "hull" => {
            let source = match map.get("points") {
                Some(points) => points
                    .as_array()
                    .and_then(|a| a.iter().map(vector).collect::<Option<Vec<_>>>())
                    .map(|positions| Geometry {
                        positions,
                        indices: Vec::new(),
                    }),
                None => geometry(object),
            };
            let hull = source.and_then(|g| scaled(g, scale).hull_shape());
            if hull.is_none() {
                report.add(
                    "shape",
                    "a hull needs at least four points that enclose a volume",
                );
            }
            hull
        }
        "mesh" => {
            let mesh = geometry(object).and_then(|g| scaled(g, scale).mesh_shape());
            if mesh.is_none() {
                report.add("shape", "no usable triangles for this object");
            }
            mesh
        }
        _ => {
            let count = |key: &str| {
                map.get(key)
                    .and_then(Value::as_u64)
                    .filter(|&v| (2..=4096).contains(&v))
                    .map(|v| v as usize)
            };
            let spacing = map
                .get("spacing")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 2)
                .and_then(|a| Some((a[0].as_f64()? as f32, a[1].as_f64()? as f32)));
            let heights = map.get("heights").and_then(Value::as_array).and_then(|a| {
                a.iter()
                    .map(|v| v.as_f64().map(|v| v as f32 * scale.1))
                    .collect::<Option<Vec<_>>>()
            });
            if scale.0 < 0.0 || scale.1 < 0.0 || scale.2 < 0.0 {
                report.add("shape", "a heightfield cannot be mirrored");
            }
            let field = match (count("columns"), count("rows"), spacing, heights) {
                (Some(columns), Some(rows), Some((x, z)), Some(heights)) => {
                    HeightField::new(columns, rows, x * scale.0, z * scale.2, heights)
                }
                _ => None,
            };
            if field.is_none() {
                report.add(
                    "shape",
                    "expected columns, rows, spacing [x, z] and columns*rows heights",
                );
            }
            field.map(|f| Shape::HeightField(f.into()))
        }
    };
    result.filter(|_| report.errors.len() == errors)
}

fn object(
    world: &mut PhysicsWorld,
    report: &mut Report<'_>,
    source: &Object,
    value: &Value,
    geometry: &mut dyn FnMut(&Object) -> Option<Geometry>,
) -> Option<(scene::BodyId, scene::ColliderId)> {
    let errors = report.errors.len();
    let Some(map) = value.as_object() else {
        report.add("", "expected an object");
        return None;
    };
    report.known(map, "", &FIELDS);
    let kind = match map.get("body").map(Value::as_str) {
        None | Some(Some("static")) => BodyKind::Static,
        Some(Some("dynamic")) => BodyKind::Dynamic,
        Some(Some("kinematic")) => BodyKind::Kinematic,
        _ => {
            report.add("body", "expected \"static\", \"dynamic\" or \"kinematic\"");
            BodyKind::Static
        }
    };
    let density = report.number(map, "", "density", Some(1.0), (0.0, 1.0e9));
    let friction = report.number(map, "", "friction", Some(0.5), (0.0, 1.0e3));
    let restitution = report.number(map, "", "restitution", Some(0.0), (0.0, 1.0));
    let rolling = map
        .contains_key("rolling_resistance")
        .then(|| report.number(map, "", "rolling_resistance", None, (0.0, 1.0e3)));
    let layer = report.integer(map, "layer", CollisionFilter::default().layer);
    let mask = report.integer(map, "mask", CollisionFilter::default().mask);
    let trigger = report.flag(map, "trigger");
    let bullet = report.flag(map, "bullet");
    let mut locks = [false; 6];
    if let Some(list) = map.get("lock") {
        let names = ["x", "y", "z", "rx", "ry", "rz"];
        match list.as_array() {
            Some(list) => {
                for (i, entry) in list.iter().enumerate() {
                    match names.iter().position(|&n| entry.as_str() == Some(n)) {
                        Some(axis) => locks[axis] = true,
                        None => report.add(&format!("lock[{i}]"), "expected x, y, z, rx, ry or rz"),
                    }
                }
            }
            None => report.add("lock", "expected an array of axis names"),
        }
    }
    let (pose, scale) = match decompose(source.world_transform) {
        Ok(found) => found,
        Err(message) => {
            report.add("", message);
            return None;
        }
    };
    let shape = match map.get("shape").and_then(Value::as_object) {
        Some(map) => shape(report, map, scale, source, geometry),
        None => {
            report.add("shape", "expected a shape object");
            None
        }
    }?;
    if kind == BodyKind::Dynamic && !shape.is_convex() {
        report.add(
            "shape",
            "mesh and heightfield shapes cannot be dynamic; use a hull",
        );
    }
    if report.errors.len() != errors {
        return None;
    }
    let mut collider = ColliderDesc::new(shape)
        .density(density)
        .material(friction, restitution)
        .filter(CollisionFilter { layer, mask });
    if let Some(rolling) = rolling {
        collider = collider.rolling_resistance(rolling);
    }
    if trigger {
        collider = collider.trigger();
    }
    let body = BodyDesc {
        kind,
        pose,
        lock_translation: [locks[0], locks[1], locks[2]],
        lock_rotation: [locks[3], locks[4], locks[5]],
        bullet,
        ..BodyDesc::default()
    };
    let result =
        world
            .add_body(body)
            .and_then(|body| match world.insert_collider(collider, Some(body)) {
                Ok(collider) => Ok((body, collider)),
                Err(error) => {
                    world.remove_body(body);
                    Err(error)
                }
            });
    result
        .map_err(|error| report.add("", format!("{error}")))
        .ok()
}

pub(super) fn level(
    source: &Scene,
    mut geometry: impl FnMut(&Object) -> Option<Geometry>,
) -> Result<LevelPhysics, Vec<Diagnostic>> {
    let mut result = LevelPhysics {
        world: PhysicsWorld::default(),
        bodies: Default::default(),
        colliders: Default::default(),
    };
    let mut errors = vec![];
    for (index, entry) in source.objects.iter().enumerate() {
        let Some(value) = entry.properties.get("physics") else {
            continue;
        };
        let mut report = Report {
            file: &source.file,
            base: format!("objects[{index}].properties.physics"),
            errors: &mut errors,
        };
        if let Some((body, collider)) =
            object(&mut result.world, &mut report, entry, value, &mut geometry)
        {
            result.bodies.insert(entry.id.clone(), body);
            result.colliders.insert(entry.id.clone(), collider);
        }
    }
    if errors.is_empty() {
        Ok(result)
    } else {
        Err(errors)
    }
}
