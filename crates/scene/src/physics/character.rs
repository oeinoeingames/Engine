//! Character movement controllers.

use alloc::vec::Vec;

use super::{
    contact::{self, Scratch},
    BodyKind, Collider, ColliderId, CollisionFilter, PhysicsBody, PhysicsWorld, Pose, QueryFilter,
    RayHit, Shape,
};
use crate::{Quat, Vec3};

/// Applies world-space movement input, preserving analog magnitude up to
/// unit length. Works in either an XY plane or a 3D world.
pub struct CharacterController {
    pub filter: CollisionFilter,
    pub speed: f32,
}

impl CharacterController {
    pub fn step(
        &self,
        world: &PhysicsWorld,
        body: &mut PhysicsBody,
        direction: Vec3,
        seconds: f32,
    ) {
        if !seconds.is_finite()
            || seconds <= 0.0
            || !direction.is_finite()
            || !self.speed.is_finite()
            || self.speed < 0.0
        {
            return;
        }
        let direction = if direction.length() > 1.0 {
            direction.normalize_or(Vec3::ZERO)
        } else {
            direction
        };
        body.velocity = direction * self.speed;
        world.move_body(body, seconds, self.filter);
    }
}

/// Tuning of a `CapsuleController`. Lengths are world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterConfig {
    pub radius: f32,
    /// Total height including the round ends.
    pub height: f32,
    pub crouch_height: f32,
    /// Opposite of gravity. Use `-Vec3::Y` for Y-down 2D.
    pub up: Vec3,
    /// Steepest walkable slope in radians.
    pub max_slope: f32,
    pub step_height: f32,
    /// How far the ground may drop away while staying attached.
    pub snap_distance: f32,
    pub speed: f32,
    pub crouch_speed: f32,
    pub ground_acceleration: f32,
    pub air_acceleration: f32,
    pub gravity: f32,
    pub max_fall_speed: f32,
    pub jump_speed: f32,
    /// Fraction of upward speed kept when jump is released early.
    pub jump_cut: f32,
    /// Grace after walking off a ledge.
    pub coyote_time: f32,
    /// How long an early jump press is remembered.
    pub jump_buffer: f32,
    /// Mass used to push dynamic bodies.
    pub push_mass: f32,
    /// Speed lost per second by knockback.
    pub knockback_drag: f32,
    /// Gap kept between the capsule and surfaces.
    pub skin: f32,
    pub filter: CollisionFilter,
    /// World axis along which the character never moves.
    pub locked_axis: Option<usize>,
}

impl Default for CharacterConfig {
    fn default() -> Self {
        Self {
            radius: 0.4,
            height: 1.8,
            crouch_height: 1.0,
            up: Vec3::Y,
            max_slope: core::f32::consts::FRAC_PI_4,
            step_height: 0.35,
            snap_distance: 0.35,
            speed: 5.0,
            crouch_speed: 2.5,
            ground_acceleration: 200.0,
            air_acceleration: 20.0,
            gravity: 20.0,
            max_fall_speed: 40.0,
            jump_speed: 7.0,
            jump_cut: 0.5,
            coyote_time: 0.1,
            jump_buffer: 0.1,
            push_mass: 2.0,
            knockback_drag: 20.0,
            skin: 0.01,
            filter: CollisionFilter::ALL,
            locked_axis: None,
        }
    }
}

/// Intent for one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterInput {
    /// World-space movement. Analog magnitude is kept up to unit length.
    pub direction: Vec3,
    /// True only on the tick the button went down.
    pub jump_pressed: bool,
    pub jump_held: bool,
    pub crouch: bool,
    /// Fall through the one-way platform underfoot.
    pub drop_down: bool,
}

/// What the last step touched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterState {
    pub grounded: bool,
    pub ground_normal: Vec3,
    pub ground_collider: Option<ColliderId>,
    pub wall: bool,
    pub wall_normal: Vec3,
    pub ceiling: bool,
    /// Downward speed at the moment of landing, zero on other ticks.
    pub landing_speed: f32,
    pub crouching: bool,
    pub jumped: bool,
}

/// A kinematic capsule that walks, jumps and rides moving colliders. It is not
/// a body: rigid bodies are pushed by it but do not collide into it.
#[derive(Clone, Debug)]
pub struct CapsuleController {
    pub config: CharacterConfig,
    position: Vec3,
    velocity: Vec3,
    knockback: Vec3,
    state: CharacterState,
    coyote: f32,
    buffer: f32,
    jumping: bool,
    dropping: f32,
    /// Ground collider and where it was, to follow its motion.
    platform: Option<(ColliderId, Pose)>,
}

