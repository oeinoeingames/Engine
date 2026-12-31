#![no_std]

extern crate alloc;

mod draw;
pub use draw::{DrawPlan, DrawRange, FixedVertices};
mod animation;
mod camera;
mod environment;
mod math;
pub use environment::Environment;
mod mesh;
pub mod model;
pub use model::{Animator, Model, ModelData, Repeat};
mod physics;
mod raster;
mod stage;
mod surface;
pub use surface::SurfaceMaps;

pub use animation::{AnimationClip, Joint, Keyframe, Rig, RigError, SkinWeights, Transform};
pub use camera::{Camera2d, OrbitCamera};
pub use math::{Mat3, Mat4, Quat, Vec2, Vec3};
pub use mesh::{
    Camera, DirectionalLight, Lod, Material, Mesh, MeshError, MeshInstance, NormalMap, SceneBuilder,
};
/// A physics constraint. `Joint` alone names an animation joint.
pub use physics::Joint as PhysicsJoint;
pub use physics::{
    launch_velocity, separate_agents, Aabb, Agent, BlastHit, BodyDesc, BodyId, BodyKind, BoneDesc,
    CapsuleController, Chain, ChainCapsule, CharacterConfig, CharacterController, CharacterInput,
    CharacterState, Collider, ColliderDesc, ColliderId, ColliderKind, CollisionFilter,
    ContactEvent, ContactPhase, DebugOptions, ForceVolume, HeightField, HitTracker, Homing, Hull,
    JointDesc, JointEvent, JointId, JointKind, LineColor, MassProperties, Motor, OverlapEvent,
    PhysicsBody, PhysicsError, PhysicsWorld, PointHit, Pose, Projectile, ProjectileHit,
    ProjectileOutcome, QueryFilter, QueryPredicate, Ragdoll, RayHit, RigidBody, Shape,
    SimulationSettings, Spring, TriMesh, TriggerEvent, TriggerPhase, TriggerTracker,
    MAX_HULL_VERTICES,
};
pub use raster::{
    DebugSettings, DebugView, PixelProbe, RasterError, ReferenceRenderer, SurfaceSample,
};
pub use stage::{Stage, StageAudio, StageQuality};

/// World-space triangle vertex shared by the native renderers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EngineVertex {
    pub position: [f32; 3],
    pub roughness: f32,
    pub normal: [f32; 3],
    pub metallic: f32,
    pub albedo: [f32; 3],
    pub emissive: f32,
    pub tangent: [f32; 3],
    pub handedness: f32,
    pub uv: [f32; 2],
    pub mapped: f32,
    pub occlusion: f32,
    pub uv_rect: [f32; 4],
    pub emission: [f32; 3],
    pub alpha_cutoff: f32,
}

/// Finite-radius, unshadowed point light. A zero radius disables its slot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PointLight {
    pub position: [f32; 3],
    pub radius: f32,
    pub color: [f32; 3],
    pub intensity: f32,
}

/// Soft light drawn over the lit world and below the overlay. Layout matches
/// EngineEffect. Only hosts with `engine::host::EFFECTS` draw it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effect {
    pub start: [f32; 3],
    /// World units. Coverage falls off quadratically to zero at this distance.
    pub radius: f32,
    /// Equal to `start` for a disc facing the camera, otherwise a flat-ended line.
    pub end: [f32; 3],
    pub intensity: f32,
    /// sRGB, applied after tone mapping.
    pub color: [f32; 3],
    /// 0 adds light, 1 blends over the scene.
    pub opacity: f32,
    /// World units over which a surface in front hides the effect.
    pub softness: f32,
    /// Smallest radius as a fraction of the frame height.
    pub min_screen: f32,
    /// Largest radius as a fraction of the frame height. Zero means no limit.
    pub max_screen: f32,
    pub reserved: f32,
}
impl Effect {
    /// An additive disc that fades behind nearer surfaces.
    pub fn glow(center: Vec3, radius: f32, color: [f32; 3], intensity: f32) -> Self {
        Self::line(center, center, radius, color, intensity)
    }
    pub fn line(start: Vec3, end: Vec3, radius: f32, color: [f32; 3], intensity: f32) -> Self {
        Self {
            start: start.to_array(),
            end: end.to_array(),
            radius,
            color,
            intensity,
            softness: radius,
            ..Self::default()
        }
    }
}

/// Native frame packet. Matrices use column vectors and column-major storage.
/// This packet borrows its owner's vertex buffer. Consume it before another
/// frame is built or its owner is dropped.
#[repr(C)]
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct EngineScene {
    #[serde(skip)]
    pub vertices: *const EngineVertex,
    pub vertex_count: u32,
    pub shadow_size: u32,
    pub view_projection: [f32; 16],
    pub light_view_projection: [f32; 16],
    pub eye: [f32; 3],
    pub ambient: f32,
    pub to_light: [f32; 3],
    pub intensity: f32,
    pub light_color: [f32; 3],
    pub reserved: f32,
    pub clear_rgb: [f32; 3],
    pub pad: f32,
    pub points: [PointLight; 2],
}

