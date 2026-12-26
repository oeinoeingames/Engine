use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use engine::level::{LevelProject, SceneTarget};
use scene::{Aabb, ColliderKind, CollisionFilter, PhysicsWorld, Vec3};

include!(concat!(env!("OUT_DIR"), "/levels.rs"));

pub const TILE: i32 = 16;
pub const PLAYER: CollisionFilter = CollisionFilter::new(1, 2 | 4);
const SOLID: CollisionFilter = CollisionFilter::new(2, 1);
const SENSOR: CollisionFilter = CollisionFilter::new(4, 1);
pub const PLAYER_SIZE: Vec3 = Vec3(5.0, 5.0, 1.0);
const INDEX: &str = "levels/index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ruin,
    Ember,
    Waystone,
    Gate,
}

pub struct Feature {
    pub id: String,
    pub kind: Kind,
    pub center: Vec3,
    pub half: Vec3,
    pub next: Option<SceneTarget>,
}
pub struct Map {
    pub label: String,
    pub label_ko: String,
    pub columns: usize,
    pub rows: usize,
    pub ground: Vec<u16>,
    pub decor: Vec<u16>,
    pub draw_order: Vec<usize>,
    water: u16,
    pub spawns: BTreeMap<String, Vec3>,
    pub features: Vec<Feature>,
    pub ember_count: usize,
}
impl Map {
    pub fn bounds(&self) -> Aabb {
        Aabb::new(
            Vec3::ZERO,
            Vec3(
                self.columns as f32 * TILE as f32,
                self.rows as f32 * TILE as f32,
                8.,
            ),
        )
    }

    pub fn physics(&self) -> PhysicsWorld {
        let mut physics = PhysicsWorld::default();
        for feature in &self.features {
            let bounds = Aabb::from_center_half_size(feature.center, feature.half);
            let (filter, kind) = if feature.kind == Kind::Ruin {
                (SOLID, ColliderKind::Solid)
            } else {
                (SENSOR, ColliderKind::Trigger)
            };
            physics.add_filtered_collider(bounds, filter, kind);
        }
        let columns = self.columns as f32 * TILE as f32;
        let rows = self.rows as f32 * TILE as f32;
        let strip = TILE as f32;
        // Water and the outer edge are impassable. Some shallow water tiles
        // extend one tile into the shore and get their own collider.
        for (x, y, w, h) in [
            (0., 0., columns, strip),
            (0., rows - strip, columns, strip),
            (0., 0., strip, rows),
            (columns - strip, 0., strip, rows),
        ] {
            physics.add_filtered_collider(
                Aabb::new(Vec3(x, y, -4.), Vec3(x + w, y + h, 4.)),
                SOLID,
                ColliderKind::Solid,
            );
        }
        for (index, tile) in self.ground.iter().enumerate() {
            let x = index % self.columns;
            let y = index / self.columns;
            if *tile == self.water && x > 0 && x + 1 < self.columns && y > 0 && y + 1 < self.rows {
                let (x, y) = ((x as i32 * TILE) as f32, (y as i32 * TILE) as f32);
                physics.add_filtered_collider(
                    Aabb::new(Vec3(x, y, -4.), Vec3(x + strip, y + strip, 4.)),
                    SOLID,
                    ColliderKind::Solid,
                );
            }
        }
        physics
    }
}

pub struct Trail {
    pub start: SceneTarget,
    pub maps: BTreeMap<String, Map>,
}