/// Per-step values shared by the movement phases.
struct Step {
    up: Vec3,
    shape: Shape,
    rotation: Quat,
    walkable: f32,
    seconds: f32,
    /// One-way surfaces currently being passed through.
    passing: Vec<ColliderId>,
}

fn flatten(v: Vec3, up: Vec3) -> Vec3 {
    v - up * v.dot(up)
}

fn approach(from: Vec3, to: Vec3, limit: f32) -> Vec3 {
    let delta = to - from;
    let length = delta.length();
    if length <= limit || length == 0.0 {
        to
    } else {
        from + delta * (limit / length)
    }
}

impl CapsuleController {
    /// `position` is the center of the standing capsule.
    pub fn new(config: CharacterConfig, position: Vec3) -> Self {
        Self {
            config,
            position: if position.is_finite() {
                position
            } else {
                Vec3::ZERO
            },
            velocity: Vec3::ZERO,
            knockback: Vec3::ZERO,
            state: CharacterState::default(),
            coyote: 0.0,
            buffer: 0.0,
            jumping: false,
            dropping: 0.0,
            platform: None,
        }
    }

    /// Center of the capsule.
    pub fn position(&self) -> Vec3 {
        self.position
    }

    pub fn velocity(&self) -> Vec3 {
        self.velocity
    }

    pub fn state(&self) -> CharacterState {
        self.state
    }

    pub fn height(&self) -> f32 {
        if self.state.crouching {
            self.config.crouch_height
        } else {
            self.config.height
        }
    }

    /// The bottom of the capsule.
    pub fn feet(&self) -> Vec3 {
        self.position - self.config.up.normalize_or(Vec3::Y) * (self.height() * 0.5)
    }

    /// Current collision shape and pose, for queries and drawing.
    pub fn capsule(&self) -> (Shape, Pose) {
        let radius = self.config.radius;
        (
            Shape::capsule(radius, (self.height() * 0.5 - radius).max(0.0)),
            Pose::new(
                self.position,
                Quat::from_arc(Vec3::Y, self.config.up.normalize_or(Vec3::Y)),
            ),
        )
    }

    /// Moves without sweeping and forgets ground and momentum.
    pub fn teleport(&mut self, position: Vec3) {
        if position.is_finite() {
            *self = Self {
                state: CharacterState {
                    crouching: self.state.crouching,
                    ..CharacterState::default()
                },
                ..Self::new(self.config, position)
            };
        }
    }

    /// Throws the character. The upward part leaves the ground.
    pub fn knockback(&mut self, velocity: Vec3) {
        if !velocity.is_finite() {
            return;
        }
        let up = self.config.up.normalize_or(Vec3::Y);
        let rise = velocity.dot(up);
        // The throw replaces walking momentum.
        self.velocity = up * self.velocity.dot(up);
        self.knockback = flatten(velocity, up);
        if rise > 0.0 {
            self.velocity = flatten(self.velocity, up) + up * rise;
            self.state.grounded = false;
            self.platform = None;
            self.jumping = false;
            self.coyote = 0.0;
        }
    }

    fn step_data(&self, world: &PhysicsWorld, seconds: f32) -> Step {
        let (shape, pose) = self.capsule();
        let up = self.config.up.normalize_or(Vec3::Y);
        let inner = Shape::capsule(
            (self.config.radius - self.config.skin).max(1.0e-3),
            (self.height() * 0.5 - self.config.radius).max(0.0),
        );
        let one_way = |_: ColliderId, c: &Collider| c.one_way().is_some();
        let passing = world.overlap_shape(
            &inner,
            pose,
            &QueryFilter::new(self.config.filter).matching(&one_way),
        );
        Step {
            up,
            shape,
            rotation: pose.rotation,
            walkable: libm::cosf(self.config.max_slope.clamp(0.0, 1.55)),
            seconds,
            passing,
        }
    }

