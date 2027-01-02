//! Each case builds a world once and returns a closure that does one tick of
//! work. The closure returns a count proving the work happened.

use crate::Rand;
use engine::diagnostics::Timer;
use engine::graphics::{rgb, rgba, Atlas, Canvas, Flip, Rect, Texture};
use engine::scene::*;
use std::collections::VecDeque;

const DT: f32 = 1.0 / 60.0;

pub type Step = Box<dyn FnMut() -> u64>;

pub struct Case {
    pub group: &'static str,
    pub name: &'static str,
    pub n: usize,
    /// Ticks run before measuring.
    pub warm: usize,
    pub make: fn(usize) -> Step,
}

pub struct Row {
    pub group: &'static str,
    pub name: &'static str,
    pub n: usize,
    pub setup_ms: f64,
    pub samples: usize,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub work: u64,
}

impl Row {
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{}\t{}\t{:.0}",
            self.group,
            self.name,
            self.n,
            self.mean_ms,
            self.p95_ms,
            self.max_ms,
            self.work,
            self.samples,
            self.setup_ms
        )
    }
}

pub const HEADER: &str = "group\tcase\tn\tmean_ms\tp95_ms\tmax_ms\twork\tsamples\tsetup_ms";

/// `min_sample_ms` batches fast cases for coarse clocks.
pub fn run(case: &Case, budget_ms: f64, min_sample_ms: f64) -> Row {
    let ms = |t: Timer| t.elapsed_ns() as f64 * 1e-6;
    let setup = Timer::start(true);
    let mut step = (case.make)(case.n);
    for _ in 0..case.warm {
        step();
    }
    let setup_ms = ms(setup);
    let probe = Timer::start(true);
    let mut work = step();
    let once = ms(probe).max(1e-4);
    let batch = ((min_sample_ms / once).ceil() as usize).clamp(1, 2000);
    let mut times = Vec::new();
    let mut total = 0.0;
    while times.len() < 200 && (times.len() < 12 || total < budget_ms) {
        let timer = Timer::start(true);
        for _ in 0..batch {
            work = step();
        }
        let elapsed = ms(timer);
        total += elapsed;
        times.push(elapsed / batch as f64);
        if total > budget_ms * 6.0 && times.len() >= 4 {
            break;
        }
    }
    times.sort_by(f64::total_cmp);
    Row {
        group: case.group,
        name: case.name,
        n: case.n,
        setup_ms,
        samples: times.len(),
        mean_ms: times.iter().sum::<f64>() / times.len() as f64,
        p95_ms: times[(times.len() * 95 / 100).min(times.len() - 1)],
        max_ms: times[times.len() - 1],
        work,
    }
}

// ---------------------------------------------------------------- helpers

fn ground(world: &mut PhysicsWorld, half: f32) {
    world.add_collider(Aabb::new(Vec3(-half, -1.0, -half), Vec3(half, 0.0, half)));
}

fn boxed(half: Vec3) -> ColliderDesc {
    ColliderDesc::new(Shape::cuboid(half))
}

fn body(world: &mut PhysicsWorld, desc: BodyDesc, shape: ColliderDesc) -> BodyId {
    let id = world.add_body(desc).expect("body");
    world.insert_collider(shape, Some(id)).expect("collider");
    id
}

fn restless(position: Vec3) -> BodyDesc {
    BodyDesc {
        can_sleep: false,
        ..BodyDesc::dynamic(position)
    }
}

fn simulate(mut world: PhysicsWorld, work: fn(&PhysicsWorld) -> u64) -> Step {
    Box::new(move || {
        world.simulate(DT);
        work(&world)
    })
}

fn contacts(w: &PhysicsWorld) -> u64 {
    w.contact_events().len() as u64
}

/// Static boxes spread through a 200 x 20 x 200 volume.
fn city(count: usize) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    let mut r = Rand(7);
    for _ in 0..count {
        let c = Vec3(
            r.range(-100.0, 100.0),
            r.range(0.0, 20.0),
            r.range(-100.0, 100.0),
        );
        world.add_collider(Aabb::from_center_half_size(c, Vec3(0.5, 0.5, 0.5)));
    }
    world
}

fn terrain_height(x: f32, z: f32) -> f32 {
    libm::sinf(x * 0.11) * 2.0 + libm::cosf(z * 0.13) * 2.0
}

