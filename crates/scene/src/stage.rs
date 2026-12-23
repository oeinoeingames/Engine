use alloc::{vec, vec::Vec};
use core::{
    f32::consts::{PI, TAU},
    mem::size_of,
};

use crate::{
    mesh::{cube, cylinder, octahedron},
    Aabb, AnimationClip, Camera, DirectionalLight, EngineScene, EngineVertex, Joint, Keyframe, Lod,
    Mat4, Material, Mesh, MeshInstance, PhysicsBody, PhysicsWorld, PointLight, Quat, Rig,
    SceneBuilder, SurfaceMaps, Transform, Vec3,
};

const EYE: Vec3 = Vec3(4.15, 5.7, 14.2);
const TARGET: Vec3 = Vec3(0.0, 2.6, -2.5);
const EMITTER: Vec3 = Vec3(-5.25, 1.82, -0.9);
const WALL_CENTER: Vec3 = Vec3(-3.03, 1.56, 2.6);
const WALL_SIZE: Vec3 = Vec3(2.35, 3.12, 0.38);
const CORE: Vec3 = Vec3(0.0, 3.9, -2.25);

const DECK: Material = Material::new(Vec3(0.032, 0.042, 0.061), 0.7, 0.32, 0.0);
const FRAME: Material = Material::new(Vec3(0.093, 0.139, 0.21), 0.42, 0.56, 0.0);
const BRACE: Material = Material::new(Vec3(0.15, 0.219, 0.29), 0.5, 0.42, 0.0);
const PANEL: Material = Material::new(Vec3(0.024, 0.034, 0.054), 0.82, 0.17, 0.14);
const BLACK: Material = Material::new(Vec3(0.011, 0.02, 0.038), 0.74, 0.20, 0.05);
const BORDER: Material = Material::new(Vec3(0.036, 0.070, 0.118), 0.57, 0.46, 0.21);
const ICE: Vec3 = Vec3(0.075, 0.71, 0.92);
const WARM: Vec3 = Vec3(1.0, 0.34, 0.057);
const LAVENDER: Vec3 = Vec3(0.24, 0.19, 0.95);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageAudio {
    pub emitter: [f32; 3],
    pub listener: [f32; 3],
    pub listener_right: [f32; 3],
    pub occluded: bool,
}

#[derive(Clone, Copy)]
enum Shape {
    Box,
    Cylinder,
}

#[derive(Clone, Copy)]
struct Prop {
    shape: Shape,
    transform: Mat4,
    material: Material,
    mapped: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageQuality {
    Low,
    #[default]
    Standard,
    High,
}

// Fixed-step trajectory for the two banks of beat markers. Baking the motion
// once makes a seek to any frame produce the same collision result.
fn bounce_table() -> [f32; 90] {
    let mut floor = PhysicsWorld::default();
    floor.add_collider(Aabb::new(Vec3(-14., -1., -12.), Vec3(14., 0.155, 10.)));
    let mut body = PhysicsBody {
        center: Vec3(0., 0.24, 0.),
        half_size: Vec3::ONE * 0.07,
        velocity: Vec3(0., 4.5, 0.),
    };
    core::array::from_fn(|_| {
        let incoming = body.velocity.1;
        floor.step(&mut body, 1. / 60.);
        if incoming < 0. && body.velocity.1 == 0. {
            body.velocity.1 = -incoming * 0.43;
        }
        body.center.1
    })
}

/// Procedural performance stage shared by native, virtual and reference hosts.
pub struct Stage {
    builder: SceneBuilder,
    cube: Mesh,
    cylinder: Mesh,
    far_cylinder: Mesh,
    bounce: [f32; 90],
    quality: StageQuality,
    crystal: Mesh,
    maps: SurfaceMaps,
    custom_maps: bool,
    static_props: Vec<Prop>,
    rig: Rig,
    clip: AnimationClip,
    palette: Vec<Mat4>,
    feature_mesh: Option<Mesh>,
    model: Option<(crate::Animator, f32)>,
    environment: Option<crate::Environment>,
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}

impl Stage {
    pub fn new() -> Self {
        let mut crystal = octahedron();
        crystal.skin_by_height();
        let joints = vec![
            Joint {
                parent: None,
                bind_local: Transform::default(),
                inverse_bind: Mat4::IDENTITY,
            },
            Joint {
                parent: Some(0),
                bind_local: Transform::default(),
                inverse_bind: Mat4::IDENTITY,
            },
        ];
        let clip = AnimationClip::new(
            vec![
                Vec::new(),
                vec![
                    Keyframe {
                        time: 0.0,
                        transform: crystal_pose(0.0),
                    },
                    Keyframe {
                        time: 0.32,
                        transform: crystal_pose(1.0),
                    },
                    Keyframe {
                        time: 1.0,
                        transform: crystal_pose(0.0),
                    },
                ],
            ],
            1.0,
            true,
        )
        .expect("stage clip keyframes");
        Self {
            builder: SceneBuilder::with_capacity(18_000),
            cube: cube(),
            cylinder: cylinder(18),
            far_cylinder: cylinder(8),
            quality: StageQuality::Standard,
            bounce: bounce_table(),
            crystal,
            maps: SurfaceMaps::deck(),
            custom_maps: false,
            static_props: stage_props(),
            rig: Rig::new(joints).expect("stage joint hierarchy"),
            clip,
            palette: Vec::with_capacity(2),
            feature_mesh: None,
            model: None,
            environment: None,
        }
    }