    fn cast(&self, world: &PhysicsWorld, step: &Step, from: Vec3, delta: Vec3) -> Option<RayHit> {
        let dropping = self.dropping > 0.0;
        let passing = &step.passing;
        let blocks = |id: ColliderId, c: &Collider| {
            c.one_way()
                .is_none_or(|solid| !dropping && delta.dot(solid) < 0.0 && !passing.contains(&id))
        };
        let filter = QueryFilter::new(self.config.filter).matching(&blocks);
        let pose = Pose::new(from, step.rotation);
        world.cast_shape_within(&step.shape, pose, delta, self.config.skin, &filter)
    }

    /// The face normal just inside a contact on a ledge, if it is walkable.
    fn ledge(&self, world: &PhysicsWorld, step: &Step, hit: &RayHit) -> Option<(Vec3, Vec3)> {
        let inward = flatten(-hit.normal, step.up).normalize_or(Vec3::ZERO);
        let probe = hit.position + inward * 0.02;
        let face = world.raycast_filtered(
            probe + step.up * 0.05,
            probe - step.up * 0.1,
            self.config.filter,
        )?;
        (face.normal.dot(step.up) >= step.walkable).then_some((face.position, face.normal))
    }

    /// Advances one fixed tick. Call after `PhysicsWorld::simulate` so moving
    /// platforms are followed without lag.
    pub fn step(
        &mut self,
        world: &mut PhysicsWorld,
        input: CharacterInput,
        seconds: f32,
    ) -> CharacterState {
        if !(seconds.is_finite() && seconds > 0.0) || !input.direction.is_finite() {
            return self.state;
        }
        let config = self.config;
        let up = config.up.normalize_or(Vec3::Y);
        let was_grounded = self.state.grounded;
        let start = self.position;
        self.state.wall = false;
        self.state.wall_normal = Vec3::ZERO;
        self.state.ceiling = false;
        self.state.landing_speed = 0.0;
        self.state.jumped = false;
        self.dropping = (self.dropping - seconds).max(0.0);

        if input.drop_down
            && self
                .state
                .ground_collider
                .and_then(|id| world.collider(id))
                .is_some_and(|c| c.one_way().is_some())
        {
            self.dropping = 0.25;
            self.state.grounded = false;
            self.platform = None;
            self.coyote = 0.0;
        }
        self.crouch(world, input.crouch);
        let step = self.step_data(world, seconds);
        self.follow_platform(world, &step);
        self.push_out(world, &step);

        self.buffer = if input.jump_pressed {
            config.jump_buffer.max(seconds)
        } else {
            (self.buffer - seconds).max(0.0)
        };
        let mut grounded = self.state.grounded;
        self.coyote = if grounded {
            config.coyote_time
        } else {
            (self.coyote - seconds).max(0.0)
        };
        let mut vertical = self.velocity.dot(up);
        let direction = flatten(input.direction, up);
        let direction = if direction.length() > 1.0 {
            direction.normalize_or(Vec3::ZERO)
        } else {
            direction
        };
        let speed = if self.state.crouching {
            config.crouch_speed
        } else {
            config.speed
        };
        let acceleration = if grounded {
            config.ground_acceleration
        } else {
            config.air_acceleration
        };
        let planar = approach(
            flatten(self.velocity, up),
            direction * speed,
            acceleration * seconds,
        );
        if self.buffer > 0.0 && (grounded || self.coyote > 0.0) {
            vertical = config.jump_speed;
            grounded = false;
            self.jumping = true;
            self.state.jumped = true;
            self.buffer = 0.0;
            self.coyote = 0.0;
        }
        if self.jumping && !input.jump_held && vertical > 0.0 {
            vertical *= config.jump_cut.clamp(0.0, 1.0);
            self.jumping = false;
        }
        if grounded {
            vertical = 0.0;
        } else {
            vertical = (vertical - config.gravity * seconds).max(-config.max_fall_speed);
        }
        self.velocity = planar + up * vertical;

        let travel = (planar + self.knockback) * seconds;
        let motion = if grounded {
            // Follow the slope while keeping the horizontal speed.
            let n = self.state.ground_normal;
            travel - up * (travel.dot(n) / up.dot(n).max(0.1))
        } else {
            travel + up * (vertical * seconds)
        };
        self.knockback = approach(self.knockback, Vec3::ZERO, config.knockback_drag * seconds);
        self.slide(world, &step, motion, grounded);
        if self.state.ceiling && vertical > 0.0 {
            vertical = 0.0;
            self.jumping = false;
            self.velocity = flatten(self.velocity, up);
        }

        // Stay attached to descending ground, or detect a landing.
        let probe = if self.state.jumped || vertical > 0.0 {
            None
        } else if was_grounded && grounded {
            Some(config.step_height.max(config.snap_distance) + config.skin)
        } else {
            Some(config.skin * 2.0)
        };
        self.state.grounded = false;
        self.state.ground_collider = None;
        self.state.ground_normal = up;
        if let Some(length) = probe {
            if let Some(hit) = self.cast(world, &step, self.position, up * -length) {
                let normal = if hit.normal.dot(up) >= step.walkable {
                    Some(hit.normal)
                } else {
                    self.ledge(world, &step, &hit).map(|_| up)
                };
                if let Some(normal) = normal {
                    self.position -= up * hit.distance;
                    self.state.grounded = true;
                    self.state.ground_normal = normal;
                    self.state.ground_collider = hit.collider;
                }
            }
        }
        if self.state.grounded {
            if !was_grounded {
                self.state.landing_speed = (-vertical).max(0.0);
            }
            self.jumping = false;
            self.velocity = flatten(self.velocity, up);
        }
        if let Some(axis) = config.locked_axis.filter(|&a| a < 3) {
            let unit = [Vec3::X, Vec3::Y, Vec3::Z][axis];
            self.position += unit * (start - self.position).component(axis);
            self.velocity -= unit * self.velocity.component(axis);
        }
        self.platform = self
            .state
            .ground_collider
            .and_then(|id| Some((id, world.collider(id)?.pose())));
        self.state
    }