/// A 100 x 100 terrain of `cells` x `cells` quads.
pub fn terrain(cells: usize) -> (Vec<Vec3>, Vec<u32>) {
    let step = 100.0 / cells as f32;
    let mut points = Vec::new();
    for z in 0..=cells {
        for x in 0..=cells {
            let (px, pz) = (x as f32 * step - 50.0, z as f32 * step - 50.0);
            points.push(Vec3(px, terrain_height(px, pz), pz));
        }
    }
    let mut indices = Vec::new();
    let row = cells as u32 + 1;
    for z in 0..cells as u32 {
        for x in 0..cells as u32 {
            let a = z * row + x;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    (points, indices)
}

fn mesh_world(cells: usize) -> PhysicsWorld {
    let (points, indices) = terrain(cells);
    let shape = Shape::Mesh(TriMesh::new(&points, &indices).expect("terrain").into());
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(ColliderDesc::new(shape), None)
        .expect("terrain");
    world
}

fn field_world(cells: usize) -> PhysicsWorld {
    let side = cells + 1;
    let step = 100.0 / cells as f32;
    let mut heights = Vec::new();
    for z in 0..side {
        for x in 0..side {
            heights.push(terrain_height(
                x as f32 * step - 50.0,
                z as f32 * step - 50.0,
            ));
        }
    }
    let field = HeightField::new(side, side, step, step, heights).expect("field");
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(ColliderDesc::new(Shape::HeightField(field.into())), None)
        .expect("field");
    world
}

// ---------------------------------------------------------------- rigid bodies

fn stacks(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 200.0);
    let side = (n as f32 / 5.0).sqrt().ceil() as usize;
    for i in 0..n {
        let tower = i / 5;
        let p = Vec3(
            (tower % side) as f32 * 2.0 - side as f32,
            0.5 + (i % 5) as f32,
            (tower / side) as f32 * 2.0 - side as f32,
        );
        body(&mut world, restless(p), boxed(Vec3(0.5, 0.5, 0.5)));
    }
    simulate(world, contacts)
}

fn heap(n: usize) -> Step {
    let mut world = field_world(100);
    let mut r = Rand(3);
    let hull: Vec<Vec3> = (0..12)
        .map(|_| Vec3(r.range(-0.5, 0.5), r.range(-0.5, 0.5), r.range(-0.5, 0.5)))
        .collect();
    let hull = Shape::hull(&hull).expect("hull");
    for i in 0..n {
        let shape = match i % 4 {
            0 => Shape::sphere(0.4),
            1 => Shape::capsule(0.3, 0.3),
            2 => Shape::cuboid(Vec3(0.4, 0.3, 0.5)),
            _ => hull.clone(),
        };
        let p = Vec3(
            r.range(-12.0, 12.0),
            r.range(5.0, 25.0),
            r.range(-12.0, 12.0),
        );
        body(&mut world, restless(p), ColliderDesc::new(shape));
    }
    simulate(world, contacts)
}

fn sleeping(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 500.0);
    let side = (n as f32).sqrt().ceil() as usize;
    for i in 0..n {
        let p = Vec3(
            (i % side) as f32 * 2.0 - side as f32,
            0.5,
            (i / side) as f32 * 2.0 - side as f32,
        );
        body(&mut world, BodyDesc::dynamic(p), boxed(Vec3(0.5, 0.5, 0.5)));
    }
    simulate(world, |w| {
        w.bodies().filter(|(_, b)| b.is_sleeping()).count() as u64
    })
}

fn static_only(n: usize) -> Step {
    simulate(city(n), contacts)
}

fn planar(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    let wall = |w: &mut PhysicsWorld, a: Vec3, b: Vec3| {
        w.add_collider(Aabb::new(a, b));
    };
    wall(&mut world, Vec3(-21.0, -1.0, -1.0), Vec3(21.0, 0.0, 1.0));
    wall(&mut world, Vec3(-21.0, 0.0, -1.0), Vec3(-20.0, 100.0, 1.0));
    wall(&mut world, Vec3(20.0, 0.0, -1.0), Vec3(21.0, 100.0, 1.0));
    let mut r = Rand(5);
    for i in 0..n {
        let p = Vec3(
            -19.0 + (i % 48) as f32 * 0.8,
            0.5 + (i / 48) as f32 * 0.8,
            0.0,
        );
        let shape = if r.unit() < 0.5 {
            Shape::sphere(0.35)
        } else {
            Shape::cuboid(Vec3(0.35, 0.35, 0.35))
        };
        let desc = BodyDesc {
            can_sleep: false,
            ..BodyDesc::dynamic(p).planar()
        };
        body(&mut world, desc, ColliderDesc::new(shape));
    }
    simulate(world, contacts)
}

fn chains_joint(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    for chain in 0..n / 20 {
        let x = chain as f32 * 2.0;
        let mut previous = world
            .add_body(BodyDesc::fixed(Vec3(x, 20.0, 0.0)))
            .expect("anchor");
        for link in 0..20 {
            let p = Vec3(x + link as f32 * 0.5 + 0.25, 20.0, 0.0);
            let id = body(&mut world, restless(p), boxed(Vec3(0.2, 0.1, 0.1)));
            let anchor = Vec3(x + link as f32 * 0.5, 20.0, 0.0);
            world
                .add_joint(JointDesc::ball(previous, id, anchor, Vec3::X))
                .expect("joint");
            previous = id;
        }
    }
    simulate(world, |w| w.joints().count() as u64)
}

fn bones() -> Vec<BoneDesc> {
    let bone = |parent, x: f32, y: f32, half: f32, anchor: Vec3| BoneDesc {
        parent,
        pose: Pose::at(Vec3(x, y, 0.0)),
        radius: 0.12,
        half_height: half,
        anchor,
        cone: 0.7,
        twist: (-0.4, 0.4),
        density: 1.0,
    };
    let mut list = vec![
        bone(None, 0.0, 1.0, 0.1, Vec3::ZERO),
        bone(Some(0), 0.0, 1.4, 0.15, Vec3(0.0, 1.2, 0.0)),
        bone(Some(1), 0.0, 1.85, 0.05, Vec3(0.0, 1.7, 0.0)),
    ];
    for (parent, x) in [(1, -0.35), (1, 0.35)] {
        let upper = list.len();
        list.push(bone(Some(parent), x, 1.35, 0.15, Vec3(x, 1.55, 0.0)));
        list.push(bone(Some(upper), x, 0.9, 0.15, Vec3(x, 1.12, 0.0)));
    }
    for x in [-0.15, 0.15] {
        let upper = list.len();
        list.push(bone(Some(0), x, 0.65, 0.15, Vec3(x, 0.85, 0.0)));
        list.push(bone(Some(upper), x, 0.2, 0.15, Vec3(x, 0.42, 0.0)));
    }
    list
}

