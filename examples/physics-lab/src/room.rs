//! The room's physics: the authored level plus the parts joints and code add.

use alloc::vec::Vec;

use engine::{
    level::{self, LevelProject},
    physics::LevelPhysics,
    scene::{
        BodyId, BoneDesc, CapsuleController, Chain, ChainCapsule, CharacterConfig, CharacterInput,
        CollisionFilter, ForceVolume, JointDesc, JointId, Pose, Quat, QueryFilter, Ragdoll, Vec3,
    },
};

const CRATES: usize = 6;

fn read(path: &str) -> Option<Vec<u8>> {
    let bytes: &[u8] = match path {
        "project.levels.json" => include_bytes!("../project.levels.json"),
        "levels/lab.json" => include_bytes!("../levels/lab.json"),
        "prefabs/crate.json" => include_bytes!("../prefabs/crate.json"),
        _ => return None,
    };
    Some(bytes.to_vec())
}

pub struct Room {
    pub level: level::Scene,
    pub physics: LevelPhysics,
    pub hero: CapsuleController,
    pub ragdoll: Ragdoll,
    pub banner: Chain,
    pub explosions: u32,
    door: JointId,
    platform_home: Pose,
    time: f32,
}

impl Room {
    pub fn new() -> Self {
        let project =
            LevelProject::load("project.levels.json", read).expect("embedded level is valid");
        let level = project.scene("lab").expect("lab scene").clone();
        let mut physics = LevelPhysics::build(&level, |_| None).expect("level physics is valid");

        // Joints and volumes are game rules, so they are added in code.
        let post = physics.body("door-post").expect("door post");
        let door_body = physics.body("door").expect("door");
        let door = physics
            .world
            .add_joint(
                JointDesc::hinge(post, door_body, Vec3(-3.0, 1.04, 2.0), Vec3::Y).limit(-2.0, 2.0),
            )
            .expect("door hinge");
        let pool = physics.collider("pool").expect("pool");
        physics.world.set_force_volume(
            pool,
            Some(ForceVolume::Buoyancy {
                density: 1.0,
                linear_drag: 2.0,
                angular_drag: 2.0,
            }),
        );
        let ragdoll = Ragdoll::build(&mut physics.world, &bones(Vec3(2.0, 2.2, 2.0)), {
            CollisionFilter::default()
        })
        .expect("ragdoll bones");
        let spawn = level.spawn("entry").expect("entry spawn").position;
        let banner = Chain::new(Vec3(0.0, 3.0, -9.0), Vec3(2.5, 3.0, -9.0), 16).expect("banner");
        let platform = physics.body("platform").expect("platform");
        let platform_home = physics.world.body(platform).expect("platform").pose();
        Self {
            hero: CapsuleController::new(CharacterConfig::default(), spawn.into()),
            level,
            physics,
            ragdoll,
            banner,
            explosions: 0,
            door,
            platform_home,
            time: 0.0,
        }
    }

    fn id(&self, object: &str) -> BodyId {
        self.physics.body(object).expect("level object")
    }

    pub fn position(&self, object: &str) -> Vec3 {
        self.physics
            .world
            .body(self.id(object))
            .map_or(Vec3::ZERO, |body| body.position())
    }

    pub fn step(&mut self, input: CharacterInput, seconds: f32) {
        self.time += seconds;
        let platform = self.id("platform");
        let mut target = self.platform_home;
        target.position.0 += 3.0 * libm::sinf(self.time * 0.6);
        let world = &mut self.physics.world;
        world.move_kinematic(platform, target);
        world.simulate(seconds);
        self.hero.step(world, input, seconds);
        let (_, capsule) = self.hero.capsule();
        let half = Vec3::Y * (self.hero.height() * 0.5 - self.hero.config.radius);
        self.banner.step(
            world,
            &[ChainCapsule {
                from: capsule.position - half,
                to: capsule.position + half,
                radius: self.hero.config.radius,
            }],
            seconds,
        );
    }

    pub fn explode(&mut self) {
        let bomb = self.level.object("bomb").expect("bomb");
        let center: Vec3 = bomb.world_transform.position.into();
        self.physics
            .world
            .explode(center, 4.0, 4.0, &QueryFilter::default());
        self.explosions += 1;
    }

    pub fn on_platform(&self) -> bool {
        self.hero.state().ground_collider == self.physics.collider("platform")
    }

    /// Crates of the tower still in their authored places.
    pub fn crates_standing(&self) -> usize {
        (1..=CRATES)
            .filter(|n| {
                let name = alloc::format!("crate-{n}");
                let authored: Vec3 = self
                    .level
                    .object(&name)
                    .expect("crate")
                    .world_transform
                    .position
                    .into();
                (self.position(&name) - authored).length() < 0.2
            })
            .count()
    }

    pub fn door_angle(&self) -> f32 {
        self.physics.world.joint_value(self.door).unwrap_or(0.0)
    }

    /// Height of the ragdoll's highest part.
    pub fn ragdoll_height(&self) -> f32 {
        self.ragdoll
            .poses(&self.physics.world)
            .iter()
            .fold(0.0, |high, pose| high.max(pose.position.1))
    }
}

/// Pelvis, chest, head, two arms and two legs.
fn bones(origin: Vec3) -> [BoneDesc; 7] {
    let bone = |parent: Option<usize>, offset: Vec3, radius, half, anchor: Vec3| BoneDesc {
        parent,
        pose: Pose::at(origin + offset),
        radius,
        half_height: half,
        anchor: origin + anchor,
        cone: 0.7,
        twist: (-0.4, 0.4),
        density: 1.0,
    };
    let lying = |mut bone: BoneDesc| {
        bone.pose.rotation = Quat::from_axis_angle(Vec3::Z, core::f32::consts::FRAC_PI_2);
        bone
    };
    [
        bone(None, Vec3::ZERO, 0.16, 0.08, Vec3::ZERO),
        bone(
            Some(0),
            Vec3(0.0, 0.45, 0.0),
            0.18,
            0.1,
            Vec3(0.0, 0.22, 0.0),
        ),
        bone(
            Some(1),
            Vec3(0.0, 0.9, 0.0),
            0.15,
            0.02,
            Vec3(0.0, 0.73, 0.0),
        ),
        lying(bone(
            Some(1),
            Vec3(-0.5, 0.55, 0.0),
            0.08,
            0.2,
            Vec3(-0.2, 0.55, 0.0),
        )),
        lying(bone(
            Some(1),
            Vec3(0.5, 0.55, 0.0),
            0.08,
            0.2,
            Vec3(0.2, 0.55, 0.0),
        )),
        bone(
            Some(0),
            Vec3(-0.12, -0.5, 0.0),
            0.1,
            0.22,
            Vec3(-0.12, -0.18, 0.0),
        ),
        bone(
            Some(0),
            Vec3(0.12, -0.5, 0.0),
            0.1,
            0.22,
            Vec3(0.12, -0.18, 0.0),
        ),
    ]
}