/// Anti-aliasing for the 3D pass. Values match EngineAntiAliasing.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
#[serde(rename_all = "lowercase")]
pub enum AntiAliasing {
    #[default]
    Off = 0,
    Fxaa = 1,
    Msaa2x = 2,
    Msaa4x = 4,
}
impl EngineScene {
    /// Uniforms for renderers of [`Effect`]: the view projection, then width,
    /// height and projected scale, then how to turn depth into distance. Depth
    /// follows clip z = offset * clip w + numerator.
    pub fn effect_view(&self, width: u32, height: u32) -> [f32; 24] {
        let m = &self.view_projection;
        let row = |i: usize| Vec3(m[i], m[i + 4], m[i + 8]);
        let (z, w) = (row(2), row(3));
        let scale = w.dot(w);
        let perspective = scale > 1e-8;
        let (offset, numerator) = if perspective {
            let offset = z.dot(w) / scale;
            (offset, (m[14] - offset * m[15]) / libm::sqrtf(scale))
        } else {
            (0., 0.)
        };
        let mut view = [0.; 24];
        view[..16].copy_from_slice(m);
        view[16..19].copy_from_slice(&[width as f32, height as f32, row(1).length()]);
        view[20..].copy_from_slice(&[
            numerator,
            offset,
            1. / z.length().max(1e-8),
            f32::from(u8::from(perspective)),
        ]);
        view
    }
    pub fn set_anti_aliasing(&mut self, mode: AntiAliasing) {
        self.reserved = mode as u8 as f32;
    }
    pub fn anti_aliasing(&self) -> AntiAliasing {
        match self.reserved {
            1. => AntiAliasing::Fxaa,
            2. => AntiAliasing::Msaa2x,
            4. => AntiAliasing::Msaa4x,
            _ => AntiAliasing::Off,
        }
    }
    pub fn set_msaa_4x(&mut self, enabled: bool) {
        self.set_anti_aliasing(if enabled {
            AntiAliasing::Msaa4x
        } else {
            AntiAliasing::Off
        });
    }
}

impl Default for EngineScene {
    fn default() -> Self {
        Self {
            vertices: core::ptr::null(),
            vertex_count: 0,
            shadow_size: 0,
            view_projection: Mat4::IDENTITY.to_cols_array(),
            light_view_projection: Mat4::IDENTITY.to_cols_array(),
            eye: [0.0; 3],
            ambient: 0.0,
            to_light: [0.0, 1.0, 0.0],
            intensity: 0.0,
            light_color: [1.0; 3],
            // Edges are smoothed unless a game turns it off. A Switch cannot
            // afford multisampling at 60 fps, so there the default is FXAA.
            reserved: if cfg!(target_os = "none") {
                AntiAliasing::Fxaa
            } else {
                AntiAliasing::Msaa4x
            } as u8 as f32,
            clear_rgb: [0.0; 3],
            pad: 0.0,
            points: [PointLight::default(); 2],
        }
    }
}

const _: () = {
    assert!(core::mem::size_of::<EngineVertex>() == 112);
    assert!(core::mem::offset_of!(EngineVertex, roughness) == 12);
    assert!(core::mem::offset_of!(EngineVertex, metallic) == 28);
    assert!(core::mem::offset_of!(EngineVertex, emissive) == 44);
    assert!(core::mem::offset_of!(EngineVertex, tangent) == 48);
    assert!(core::mem::offset_of!(EngineVertex, uv) == 64);
    assert!(core::mem::offset_of!(EngineVertex, uv_rect) == 80);
    assert!(core::mem::offset_of!(EngineVertex, emission) == 96);
    assert!(core::mem::size_of::<PointLight>() == 32);
    assert!(core::mem::offset_of!(EngineScene, vertex_count) == core::mem::size_of::<usize>());
    assert!(
        core::mem::offset_of!(EngineScene, view_projection) == core::mem::size_of::<usize>() + 8
    );
    assert!(core::mem::size_of::<EngineScene>() == core::mem::size_of::<usize>() + 264);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_view_recovers_distance_from_depth() {
        let camera = Camera {
            eye: Vec3(3., 2., 5.),
            target: Vec3(-1., 1., 0.),
            up: Vec3::Y,
            vertical_fov: 0.96,
            aspect: 1.6,
            near: 0.1,
            far: 420.,
        };
        let matrix = camera.view_projection();
        let scene = EngineScene {
            view_projection: matrix.to_cols_array(),
            ..EngineScene::default()
        };
        let view = scene.effect_view(1280, 800);
        assert!((view[18] - 1. / libm::tanf(0.48)).abs() < 1e-4);
        let forward = (camera.target - camera.eye).normalize_or(Vec3::Y);
        for distance in [0.5, 4., 60.] {
            let Vec3(x, y, z) = camera.eye + forward * distance;
            let clip = matrix.transform_homogeneous([x, y, z, 1.]);
            let found = view[20] / (clip[2] / clip[3] - view[21]);
            assert!((found / distance - 1.).abs() < 0.01, "{found} {distance}");
        }
        // Depth is already linear without perspective.
        let flat = EngineScene::default().effect_view(1, 1);
        assert_eq!(flat[20..], [0., 0., 1., 0.]);
    }
}