fn ragdolls(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 100.0);
    let template = bones();
    for i in 0..n {
        let offset = Vec3(
            (i % 6) as f32 * 1.2,
            (i / 36) as f32 * 2.0,
            (i / 6 % 6) as f32 * 1.2,
        );
        let moved: Vec<BoneDesc> = template
            .iter()
            .map(|b| BoneDesc {
                pose: Pose::at(b.pose.position + offset),
                anchor: b.anchor + offset,
                ..*b
            })
            .collect();
        Ragdoll::build(&mut world, &moved, CollisionFilter::ALL).expect("ragdoll");
    }
    simulate(world, contacts)
}

fn bullets(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    world.gravity = Vec3::ZERO;
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        for sign in [-1.0, 1.0] {
            let half = Vec3::ONE * 11.0 - axis * 10.5;
            world.add_collider(Aabb::from_center_half_size(axis * (sign * 10.5), half));
        }
    }
    let mut r = Rand(11);
    let mut ids = Vec::new();
    for _ in 0..n {
        let p = Vec3(r.range(-9.0, 9.0), r.range(-9.0, 9.0), r.range(-9.0, 9.0));
        let v = Vec3(
            r.range(-80.0, 80.0),
            r.range(-80.0, 80.0),
            r.range(-80.0, 80.0),
        );
        let desc = BodyDesc {
            linear_velocity: v,
            bullet: true,
            ..restless(p)
        };
        let shape = ColliderDesc::new(Shape::sphere(0.1)).material(0.0, 1.0);
        ids.push((body(&mut world, desc, shape), v));
    }
    Box::new(move || {
        for (id, v) in &mut ids {
            // Keep them fast so the sweep stays in use.
            let b = world.body(*id).expect("bullet");
            let now = b.linear_velocity();
            if now.length() < 40.0 {
                *v = -*v;
                world.set_velocity(*id, *v, Vec3::ZERO);
            }
        }
        world.simulate(DT);
        world
            .bodies()
            .filter(|(_, b)| {
                let p = b.position();
                p.0.abs() < 10.0 && p.1.abs() < 10.0 && p.2.abs() < 10.0
            })
            .count() as u64
    })
}

fn triggers(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    let mut r = Rand(13);
    for _ in 0..n {
        let p = Vec3(r.range(-50.0, 50.0), 0.0, r.range(-50.0, 50.0));
        world
            .insert_collider(boxed(Vec3(1.0, 1.0, 1.0)).at(p).trigger(), None)
            .expect("trigger");
    }
    let movers: Vec<(BodyId, Vec3)> = (0..500)
        .map(|_| {
            let p = Vec3(r.range(-50.0, 50.0), 0.0, r.range(-50.0, 50.0));
            (
                body(
                    &mut world,
                    BodyDesc::kinematic(p),
                    ColliderDesc::new(Shape::sphere(0.5)),
                ),
                p,
            )
        })
        .collect();
    let mut tick = 0.0_f32;
    Box::new(move || {
        tick += DT;
        for (i, (id, home)) in movers.iter().enumerate() {
            let sway = libm::sinf(tick * 2.0 + i as f32) * 2.0;
            world.move_kinematic(*id, Pose::at(*home + Vec3(sway, 0.0, 0.0)));
        }
        world.simulate(DT);
        world.trigger_events().len() as u64
    })
}

fn buoyancy(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 30.0);
    let pool = world
        .insert_collider(
            boxed(Vec3(20.0, 2.0, 20.0))
                .at(Vec3(0.0, 2.0, 0.0))
                .trigger(),
            None,
        )
        .expect("pool");
    world.set_force_volume(
        pool,
        Some(ForceVolume::Buoyancy {
            density: 1.0,
            linear_drag: 2.0,
            angular_drag: 2.0,
        }),
    );
    for i in 0..n {
        let p = Vec3(
            (i % 20) as f32 * 1.5 - 15.0,
            3.0,
            (i / 20) as f32 * 1.5 - 15.0,
        );
        body(
            &mut world,
            restless(p),
            boxed(Vec3(0.4, 0.4, 0.4)).density(0.5),
        );
    }
    simulate(world, |w| w.trigger_events().len() as u64)
}

/// Fire and expire 100 projectiles a tick among `n` static colliders.
fn churn(n: usize) -> Step {
    let mut world = city(n);
    let mut live = VecDeque::new();
    let mut r = Rand(17);
    Box::new(move || {
        for _ in 0..100 {
            let p = Vec3(r.range(-90.0, 90.0), 40.0, r.range(-90.0, 90.0));
            live.push_back(body(
                &mut world,
                BodyDesc::dynamic(p),
                ColliderDesc::new(Shape::sphere(0.1)),
            ));
        }
        while live.len() > 100 {
            world.remove_body(live.pop_front().expect("live"));
        }
        100
    })
}

/// 15 bone hitboxes on each of `n` kinematic characters, posed every tick.
fn bone_hitboxes(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    let mut rigs = Vec::new();
    for c in 0..n {
        let home = Vec3((c % 20) as f32 * 3.0, 0.0, (c / 20) as f32 * 3.0);
        let id = world.add_body(BodyDesc::kinematic(home)).expect("body");
        let parts: Vec<ColliderId> = (0..15)
            .map(|b| {
                let shape = ColliderDesc::new(Shape::capsule(0.1, 0.15)).at(Vec3(
                    0.0,
                    b as f32 * 0.12,
                    0.0,
                ));
                world.insert_collider(shape, Some(id)).expect("bone")
            })
            .collect();
        rigs.push(parts);
    }
    let mut tick = 0.0_f32;
    Box::new(move || {
        tick += DT;
        let mut moved = 0;
        for parts in &rigs {
            for (b, &id) in parts.iter().enumerate() {
                let x = libm::sinf(tick * 5.0 + b as f32) * 0.2;
                let pose = Pose::at(Vec3(x, b as f32 * 0.12, 0.0));
                moved += u64::from(world.set_collider_pose(id, pose));
            }
        }
        moved
    })
}