    /// Uses an imported mesh as the rotating centerpiece. The source bounds
    /// determine its centering and uniform scale.
    pub fn set_feature_mesh(&mut self, mesh: Option<Mesh>) {
        self.model = None;
        self.feature_mesh = mesh;
    }
    /// Play the imported model from a deterministic stage clock.
    pub fn set_feature_model(&mut self, player: crate::Animator, start_seconds: f32) {
        self.feature_mesh = None;
        self.model = Some((
            player,
            if start_seconds.is_finite() {
                start_seconds
            } else {
                0.
            },
        ));
    }
    pub fn set_environment(&mut self, environment: Option<crate::Environment>) {
        self.environment = environment;
    }
    pub fn environment(&self) -> Option<&crate::Environment> {
        self.environment.as_ref()
    }
    pub fn model(&self) -> Option<&crate::Animator> {
        self.model.as_ref().map(|(p, _)| p)
    }

    pub fn surface_maps(&self) -> &SurfaceMaps {
        &self.maps
    }

    /// Custom maps apply to the imported feature mesh, or the stage paneling
    /// when no feature mesh has been assigned.
    pub fn set_surface_maps(&mut self, maps: SurfaceMaps) {
        self.maps = maps;
        self.custom_maps = true;
    }

    pub fn set_quality(&mut self, quality: StageQuality) {
        self.quality = quality;
    }

    pub fn vertices(&self) -> &[EngineVertex] {
        self.builder.vertices()
    }

    /// Owned memory including reserved vector storage, excluding allocator metadata.
    pub fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + self.builder.resident_bytes()
            + self.cube.resident_bytes()
            + self.cylinder.resident_bytes()
            + self.far_cylinder.resident_bytes()
            + self.crystal.resident_bytes()
            + self.static_props.capacity() * size_of::<Prop>()
            + self.maps.resident_bytes()
            + self.rig.resident_bytes()
            + self.clip.resident_bytes()
            + self.palette.capacity() * size_of::<Mat4>()
            + self.feature_mesh.as_ref().map_or(0, Mesh::resident_bytes)
            + self
                .model()
                .map_or(0, |p| p.resident_bytes() + p.model().resident_bytes())
            + self
                .environment()
                .map_or(0, crate::Environment::resident_bytes)
    }

    /// Audio uses the same wall center and extents as the rendered baffle.
    pub fn audio_geometry(wall_enabled: bool) -> StageAudio {
        Self::speaker(wall_enabled, false)
    }

    pub fn speaker(wall_enabled: bool, right_channel: bool) -> StageAudio {
        let emitter = if right_channel {
            Vec3(-EMITTER.0, EMITTER.1, EMITTER.2)
        } else {
            EMITTER
        };
        let right = Vec3::Y.cross(EYE - TARGET).normalize_or(Vec3::X);
        let occluded = wall_enabled
            && Aabb::from_center_half_size(WALL_CENTER, WALL_SIZE * 0.5)
                .segment_hit(emitter, EYE)
                .is_some();
        StageAudio {
            emitter: emitter.to_array(),
            listener: EYE.to_array(),
            listener_right: right.to_array(),
            occluded,
        }
    }