    fn crouch(&mut self, world: &PhysicsWorld, wanted: bool) {
        if wanted == self.state.crouching {
            return;
        }
        let config = self.config;
        let up = config.up.normalize_or(Vec3::Y);
        let feet = self.feet();
        if wanted {
            self.state.crouching = true;
        } else {
            let radius = (config.radius - config.skin).max(1.0e-3);
            let shape = Shape::capsule(radius, (config.height * 0.5 - config.radius).max(0.0));
            let center = feet + up * (config.height * 0.5 + config.skin);
            let pose = Pose::new(center, Quat::from_arc(Vec3::Y, up));
            let solid = |_: ColliderId, c: &Collider| c.one_way().is_none();
            let filter = QueryFilter::new(config.filter).matching(&solid);
            if !world.overlap_shape(&shape, pose, &filter).is_empty() {
                return;
            }
            self.state.crouching = false;
        }
        self.position = feet + up * (self.height() * 0.5);
    }

    fn follow_platform(&mut self, world: &PhysicsWorld, step: &Step) {
        let Some((id, before)) = self.platform.filter(|_| self.state.grounded) else {
            return;
        };
        let Some(now) = world.collider(id).map(Collider::pose) else {
            self.state.grounded = false;
            return;
        };
        if now == before {
            return;
        }
        let feet = self.feet();
        let delta = now.transform_point(before.inverse_transform_point(feet)) - feet;
        // Other walls still stop a carried character.
        let others = |other: ColliderId, c: &Collider| other != id && c.one_way().is_none();
        let filter = QueryFilter::new(self.config.filter).matching(&others);
        let pose = Pose::new(self.position, step.rotation);
        let skin = self.config.skin;
        let fraction = world
            .cast_shape_within(&step.shape, pose, delta, skin, &filter)
            .map_or(1.0, |hit| hit.distance / delta.length().max(1.0e-9));
        self.position += delta * fraction;
    }