/// The same hitboxes as free trigger colliders.
fn free_hitboxes(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    let mut parts = Vec::new();
    for c in 0..n {
        let home = Vec3((c % 20) as f32 * 3.0, 0.0, (c / 20) as f32 * 3.0);
        for b in 0..15 {
            let p = home + Vec3(0.0, b as f32 * 0.12, 0.0);
            let shape = ColliderDesc::new(Shape::capsule(0.1, 0.15)).at(p).trigger();
            parts.push((world.insert_collider(shape, None).expect("bone"), p));
        }
    }
    let mut tick = 0.0_f32;
    Box::new(move || {
        tick += DT;
        let mut moved = 0;
        for (b, &(id, home)) in parts.iter().enumerate() {
            let x = libm::sinf(tick * 5.0 + b as f32) * 0.2;
            let pose = Pose::at(home + Vec3(x, 0.0, 0.0));
            moved += u64::from(world.set_collider_pose(id, pose));
        }
        moved
    })
}

fn snapshot(n: usize) -> Step {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 200.0);
    for i in 0..n {
        let p = Vec3((i % 40) as f32 * 2.0, 0.5, (i / 40) as f32 * 2.0);
        body(&mut world, restless(p), boxed(Vec3(0.5, 0.5, 0.5)));
    }
    world.simulate(DT);
    Box::new(move || {
        let copy = world.clone();
        copy.state_hash() & 0xffff
    })
}

// ---------------------------------------------------------------- queries

fn queries(
    world: PhysicsWorld,
    count: usize,
    mut query: impl FnMut(&PhysicsWorld, &mut Rand) -> u64 + 'static,
) -> Step {
    Box::new(move || {
        let mut r = Rand(99);
        let mut hits = 0;
        for _ in 0..count {
            hits += query(&world, &mut r);
        }
        hits
    })
}

fn point(r: &mut Rand) -> Vec3 {
    Vec3(
        r.range(-100.0, 100.0),
        r.range(0.0, 20.0),
        r.range(-100.0, 100.0),
    )
}

fn ray_short(n: usize) -> Step {
    queries(city(n), 1000, |w, r| {
        let a = point(r);
        u64::from(w.raycast(a, a + Vec3(3.0, -4.0, 0.0)).is_some())
    })
}

fn ray_long(n: usize) -> Step {
    queries(city(n), 1000, |w, r| {
        let (a, b) = (point(r), point(r));
        u64::from(w.raycast(a, b).is_some())
    })
}

fn ray_all(n: usize) -> Step {
    queries(city(n), 200, |w, r| {
        let (a, b) = (point(r), point(r));
        w.raycast_all(a, b, &QueryFilter::default()).len() as u64
    })
}

fn mesh_down(cells: usize) -> Step {
    queries(mesh_world(cells), 1000, |w, r| {
        let a = Vec3(r.range(-45.0, 45.0), 10.0, r.range(-45.0, 45.0));
        u64::from(w.raycast(a, a - Vec3(0.0, 20.0, 0.0)).is_some())
    })
}

/// A line of sight across the terrain.
fn mesh_across(cells: usize) -> Step {
    queries(mesh_world(cells), 100, |w, r| {
        let a = Vec3(r.range(-48.0, -40.0), 6.0, r.range(-48.0, -40.0));
        let b = Vec3(r.range(40.0, 48.0), -3.0, r.range(40.0, 48.0));
        u64::from(w.raycast(a, b).is_some())
    })
}

fn field_across(cells: usize) -> Step {
    queries(field_world(cells), 100, |w, r| {
        let a = Vec3(r.range(-48.0, -40.0), 6.0, r.range(-48.0, -40.0));
        let b = Vec3(r.range(40.0, 48.0), -3.0, r.range(40.0, 48.0));
        u64::from(w.raycast(a, b).is_some())
    })
}

fn sphere_cast(n: usize) -> Step {
    queries(city(n), 500, |w, r| {
        let a = point(r);
        let hit = w.cast_shape(
            &Shape::sphere(0.5),
            Pose::at(a),
            Vec3(10.0, -2.0, 5.0),
            &QueryFilter::default(),
        );
        u64::from(hit.is_some())
    })
}

fn sphere_cast_long(n: usize) -> Step {
    queries(city(n), 100, |w, r| {
        let (a, b) = (point(r), point(r));
        let hit = w.cast_shape(
            &Shape::sphere(0.5),
            Pose::at(a),
            b - a,
            &QueryFilter::default(),
        );
        u64::from(hit.is_some())
    })
}

fn overlap(n: usize) -> Step {
    queries(city(n), 1000, |w, r| {
        let a = point(r);
        w.overlap_shape(&Shape::sphere(3.0), Pose::at(a), &QueryFilter::default())
            .len() as u64
    })
}

fn contains(n: usize) -> Step {
    queries(city(n), 1000, |w, r| {
        w.contains_point(point(r), &QueryFilter::default()).len() as u64
    })
}

fn closest_near(n: usize) -> Step {
    queries(city(n), 500, |w, r| {
        let hit = w.closest_point(point(r), 2.0, &QueryFilter::default());
        u64::from(hit.is_some())
    })
}

/// "Find the nearest thing", with no useful distance limit.
fn closest_far(n: usize) -> Step {
    queries(city(n), 10, |w, r| {
        let hit = w.closest_point(point(r), f32::MAX, &QueryFilter::default());
        u64::from(hit.is_some())
    })
}

// ---------------------------------------------------------------- combat