impl Trail {
    pub fn load() -> Result<Self, String> {
        #[cfg(not(target_os = "none"))]
        let source =
            option_env!("RELAY_APP_BUNDLE").is_none() && std::path::Path::new(INDEX).is_file();
        let reader = |path: &str| {
            #[cfg(not(target_os = "none"))]
            if source {
                return std::fs::read(path).ok();
            }
            embedded_level(path).map(<[u8]>::to_vec)
        };
        let display = |errors: Vec<engine::level::Diagnostic>| {
            errors
                .iter()
                .map(|e| format!("{} {}: {}", e.file, e.field, e.message))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let project = LevelProject::load(INDEX, reader).map_err(display)?;
        project
            .validate_assets(|path| reader(path).is_some())
            .map_err(display)?;
        let mut maps = BTreeMap::new();
        for entry in &project.index().scenes {
            let path = project.content_path(&entry.path);
            let room = project.scene(&entry.id).expect("validated scene reference");
            let invalid = |field: &str| format!("{path} {field}: invalid trail level value");
            let dimension = |key| {
                room.properties
                    .get(key)
                    .and_then(|v| v.as_u64())
                    .filter(|n| (4..=128).contains(n))
                    .map(|n| n as usize)
                    .ok_or_else(|| invalid(key))
            };
            let columns = dimension("width")?;
            let rows = dimension("height")?;
            let tilemap = room
                .objects
                .iter()
                .find(|o| o.kind == "tilemap")
                .ok_or_else(|| invalid("objects.tilemap"))?;
            let asset = tilemap
                .asset
                .as_deref()
                .and_then(|id| project.asset(id))
                .ok_or_else(|| invalid("objects.tilemap.asset"))?;
            let legend_path = project.content_path(&asset.path);
            let legend: BTreeMap<String, u16> = serde_json::from_slice(
                &reader(&legend_path)
                    .ok_or_else(|| format!("{legend_path}: missing tile legend"))?,
            )
            .map_err(|e| format!("{legend_path}: {e}"))?;
            let water = *legend
                .get("water")
                .filter(|id| **id <= 7)
                .ok_or_else(|| format!("{legend_path} water: invalid tile index"))?;
            let parse_tiles =
                |key| -> Result<Vec<u16>, String> {
                    let lines = room
                        .properties
                        .get(key)
                        .and_then(|v| v.as_array())
                        .filter(|lines| lines.len() == rows)
                        .ok_or_else(|| invalid(key))?;
                    let mut tiles = Vec::with_capacity(rows * columns);
                    for (row, line) in lines.iter().enumerate() {
                        let line = line
                            .as_str()
                            .filter(|line| line.len() == columns)
                            .ok_or_else(|| invalid(&format!("{key}[{row}]")))?;
                        for (column, byte) in line.bytes().enumerate() {
                            let tile = match byte {
                                b'~' => "water",
                                b'g' => "grass",
                                b'm' => "moss",
                                b'p' => "path",
                                b's' => "stone",
                                b'f' => "flower",
                                b'r' => "reeds",
                                b'b' => "rubble",
                                b'.' if key == "decor" => {
                                    tiles.push(u16::MAX);
                                    continue;
                                }
                                _ => return Err(invalid(&format!("{key}[{row}][{column}]"))),
                            };
                            tiles.push(*legend.get(tile).filter(|id| **id <= 7).ok_or_else(
                                || format!("{legend_path} {tile}: invalid tile index"),
                            )?);
                        }
                    }
                    Ok(tiles)
                };
            let mut features = Vec::new();
            for object in room.objects.iter().filter(|o| o.kind != "tilemap") {
                let kind = match object.kind.as_str() {
                    "ruin" => Kind::Ruin,
                    "ember" => Kind::Ember,
                    "waystone" => Kind::Waystone,
                    "gate" => Kind::Gate,
                    _ => return Err(invalid(&format!("objects.{}.kind", object.id))),
                };
                let invalid_size = || invalid(&format!("objects.{}.properties.size", object.id));
                let size = object
                    .properties
                    .get("size")
                    .and_then(|v| v.as_array())
                    .filter(|a| a.len() == 2)
                    .ok_or_else(invalid_size)?;
                let dimension = |index: usize| {
                    size[index]
                        .as_f64()
                        .filter(|n| (1. ..=2048.).contains(n))
                        .map(|n| n as f32 * 0.5)
                        .ok_or_else(invalid_size)
                };
                let transform = object.world_transform;
                let [x, y, z] = transform.position;
                let [hx, hy, hz] = transform.half_extents([dimension(0)?, dimension(1)?, 4.]);
                features.push(Feature {
                    id: object.id.clone(),
                    kind,
                    center: Vec3(x, y, z),
                    half: Vec3(hx, hy, hz),
                    next: room.transition(&object.id).cloned(),
                });
            }
            let spawns = room
                .spawns
                .iter()
                .map(|spawn| {
                    let [x, y, z] = spawn.position;
                    (spawn.id.clone(), Vec3(x, y, z))
                })
                .collect();
            let label = |key| {
                room.properties
                    .get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or(&entry.id)
                    .into()
            };
            let ember_count = features.iter().filter(|f| f.kind == Kind::Ember).count();
            let mut draw_order = (0..features.len()).collect::<Vec<_>>();
            draw_order.sort_by(|&a, &b| features[a].center.1.total_cmp(&features[b].center.1));
            maps.insert(
                entry.id.clone(),
                Map {
                    label: label("label"),
                    label_ko: label("label_ko"),
                    columns,
                    rows,
                    ground: parse_tiles("ground")?,
                    decor: parse_tiles("decor")?,
                    draw_order,
                    water,
                    spawns,
                    features,
                    ember_count,
                },
            );
        }
        Ok(Self {
            start: project.start,
            maps,
        })
    }
}