    /// Builds the stage at the supplied animation time and fractional beat phase.
    /// The returned packet's pointer remains valid until the next frame or drop.
    pub fn frame(
        &mut self,
        elapsed_seconds: f32,
        beat_phase: f32,
        aspect: f32,
        wall_enabled: bool,
    ) -> EngineScene {
        let time = if elapsed_seconds.is_finite() {
            elapsed_seconds % 3600.0
        } else {
            0.0
        };
        let phase = if beat_phase.is_finite() {
            beat_phase.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            16.0 / 9.0
        };
        let pulse = libm::expf(-4.6 * phase);
        let key_color = Vec3(0.65, 0.78, 1.0).lerp(Vec3(1.0, 0.80, 0.64), pulse * 0.38);
        self.builder.begin(
            Camera {
                eye: EYE,
                target: TARGET,
                up: Vec3::Y,
                vertical_fov: 0.67,
                aspect,
                near: 0.15,
                far: 75.0,
            },
            DirectionalLight {
                to_light: Vec3(-0.45 + 0.15 * libm::sinf(time * 0.36), 0.82, 0.51),
                color: key_color,
                intensity: 4.6 + 1.7 * pulse,
                shadow_center: Vec3(0.0, 2.0, -2.5),
                shadow_radius: 12.0,
                shadow_size: match self.quality {
                    StageQuality::Low => 256,
                    StageQuality::Standard => 512,
                    StageQuality::High => 1024,
                },
            },
            0.33 + 0.075 * pulse,
            Vec3(0.024, 0.038, 0.065),
        );
        self.builder.set_point_lights([
            PointLight {
                position: [-3.55, 1.9, 0.65],
                radius: 8.1,
                color: [0.035, 0.58, 1.0],
                intensity: 13.0 + 5.0 * pulse,
            },
            PointLight {
                position: [3.6, 2.4, -0.6],
                radius: 8.8,
                color: [1.0, 0.21, 0.095],
                intensity: if self.quality == StageQuality::Low {
                    0.0
                } else {
                    15.0 + 6.0 * pulse
                },
            },
        ]);
        let lods = [Lod {
            min_distance: match self.quality {
                StageQuality::Low => 0.,
                StageQuality::Standard => 17.,
                StageQuality::High => 32.,
            },
            mesh: &self.far_cylinder,
        }];
        for prop in &self.static_props {
            let mesh = match prop.shape {
                Shape::Box => &self.cube,
                Shape::Cylinder => &self.cylinder,
            };
            let mut instance = MeshInstance::new(mesh, prop.transform, prop.material);
            instance.mapped = prop.mapped
                && !(self.custom_maps && (self.feature_mesh.is_some() || self.model.is_some()));
            if prop.mapped {
                let p = prop.transform.transform_point(Vec3::ZERO);
                let speaker = (p.0.abs() - 5.25) * (p.0.abs() - 5.25) + (p.2 + 0.9) * (p.2 + 0.9);
                let core = p.0 * p.0 + (p.2 + 2.25) * (p.2 + 2.25);
                instance.occlusion = (0.52 - speaker * 0.08).max(0.45 - core * 0.034).max(0.);
            }
            if matches!(prop.shape, Shape::Cylinder) {
                instance.lods = &lods;
            }
            self.builder.submit(instance);
        }

        let mut draw = StageGeometry {
            builder: &mut self.builder,
            cube: &self.cube,
            cylinder: &self.cylinder,
        };
        draw.equalizers(time, pulse);
        draw.rotor(time, pulse);
        draw.floor_lights(phase, pulse);
        let frame = (time * 60.) as usize;
        for side in [-1., 1.] {
            for i in 0..6 {
                let height = self.bounce[(frame + i * 8) % self.bounce.len()];
                let c = if i % 2 == 0 { ICE } else { WARM };
                draw.block(
                    Vec3(
                        side * (4.64 + i as f32 * 0.23),
                        height,
                        0.42 + i as f32 * 0.57,
                    ),
                    Vec3::ONE * 0.14,
                    signal(c, 0.60 + 0.70 * pulse),
                );
            }
        }
        if wall_enabled {
            draw.wall(pulse);
        }

        let transform = Mat4::translation(CORE + Vec3(0.0, 0.10 * libm::sinf(time * 2.9), 0.0))
            * Mat4::rotation(Vec3::Y, time * 0.42)
            * Mat4::rotation(Vec3::Z, 0.15);
        if let Some((player, offset)) = &mut self.model {
            let _ = player.seek(*offset + elapsed_seconds * player.speed());
            player.submit(
                &mut self.builder,
                Mat4::translation(CORE) * player.model().fit(2.35),
            );
        } else if let Some(mesh) = &self.feature_mesh {
            let bounds = mesh.bounds();
            let size = bounds.size();
            let scale = 2.04 / size.0.max(size.1).max(size.2).max(0.001);
            let local = Mat4::scale(Vec3::ONE * scale) * Mat4::translation(-bounds.center());
            let material = if self.custom_maps {
                Material::new(Vec3::ONE, 1., 1., 0.)
            } else {
                signal(ICE, 0.27 + 0.35 * pulse)
            };
            let mut instance = MeshInstance::new(mesh, transform * local, material);
            instance.mapped = self.custom_maps;
            self.builder.submit(instance);
        } else {
            self.rig
                .sample(Some(&self.clip), phase, &mut self.palette)
                .expect("stage rig tracks match");
            let mut core = MeshInstance::new(
                &self.crystal,
                transform * Mat4::scale(Vec3(0.72, 1.30, 0.72)),
                Material::new(Vec3(0.14, 0.60, 0.77), 0.18, 0.39, 0.28 + 0.55 * pulse),
            );
            core.palette = Some(&self.palette);
            core.bounds_override =
                Some(Aabb::from_center_half_size(Vec3::ZERO, Vec3(1.5, 1.5, 1.5)));
            self.builder.submit(core);
        }
        self.builder.frame()
    }
}