fn crowd(n: usize) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    ground(&mut world, 100.0);
    let side = (n as f32).sqrt().ceil() as usize;
    for i in 0..n {
        let p = Vec3(
            (i % side) as f32 * 1.5 - side as f32 * 0.75,
            1.0,
            (i / side) as f32 * 1.5 - side as f32 * 0.75,
        );
        body(
            &mut world,
            BodyDesc::dynamic(p),
            ColliderDesc::new(Shape::capsule(0.35, 0.6)),
        );
    }
    world
}

fn blade(n: usize) -> Step {
    queries(crowd(n), 100, |w, r| {
        let hilt = Vec3(r.range(-10.0, 10.0), 1.0, r.range(-10.0, 10.0));
        let before = (hilt, hilt + Vec3(2.0, 0.0, 0.0));
        let after = (hilt, hilt + Vec3(0.0, 0.0, 2.0));
        w.sweep_blade(before, after, 0.1, &QueryFilter::default())
            .len() as u64
    })
}

fn cone(n: usize) -> Step {
    queries(crowd(n), 100, |w, r| {
        let origin = Vec3(r.range(-10.0, 10.0), 1.0, r.range(-10.0, 10.0));
        w.overlap_cone(origin, Vec3::X, 5.0, 0.7, &QueryFilter::default())
            .len() as u64
    })
}

fn blast(n: usize) -> Step {
    let mut world = crowd(n);
    Box::new(move || {
        world
            .explode(Vec3(0.0, 1.0, 0.0), 8.0, 0.0, &QueryFilter::default())
            .len() as u64
    })
}

fn projectiles(n: usize) -> Step {
    let world = city(5000);
    let mut r = Rand(23);
    let spawn = |r: &mut Rand| {
        let v = Vec3(
            r.range(-60.0, 60.0),
            r.range(-5.0, 15.0),
            r.range(-60.0, 60.0),
        );
        Projectile::new(point(r), v)
    };
    let mut live: Vec<Projectile> = (0..n).map(|_| spawn(&mut r)).collect();
    Box::new(move || {
        let mut hits = 0;
        for p in &mut live {
            hits += p.step(&world, DT).len() as u64;
            if !p.is_alive() || p.position.1 < -5.0 {
                *p = spawn(&mut r);
            }
        }
        hits
    })
}

// ---------------------------------------------------------------- characters

fn controllers(n: usize) -> Step {
    let mut world = field_world(100);
    let mut r = Rand(29);
    for _ in 0..300 {
        let (x, z) = (r.range(-30.0, 30.0), r.range(-30.0, 30.0));
        let c = Vec3(x, terrain_height(x, z) + 0.5, z);
        world.add_collider(Aabb::from_center_half_size(c, Vec3(0.6, 0.7, 0.6)));
    }
    let mut heroes: Vec<CapsuleController> = (0..n)
        .map(|_| {
            let (x, z) = (r.range(-30.0, 30.0), r.range(-30.0, 30.0));
            CapsuleController::new(
                CharacterConfig::default(),
                Vec3(x, terrain_height(x, z) + 2.5, z),
            )
        })
        .collect();
    let mut tick = 0.0_f32;
    Box::new(move || {
        tick += DT;
        let mut grounded = 0;
        for (i, hero) in heroes.iter_mut().enumerate() {
            let angle = tick * 0.5 + i as f32;
            let input = CharacterInput {
                direction: Vec3(libm::cosf(angle), 0.0, libm::sinf(angle)),
                ..CharacterInput::default()
            };
            grounded += u64::from(hero.step(&mut world, input, DT).grounded);
        }
        grounded
    })
}

fn agents(n: usize, extent: f32) -> Step {
    let mut r = Rand(31);
    let start: Vec<Agent> = (0..n)
        .map(|i| Agent {
            position: Vec3(r.range(-extent, extent), 0.0, r.range(-extent, extent)),
            radius: 0.5,
            weight: 1.0,
            fixed: false,
            id: i as u64,
        })
        .collect();
    let mut agents = start.clone();
    Box::new(move || {
        agents.copy_from_slice(&start);
        separate_agents(&mut agents, Vec3::Y, 4);
        agents.len() as u64
    })
}

fn agents_spread(n: usize) -> Step {
    agents(n, (n as f32).sqrt())
}

/// Everyone rushing the same spot.
fn agents_clumped(n: usize) -> Step {
    agents(n, 3.0)
}

fn ropes(n: usize) -> Step {
    let mut world = city(2000);
    ground(&mut world, 100.0);
    let mut chains: Vec<Chain> = (0..n)
        .map(|i| {
            let x = i as f32 * 0.7 - 10.0;
            let mut c = Chain::new(Vec3(x, 3.0, 0.0), Vec3(x, 3.0, 4.0), 32).expect("chain");
            c.pin(0, Vec3(x, 3.0, 0.0));
            c
        })
        .collect();
    Box::new(move || {
        for chain in &mut chains {
            chain.step(&world, &[], DT);
        }
        chains.len() as u64
    })
}

// ---------------------------------------------------------------- 3D geometry