    /// Resolves overlaps left by teleports or moving colliders.
    fn push_out(&mut self, world: &PhysicsWorld, step: &Step) {
        let mut scratch = Scratch::default();
        let mut manifolds = Vec::new();
        for _ in 0..4 {
            let pose = Pose::new(self.position, step.rotation);
            let solid = |_: ColliderId, c: &Collider| c.one_way().is_none();
            let filter = QueryFilter::new(self.config.filter).matching(&solid);
            let mut moved = false;
            for id in world.overlap_shape(&step.shape, pose, &filter) {
                let Some(c) = world.collider(id) else {
                    continue;
                };
                manifolds.clear();
                contact::collide(
                    (&step.shape, Pose::new(self.position, step.rotation)),
                    (c.shape(), c.pose()),
                    0.0,
                    &mut scratch,
                    &mut manifolds,
                );
                let deepest = manifolds
                    .iter()
                    .map(|m| (m.deepest().separation, m.normal))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((separation, normal)) = deepest.filter(|d| d.0 < -1.0e-4) {
                    self.position += normal * (separation - self.config.skin * 0.5);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn slide(&mut self, world: &mut PhysicsWorld, step: &Step, motion: Vec3, grounded: bool) {
        let up = step.up;
        let mut remaining = motion;
        let mut planes: [Vec3; 6] = [Vec3::ZERO; 6];
        for i in 0..planes.len() {
            let length = remaining.length();
            if length < 1.0e-6 {
                break;
            }
            let Some(hit) = self.cast(world, step, self.position, remaining) else {
                self.position += remaining;
                break;
            };
            let fraction = (hit.distance / length).clamp(0.0, 1.0);
            self.position += remaining * fraction;
            remaining = remaining * (1.0 - fraction);
            let mut normal = hit.normal;
            let rise = normal.dot(up);
            let walkable = rise >= step.walkable;
            if rise < -0.2 {
                self.state.ceiling = true;
            }
            self.push_body(world, step, &hit, motion);
            if !walkable && rise > -0.2 {
                if grounded && self.step_up(world, step, remaining) {
                    break;
                }
                if rise < step.walkable {
                    self.state.wall = true;
                    self.state.wall_normal = normal;
                }
                // Steep faces act as walls so they cannot be walked up.
                let projected = remaining - normal * remaining.dot(normal).min(0.0);
                if grounded || projected.dot(up) > motion.dot(up).max(0.0) {
                    normal = flatten(normal, up).normalize_or(normal);
                }
                let into = self.velocity.dot(normal).min(0.0);
                self.velocity -= normal * into;
                self.knockback -= normal * self.knockback.dot(normal).min(0.0);
            }
            if walkable && grounded {
                remaining -= up * (remaining.dot(normal) / up.dot(normal).max(0.1));
            } else {
                remaining -= normal * remaining.dot(normal).min(0.0);
            }
            // Two faces leave only their crease to move along.
            for &plane in &planes[..i] {
                if remaining.dot(plane) < -1.0e-7 {
                    let crease = plane.cross(normal).normalize_or(Vec3::ZERO);
                    remaining = crease * remaining.dot(crease);
                }
            }
            planes[i] = normal;
            if remaining.dot(motion) <= 0.0 {
                break;
            }
            // Lift off the surface so rounding does not report it again.
            remaining += normal * 1.0e-4;
        }
    }

    fn push_body(&self, world: &mut PhysicsWorld, step: &Step, hit: &RayHit, motion: Vec3) {
        let Some(id) = hit.body else {
            return;
        };
        let Some(body) = world.body(id).filter(|b| b.kind() == BodyKind::Dynamic) else {
            return;
        };
        let direction = flatten(-hit.normal, step.up).normalize_or(Vec3::ZERO);
        let wanted = motion.dot(direction) / step.seconds;
        let closing = wanted - body.velocity_at(hit.position).dot(direction);
        if closing > 0.0 {
            let mass = body.mass().min(self.config.push_mass.max(0.0));
            world.apply_impulse_at(id, direction * (mass * closing), hit.position);
        }
    }

    fn step_up(&mut self, world: &PhysicsWorld, step: &Step, remaining: Vec3) -> bool {
        let up = step.up;
        let height = self.config.step_height;
        let forward = flatten(remaining, up);
        if height <= 0.0 || forward.length() < 1.0e-5 {
            return false;
        }
        let rise = self
            .cast(world, step, self.position, up * height)
            .map_or(height, |hit| hit.distance);
        let raised = self.position + up * rise;
        let advance = self
            .cast(world, step, raised, forward)
            .map_or(forward.length(), |hit| hit.distance);
        if advance < 1.0e-4 {
            return false;
        }
        let ahead = raised + forward.normalize_or(Vec3::ZERO) * advance;
        let drop = rise + self.config.skin * 2.0;
        let Some(hit) = self.cast(world, step, ahead, up * -drop) else {
            return false;
        };
        let Some((surface, _)) = self.ledge(world, step, &hit) else {
            return false;
        };
        let landing = ahead - up * hit.distance;
        // Measure from the feet so an edge cannot be climbed in stages.
        let ledge = (surface - self.feet()).dot(up);
        let gain = (landing - self.position).dot(up);
        if ledge > height || gain <= 1.0e-4 {
            return false;
        }
        self.position = landing;
        true
    }
}