fn crystal_pose(expansion: f32) -> Transform {
    Transform {
        translation: Vec3(0.09 * expansion, 0.09 * expansion, 0.0),
        rotation: Quat::from_axis_angle(Vec3::Z, expansion * 0.28),
        scale: Vec3(1.0, 1.0 + expansion * 0.12, 1.0),
    }
}

fn signal(color: Vec3, strength: f32) -> Material {
    Material::new(color, 0.35, 0.11, strength)
}

fn placed(center: Vec3, size: Vec3) -> Mat4 {
    Mat4::translation(center) * Mat4::scale(size)
}

fn beam(start: Vec3, end: Vec3, width: f32, depth: f32) -> Mat4 {
    let delta = end - start;
    let y = delta.normalize_or(Vec3::Y);
    let x = y.cross(Vec3::Z).normalize_or(Vec3::X);
    let z = x.cross(y);
    Mat4::from_axes(x * width, delta, z * depth, (start + end) * 0.5)
}

struct StageGeometry<'a> {
    builder: &'a mut SceneBuilder,
    cube: &'a Mesh,
    cylinder: &'a Mesh,
}

impl StageGeometry<'_> {
    fn solid(&mut self, transform: Mat4, material: Material) {
        self.builder
            .submit(MeshInstance::new(self.cube, transform, material));
    }

    fn block(&mut self, center: Vec3, size: Vec3, material: Material) {
        self.solid(placed(center, size), material);
    }

    fn equalizers(&mut self, time: f32, pulse: f32) {
        for side in [-1.0, 1.0] {
            for band in 0..10 {
                let x = side * (3.25 + band as f32 * 0.365);
                let phase = time * (2.7 + band as f32 * 0.28) + band as f32 * 0.72 + side;
                let wave = 0.5 + 0.5 * libm::sinf(phase);
                let sections = (1.0 + 3.3 * wave + 2.6 * pulse) as u32;
                for row in 0..6 {
                    let material = if row < sections {
                        let color = ICE.lerp(LAVENDER, (band as f32 / 10.0) * 0.70);
                        signal(color, 0.25 + 0.4 * pulse + row as f32 * 0.045)
                    } else {
                        BORDER
                    };
                    self.block(
                        Vec3(x, 2.14 + row as f32 * 0.465, -5.64),
                        Vec3(0.264, 0.348, 0.075),
                        material,
                    );
                }
            }
        }
    }

    fn rotor(&mut self, time: f32, pulse: f32) {
        let gyro = Mat4::translation(CORE) * Mat4::rotation(Vec3::Y, time * 0.33 + 0.20);
        for (radius, angle, rate, light) in [
            (1.84, 0.0, 0.40, ICE),
            (1.54, 0.95, -0.62, WARM),
            (1.26, 1.75, 0.29, LAVENDER),
        ] {
            let orbit = gyro
                * Mat4::rotation(Vec3::X, angle)
                * Mat4::rotation(Vec3::Z, rate * time + angle);
            let sides = if radius > 1.7 { 12 } else { 8 };
            for side in 0..sides {
                let a = side as f32 * TAU / sides as f32;
                let b = (side + 1) as f32 * TAU / sides as f32;
                let start = Vec3(libm::cosf(a) * radius, libm::sinf(a) * radius, 0.0);
                let end = Vec3(libm::cosf(b) * radius, libm::sinf(b) * radius, 0.0);
                self.solid(orbit * beam(start, end, 0.18, 0.14), FRAME);
                let mid = start.lerp(end, 0.5);
                let shift = mid.normalize_or(Vec3::X) * 0.086;
                let glint_start = mid.lerp(start, 0.83) + shift;
                let glint_end = mid.lerp(end, 0.83) + shift;
                let gain = if (side + (time * 5.0) as u32).is_multiple_of(4) {
                    0.95
                } else {
                    0.21
                };
                self.solid(
                    orbit * beam(glint_start, glint_end, 0.064, 0.155),
                    signal(light, gain + 0.65 * pulse),
                );
                if side % 3 == 0 && radius > 1.7 {
                    self.solid(orbit * placed(start, Vec3(0.235, 0.235, 0.23)), BRACE);
                }
            }
        }
    }

    fn floor_lights(&mut self, phase: f32, pulse: f32) {
        for side in [-1.0, 1.0] {
            for i in 0..10 {
                let z = -4.75 + i as f32 * 1.12;
                let x = side * (2.42 + i as f32 * 0.36);
                let wave = (i as f32 / 10.0 - phase).abs();
                let light = signal(
                    ICE.lerp(WARM, i as f32 / 13.0),
                    0.18 + 0.72 * (1.0 - wave * 3.0).max(0.0),
                );
                self.block(Vec3(x, 0.164, z), Vec3(0.24, 0.04, 0.63), light);
            }
        }
        let rings = [
            (1.82, 0.50, ICE, 0.5 + 0.85 * pulse),
            (1.52, 0.665, WARM, 0.3 + 0.45 * pulse),
        ];
        for (radius, height, color, energy) in rings {
            let plate = placed(Vec3(0.0, height, CORE.2), Vec3(radius, 0.04, radius))
                * Mat4::rotation(Vec3::Y, PI / 12.0);
            self.builder.submit(MeshInstance::new(
                self.cylinder,
                plate,
                signal(color, energy),
            ));
            self.builder.submit(MeshInstance::new(
                self.cylinder,
                placed(
                    Vec3(0.0, height + 0.027, CORE.2),
                    Vec3(radius - 0.14, 0.015, radius - 0.14),
                ) * Mat4::rotation(Vec3::Y, PI / 12.0),
                PANEL,
            ));
        }
    }

    fn wall(&mut self, pulse: f32) {
        self.block(WALL_CENTER, WALL_SIZE, FRAME);
        let surface = WALL_CENTER + Vec3(0.0, 0.0, WALL_SIZE.2 * 0.5 + 0.025);
        self.block(surface, Vec3(2.08, 2.83, 0.06), PANEL);
        for column in 0..7 {
            let x = (column as f32 - 3.0) * 0.24;
            let y = if column % 2 == 0 { 0.43 } else { 0.33 };
            self.block(surface + Vec3(x, -0.30, 0.047), Vec3(0.10, y, 0.07), BRACE);
            self.block(
                surface + Vec3(x, -0.30 + y, 0.047),
                Vec3(0.10, 0.20, 0.07),
                BORDER,
            );
        }
        self.block(
            surface + Vec3(0.0, 1.24, 0.047),
            Vec3(1.83, 0.059, 0.07),
            signal(WARM, 0.45 + pulse * 0.46),
        );
        self.block(
            surface + Vec3(0.0, -1.20, 0.047),
            Vec3(1.83, 0.04, 0.07),
            signal(WARM, 0.26),
        );
    }
}