fn camera() -> (Camera, DirectionalLight) {
    (
        Camera {
            eye: Vec3(0.0, 30.0, 60.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            vertical_fov: 1.0,
            aspect: 16.0 / 9.0,
            near: 0.1,
            far: 300.0,
        },
        DirectionalLight {
            to_light: Vec3(-0.4, 1.0, 0.5),
            color: Vec3::ONE,
            intensity: 1.5,
            shadow_center: Vec3::ZERO,
            shadow_radius: 50.0,
            shadow_size: 1024,
        },
    )
}

/// A `rings` x `segments` sphere.
pub fn sphere_mesh(rings: usize, segments: usize) -> Mesh {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for ring in 0..=rings {
        let lat = (ring as f32 / rings as f32 - 0.5) * core::f32::consts::PI;
        for s in 0..=segments {
            let lon = s as f32 / segments as f32 * core::f32::consts::TAU;
            positions.push([
                libm::cosf(lon) * libm::cosf(lat),
                libm::sinf(lat),
                libm::sinf(lon) * libm::cosf(lat),
            ]);
            uvs.push([s as f32 / segments as f32, ring as f32 / rings as f32]);
        }
    }
    let row = segments as u32 + 1;
    let mut indices = Vec::new();
    for ring in 0..rings as u32 {
        for s in 0..segments as u32 {
            let a = ring * row + s;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    Mesh::from_indexed(&positions, Some(&positions.clone()), Some(&uvs), &indices).expect("sphere")
}

pub fn terrain_mesh(cells: usize) -> Mesh {
    let (points, indices) = terrain(cells);
    let positions: Vec<[f32; 3]> = points.iter().map(|p| p.to_array()).collect();
    Mesh::from_indexed(&positions, None, None, &indices).expect("terrain mesh")
}

fn submit(
    n: usize,
    mesh: Mesh,
    normal_map: Option<NormalMap>,
    mapped: bool,
    palette: Option<Vec<Mat4>>,
) -> Step {
    let mut scene = SceneBuilder::default();
    let mut r = Rand(37);
    let places: Vec<Mat4> = (0..n)
        .map(|_| {
            Mat4::translation(Vec3(
                r.range(-20.0, 20.0),
                r.range(-5.0, 5.0),
                r.range(-20.0, 20.0),
            ))
        })
        .collect();
    Box::new(move || {
        let (camera, light) = camera();
        scene.begin(camera, light, 0.5, Vec3::ZERO);
        for &place in &places {
            let mut instance = MeshInstance::new(&mesh, place, Material::default());
            instance.normal_map = normal_map.as_ref();
            instance.mapped = mapped;
            instance.palette = palette.as_deref();
            instance.bounds_override = palette
                .as_ref()
                .map(|_| Aabb::new(Vec3::ONE * -2.0, Vec3::ONE * 2.0));
            scene.submit(instance);
        }
        scene.vertices().len() as u64
    })
}

fn submit_small(n: usize) -> Step {
    submit(n, sphere_mesh(8, 12), None, false, None)
}

fn submit_heavy(cells: usize) -> Step {
    submit(1, terrain_mesh(cells), None, false, None)
}

fn submit_textured(n: usize) -> Step {
    submit(n, sphere_mesh(8, 12), None, true, None)
}

fn submit_normal_map(n: usize) -> Step {
    let map = NormalMap::new(64, 64, vec![[128, 128, 255]; 4096]).expect("map");
    submit(n, sphere_mesh(8, 12), Some(map), true, None)
}

/// About 2,000 triangles each, four weights per vertex.
fn submit_skinned(n: usize) -> Step {
    let mut mesh = sphere_mesh(32, 32);
    let vertices = 33 * 33;
    let weights = vec![
        SkinWeights {
            joints: [0, 1, 2, 3],
            weights: [0.4, 0.3, 0.2, 0.1],
        };
        vertices
    ];
    mesh.set_skin(Some(weights)).expect("skin");
    let palette = vec![Mat4::IDENTITY; 32];
    submit(n, mesh, None, false, Some(palette))
}

fn draw_plan(cells: usize) -> Step {
    let mesh = terrain_mesh(cells);
    let mut scene = SceneBuilder::default();
    let (camera, light) = camera();
    scene.begin(camera, light, 0.5, Vec3::ZERO);
    scene.submit(MeshInstance::new(
        &mesh,
        Mat4::IDENTITY,
        Material::default(),
    ));
    let mut plan = DrawPlan::default();
    Box::new(move || {
        plan.update(&scene.frame(), scene.vertices(), None);
        plan.view().len() as u64 + plan.shadow().len() as u64
    })
}

fn rig(n: usize) -> Step {
    let joints: Vec<engine::scene::Joint> = (0..40)
        .map(|i| engine::scene::Joint {
            parent: (i > 0).then(|| i - 1),
            bind_local: Transform::default(),
            inverse_bind: Mat4::IDENTITY,
        })
        .collect();
    let track = |i: usize| {
        (0..30)
            .map(|k| Keyframe {
                time: k as f32 / 29.0,
                transform: Transform {
                    rotation: Quat::from_axis_angle(Vec3::Z, (i + k) as f32 * 0.05),
                    ..Transform::default()
                },
            })
            .collect()
    };
    let rig = Rig::new(joints).expect("rig");
    let clip = AnimationClip::new((0..40).map(track).collect(), 1.0, true).expect("clip");
    let mut palette = Vec::new();
    let mut time = 0.0;
    Box::new(move || {
        time += DT;
        for i in 0..n {
            rig.sample(Some(&clip), time + i as f32 * 0.01, &mut palette)
                .expect("sample");
        }
        (palette.len() * n) as u64
    })
}

// ---------------------------------------------------------------- 2D canvas

pub fn art() -> &'static [u8] {
    use std::sync::OnceLock;
    static ART: OnceLock<Vec<u8>> = OnceLock::new();
    ART.get_or_init(|| {
        let mut pixels = Vec::new();
        for y in 0..128u32 {
            for x in 0..128u32 {
                let (dx, dy) = ((x % 32) as i32 - 16, (y % 32) as i32 - 16);
                let alpha = if dx * dx + dy * dy < 225 { 255 } else { 0 };
                let hue = (x / 32 + y / 32 * 4) as u8;
                pixels.extend([60 + hue * 12, 220 - hue * 10, 160, alpha]);
            }
        }
        pixels
    })
}

#[derive(Clone, Copy)]
enum Sprites {
    Fixed,
    Unnamed,
}

fn sprites(n: usize, deferred: bool, kind: Sprites, scaled: bool) -> Step {
    let mut canvas = Canvas::new(1280, 720).expect("canvas");
    canvas.set_deferred(deferred);
    let mut r = Rand(41);
    let places: Vec<(i32, i32, i32)> = (0..n)
        .map(|_| {
            (
                r.range(0.0, 1248.0) as i32,
                r.range(0.0, 688.0) as i32,
                r.range(0.0, 16.0) as i32,
            )
        })
        .collect();
    Box::new(move || {
        canvas.clear(rgb(0x101820));
        let texture = match kind {
            Sprites::Fixed => Texture::fixed(128, 128, art()),
            Sprites::Unnamed => Texture::new(128, 128, art()),
        }
        .expect("texture");
        let size = if scaled { 48 } else { 32 };
        canvas.paint(|d| {
            for &(x, y, cell) in &places {
                let source = Rect::new(cell % 4 * 32, cell / 4 * 32, 32, 32);
                d.sprite(
                    texture,
                    source,
                    Rect::new(x, y, size, size),
                    0xffff_ffff,
                    Flip::None,
                );
            }
        }) as u64
    })
}

fn cpu_sprites(n: usize) -> Step {
    sprites(n, false, Sprites::Fixed, false)
}
fn cpu_sprites_scaled(n: usize) -> Step {
    sprites(n, false, Sprites::Fixed, true)
}
fn list_sprites(n: usize) -> Step {
    sprites(n, true, Sprites::Fixed, false)
}
fn list_sprites_unnamed(n: usize) -> Step {
    sprites(n, true, Sprites::Unnamed, false)
}

fn tilemap(n: usize) -> Step {
    let mut canvas = Canvas::new(1280, 720).expect("canvas");
    let side = (n as f32).sqrt() as usize;
    let mut r = Rand(43);
    let tiles: Vec<u16> = (0..side * side)
        .map(|_| r.range(0.0, 16.0) as u16)
        .collect();
    let mut scroll = 0;
    Box::new(move || {
        scroll = (scroll + 3) % 512;
        let atlas =
            Atlas::new(Texture::fixed(128, 128, art()).expect("art"), 32, 32).expect("atlas");
        canvas.paint(|d| d.tiles(atlas, &tiles, side, (-scroll, -scroll))) as u64
    })
}

fn blended_layers(n: usize) -> Step {
    let mut canvas = Canvas::new(1280, 720).expect("canvas");
    Box::new(move || {
        canvas.paint(|d| {
            for i in 0..n {
                d.fill(0, 0, 1280, 720, rgba(255, i as u8, 0, 40));
            }
        }) as u64
    })
}

fn text(n: usize) -> Step {
    let mut canvas = Canvas::new(1280, 720).expect("canvas");
    let mut frame = 0u32;
    Box::new(move || {
        frame += 1;
        canvas.paint(|d| {
            for i in 0..n {
                let line = format!("점수 {} HP {}/100 player_{i}", frame * 7, i % 100);
                d.text(
                    (i % 4) as i32 * 320,
                    (i / 4 % 60) as i32 * 12,
                    1,
                    &line,
                    0xffff_ffff,
                );
            }
        }) as u64
    })
}

// ---------------------------------------------------------------- shapes

#[derive(Clone, Copy)]
enum Shapes {
    Lines,
    LongLines,
    Circles,
    Rings,
    Triangles,
    Turned,
    TurnedOpaque,
}

fn shapes(n: usize, deferred: bool, kind: Shapes) -> Step {
    let mut canvas = Canvas::new(1280, 720).expect("canvas");
    canvas.set_deferred(deferred);
    let mut r = Rand(47);
    let places: Vec<(f32, f32, f32)> = (0..n)
        .map(|_| {
            (
                r.range(0.0, 1240.0),
                r.range(0.0, 680.0),
                r.range(0.0, core::f32::consts::TAU),
            )
        })
        .collect();
    let opaque: &'static [u8] = Box::leak(
        art()
            .chunks(4)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );
    Box::new(move || {
        canvas.clear(rgb(0x101820));
        let soft = Texture::fixed(128, 128, art()).expect("texture");
        let hard = Texture::fixed(128, 128, opaque).expect("texture");
        canvas.paint(|d| {
            for &(x, y, a) in &places {
                let (s, c) = (libm::sinf(a), libm::cosf(a));
                let color = 0xc040_e0ff;
                match kind {
                    Shapes::Lines => d.line((x, y), (x + c * 40.0, y + s * 40.0), 3.0, color),
                    Shapes::LongLines => d.line((x, y), (x + c * 600.0, y + s * 600.0), 2.0, color),
                    Shapes::Circles => d.circle((x, y), 16.0, color),
                    Shapes::Rings => d.ring((x, y), 40.0, 2.0, color),
                    Shapes::Triangles => d.triangle(
                        [
                            (x, y),
                            (x + c * 32.0, y + s * 32.0),
                            (x - s * 32.0, y + c * 32.0),
                        ],
                        color,
                    ),
                    Shapes::Turned | Shapes::TurnedOpaque => {
                        let texture = if matches!(kind, Shapes::Turned) {
                            soft
                        } else {
                            hard
                        };
                        d.sprite_rotated(
                            texture,
                            Rect::new(0, 0, 32, 32),
                            Rect::new(x as i32, y as i32, 32, 32),
                            a,
                            (16.0, 16.0),
                            0xffff_ffff,
                            Flip::None,
                        );
                    }
                }
            }
        }) as u64
    })
}

macro_rules! shape_cases {
    ($($name:ident $deferred:literal $kind:ident;)+) => {
        $(fn $name(n: usize) -> Step { shapes(n, $deferred, Shapes::$kind) })+
    };
}
shape_cases! {
    cpu_lines false Lines; cpu_long_lines false LongLines; cpu_circles false Circles;
    cpu_rings false Rings; cpu_triangles false Triangles; cpu_turned false Turned;
    cpu_turned_opaque false TurnedOpaque; list_lines true Lines; list_turned true Turned;
}

// ---------------------------------------------------------------- list

macro_rules! cases {
    ($($group:literal $name:literal $make:ident warm $warm:literal : $($n:literal)+;)+) => {
        pub fn cases() -> Vec<Case> {
            let mut all = Vec::new();
            $($(all.push(Case { group: $group, name: $name, n: $n, warm: $warm, make: $make });)+)+
            all
        }
    };
}

cases! {
    "rigid" "box_towers" stacks warm 30: 100 500 2000;
    "rigid" "mixed_heap_on_heightfield" heap warm 150: 100 500 1500;
    "rigid" "sleeping_boxes" sleeping warm 60: 1000 5000 20000;
    "rigid" "static_colliders_only" static_only warm 2: 1000 10000 50000;
    "rigid" "planar_2d" planar warm 90: 200 1000;
    "rigid" "ball_joint_chains" chains_joint warm 30: 200 1000;
    "rigid" "ragdolls" ragdolls warm 60: 10 50;
    "rigid" "bullets_ccd" bullets warm 10: 100 1000;
    "rigid" "triggers_500_movers" triggers warm 5: 100 1000 5000;
    "rigid" "buoyancy" buoyancy warm 60: 100 400;
    "rigid" "spawn_despawn_100" churn warm 3: 1000 10000 50000;
    "rigid" "clone_and_hash" snapshot warm 1: 100 1000 4000;
    "hitbox" "bone_hitboxes_on_bodies" bone_hitboxes warm 2: 10 100 400;
    "hitbox" "free_trigger_hitboxes" free_hitboxes warm 2: 10 100 400;
    "hitbox" "sweep_blade_x100" blade warm 30: 100 1000;
    "hitbox" "overlap_cone_x100" cone warm 30: 100 1000;
    "hitbox" "explode_with_cover" blast warm 30: 100 1000;
    "hitbox" "projectiles" projectiles warm 5: 100 1000;
    "query" "ray_short_x1000" ray_short warm 1: 1000 10000 50000;
    "query" "ray_long_x1000" ray_long warm 1: 1000 10000 50000;
    "query" "raycast_all_x200" ray_all warm 1: 10000;
    "query" "mesh_ray_down_x1000" mesh_down warm 1: 32 100 320;
    "query" "mesh_ray_across_x100" mesh_across warm 1: 32 100 320;
    "query" "field_ray_across_x100" field_across warm 1: 32 100 320;
    "query" "spherecast_short_x500" sphere_cast warm 1: 10000;
    "query" "spherecast_long_x100" sphere_cast_long warm 1: 10000;
    "query" "overlap_sphere_x1000" overlap warm 1: 10000;
    "query" "contains_point_x1000" contains warm 1: 10000;
    "query" "closest_point_r2_x500" closest_near warm 1: 10000;
    "query" "closest_point_nolimit_x10" closest_far warm 1: 1000 10000 50000;
    "character" "capsule_controllers" controllers warm 60: 10 100 300;
    "character" "separate_agents_spread" agents_spread warm 1: 500 2000 5000;
    "character" "separate_agents_clumped" agents_clumped warm 1: 200 1000 2000;
    "character" "ropes_32_links" ropes warm 30: 1 20;
    "render3d_cpu" "submit_small_meshes" submit_small warm 2: 100 1000 5000;
    "render3d_cpu" "submit_textured" submit_textured warm 2: 1000;
    "render3d_cpu" "submit_normal_mapped" submit_normal_map warm 2: 1000;
    "render3d_cpu" "submit_one_terrain" submit_heavy warm 2: 100 320;
    "render3d_cpu" "submit_skinned_2k_tris" submit_skinned warm 2: 10 100;
    "render3d_cpu" "draw_plan" draw_plan warm 1: 100 320;
    "animation" "rig_sample_40_joints" rig warm 1: 100 1000;
    "canvas" "cpu_sprites_32px" cpu_sprites warm 2: 1000 10000;
    "canvas" "cpu_sprites_scaled_48px" cpu_sprites_scaled warm 2: 1000 10000;
    "canvas" "gpu_list_fixed_texture" list_sprites warm 2: 1000 10000 50000;
    "canvas" "gpu_list_unnamed_texture" list_sprites_unnamed warm 2: 1000 10000 50000;
    "canvas" "cpu_tilemap" tilemap warm 2: 10000 250000;
    "canvas" "cpu_blended_fullscreen" blended_layers warm 2: 1 8;
    "canvas" "cpu_text_lines" text warm 2: 50 240;
    "shapes" "cpu_lines_40px" cpu_lines warm 2: 1000 10000;
    "shapes" "cpu_long_lines_600px" cpu_long_lines warm 2: 100 1000;
    "shapes" "cpu_circles_r16" cpu_circles warm 2: 1000 10000;
    "shapes" "cpu_rings_r40" cpu_rings warm 2: 1000;
    "shapes" "cpu_triangles_32px" cpu_triangles warm 2: 1000 10000;
    "shapes" "cpu_turned_sprites_32px" cpu_turned warm 2: 1000 10000;
    "shapes" "cpu_turned_opaque_32px" cpu_turned_opaque warm 2: 1000 10000;
    "shapes" "gpu_list_lines" list_lines warm 2: 1000 10000 50000;
    "shapes" "gpu_list_turned_sprites" list_turned warm 2: 1000 10000 50000;
}