fn stage_props() -> Vec<Prop> {
    let mut props = Vec::with_capacity(144);
    let mut block = |center, size, material, mapped| {
        props.push(Prop {
            shape: Shape::Box,
            transform: placed(center, size),
            material,
            mapped,
        });
    };
    // The floor is a dark plinth broken into staggered, inset metal panels.
    block(Vec3(0.0, -0.35, -1.8), Vec3(27.0, 0.71, 22.0), BLACK, false);
    for row in 0..7 {
        for column in 0..8 {
            let x = (column as f32 - 3.5) * 2.68;
            let z = -7.3 + row as f32 * 2.21;
            let material = if (row + column) % 4 == 0 {
                BORDER
            } else {
                DECK
            };
            block(Vec3(x, 0.085, z), Vec3(2.60, 0.14, 2.12), material, true);
        }
    }
    // The back wall gives the bright signals a matte field.
    block(Vec3(0.0, 3.52, -6.3), Vec3(22.2, 7.1, 0.72), BLACK, false);
    block(
        Vec3(0.0, 6.87, -5.82),
        Vec3(20.5, 0.22, 0.35),
        BORDER,
        false,
    );
    block(Vec3(0.0, 1.52, -5.82), Vec3(20.5, 0.28, 0.35), FRAME, false);
    for side in [-1.0, 1.0] {
        block(
            Vec3(side * 5.03, 3.32, -5.86),
            Vec3(4.33, 3.65, 0.33),
            FRAME,
            true,
        );
        block(
            Vec3(side * 5.03, 3.32, -5.666),
            Vec3(3.92, 3.02, 0.08),
            BLACK,
            false,
        );
        block(
            Vec3(side * 5.03, 5.22, -5.63),
            Vec3(4.35, 0.06, 0.08),
            signal(ICE, 0.30),
            false,
        );
        block(
            Vec3(side * 8.59, 3.1, -4.5),
            Vec3(1.82, 6.11, 1.0),
            FRAME,
            true,
        );
        block(
            Vec3(side * 8.59, 3.15, -3.971),
            Vec3(1.54, 5.55, 0.12),
            PANEL,
            false,
        );
        block(
            Vec3(side * 8.60, 5.72, -3.88),
            Vec3(1.42, 0.072, 0.12),
            signal(WARM, 0.40),
            false,
        );
        for row in 0..4 {
            block(
                Vec3(side * 8.59, row as f32 * 1.08 + 0.93, -3.865),
                Vec3(1.18, 0.73, 0.073),
                BORDER,
                true,
            );
            block(
                Vec3(side * 8.59, row as f32 * 1.08 + 0.93, -3.816),
                Vec3(1.02, 0.038, 0.088),
                signal(WARM, 0.2 + row as f32 * 0.13),
                false,
            );
        }
        block(
            Vec3(side * 7.98, 0.43, 2.1),
            Vec3(1.07, 0.62, 6.4),
            BLACK,
            false,
        );
        block(
            Vec3(side * 7.98, 0.763, 2.1),
            Vec3(0.93, 0.075, 6.22),
            FRAME,
            true,
        );
        for index in 0..6 {
            block(
                Vec3(side * 7.98, 0.812, -0.60 + index as f32 * 1.02),
                Vec3(0.53, 0.037, 0.16),
                signal(ICE, 0.25),
                false,
            );
        }
    }
    // Speaker stacks, including the primary spatial audio source left of the dais.
    for side in [-1.0, 1.0] {
        let x = side * 5.25;
        block(Vec3(x, 0.65, -1.31), Vec3(1.69, 1.05, 1.55), FRAME, true);
        block(Vec3(x, 0.65, -0.51), Vec3(1.34, 0.79, 0.10), BLACK, false);
        block(
            Vec3(x, 0.25, -0.45),
            Vec3(1.36, 0.045, 0.11),
            signal(WARM, 0.45),
            false,
        );
        block(Vec3(x, 1.58, -1.16), Vec3(1.14, 0.95, 1.13), PANEL, true);
    }
    block(
        Vec3(WALL_CENTER.0, 0.154, WALL_CENTER.2),
        Vec3(2.64, 0.064, 0.63),
        FRAME,
        false,
    );
    block(
        Vec3(WALL_CENTER.0, 0.19, WALL_CENTER.2 + 0.27),
        Vec3(2.48, 0.022, 0.09),
        signal(WARM, 0.27),
        false,
    );

    for side in [-1.0, 1.0] {
        let x = side * 5.25;
        for (y, radius, material) in [
            (1.60, 0.42, BRACE),
            (1.60, 0.34, BLACK),
            (1.60, 0.13, signal(ICE, 0.49)),
        ] {
            let front = -0.51 + (0.42 - radius) * 0.46;
            props.push(Prop {
                shape: Shape::Cylinder,
                transform: Mat4::translation(Vec3(x, y, front))
                    * Mat4::rotation(Vec3::X, PI * 0.5)
                    * Mat4::scale(Vec3(radius, 0.11, radius)),
                material,
                mapped: false,
            });
        }

        let z = -4.82;
        let arch = [
            (7.74, 0.0),
            (7.74, 4.1),
            (5.80, 6.21),
            (3.72, 7.25),
            (0.0, 7.25),
        ];
        for pair in arch.windows(2) {
            let a = Vec3(side * pair[0].0, pair[0].1, z);
            let b = Vec3(side * pair[1].0, pair[1].1, z);
            props.push(Prop {
                shape: Shape::Box,
                transform: beam(a, b, 0.37, 0.48),
                material: FRAME,
                mapped: true,
            });
            let a = a + Vec3(side * 0.19, 0.0, 0.26);
            let b = b + Vec3(side * 0.19, 0.0, 0.26);
            props.push(Prop {
                shape: Shape::Box,
                transform: beam(a, b, 0.068, 0.10),
                material: signal(ICE, 0.53),
                mapped: false,
            });
        }
    }

    for (radius, y, height, material) in [
        (2.45, 0.255, 0.26, FRAME),
        (2.28, 0.427, 0.19, DECK),
        (1.72, 0.572, 0.17, BRACE),
        (1.05, 0.84, 0.36, PANEL),
        (0.67, 1.10, 0.18, FRAME),
        (0.46, 1.236, 0.12, signal(ICE, 0.50)),
    ] {
        props.push(Prop {
            shape: Shape::Cylinder,
            transform: placed(Vec3(0.0, y, CORE.2), Vec3(radius, height, radius))
                * Mat4::rotation(Vec3::Y, PI / 12.0),
            material,
            mapped: false,
        });
    }
    props
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReferenceRenderer;

    #[test]
    fn raised_wall_occults_the_emitter() {
        let open = Stage::audio_geometry(false);
        let closed = Stage::audio_geometry(true);
        assert!(!open.occluded && closed.occluded);
        assert_eq!(open.emitter, closed.emitter);
        assert_eq!(open.listener, closed.listener);
    }

    #[test]
    fn budget_selects_real_lods_and_baked_bodies_hit_the_floor() {
        let mut stage = Stage::new();
        stage.set_quality(StageQuality::High);
        let high = stage.frame(0., 0., 16. / 9., false);
        stage.set_quality(StageQuality::Low);
        let low = stage.frame(0., 0., 16. / 9., false);
        assert!(low.shadow_size < high.shadow_size && low.vertex_count < high.vertex_count);
        assert!(stage.bounce.iter().all(|y| *y >= 0.2249));
        assert!(stage.bounce.windows(3).any(|w| w[1] < w[0] && w[1] < w[2]));
    }
    #[test]
    fn stage_produces_animated_color_and_shadowed_geometry() {
        let mut stage = Stage::new();
        let mut raster = ReferenceRenderer::default();
        let packet = stage.frame(0.0, 0.0, 16.0 / 9.0, false);
        let first = raster
            .render(&packet, stage.vertices(), 160, 90)
            .unwrap()
            .to_vec();
        assert!(packet.vertex_count > 5000 && packet.vertex_count < 18_000);
        assert!(packet.shadow_size > 0);
        assert!(
            first
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[1] > 90)
                .count()
                > 1_000
        );
        assert!(stage.resident_bytes() > core::mem::size_of_val(stage.vertices()));
        let unshadowed_packet = EngineScene {
            shadow_size: 0,
            ..packet
        };
        let unshadowed = raster
            .render(&unshadowed_packet, stage.vertices(), 160, 90)
            .unwrap();
        assert!(
            first
                .as_chunks::<4>()
                .0
                .iter()
                .zip(unshadowed.as_chunks::<4>().0)
                .filter(|(shadowed, lit)| (lit[1] as i16 - shadowed[1] as i16) > 10)
                .count()
                > 80
        );
        let second = stage.frame(0.4, 0.7, 16.0 / 9.0, true);
        let second = raster.render(&second, stage.vertices(), 160, 90).unwrap();
        assert!(
            first
                .as_chunks::<4>()
                .0
                .iter()
                .zip(second.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count()
                > 1_000
        );
    }
}
