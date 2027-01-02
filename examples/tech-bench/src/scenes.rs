//! Two scenes that run the techniques together and draw them, plus the page
//! that runs the suite in a browser.

use crate::{suite, Rand};
use engine::audio::{AudioControl, AudioRenderer, Mixer, Profile};
use engine::diagnostics::Timer;
use engine::graphics::{rgb, Atlas, Canvas, Flip, Rect, Texture};
use engine::host::{Flow, Picture};
use engine::runtime::{Game, Runtime, Tick};
use engine::scene::*;
use engine::world::World;

const DT: f32 = 1.0 / 60.0;

#[cfg(target_family = "wasm")]
#[link(wasm_import_module = "bench")]
extern "C" {
    fn mode() -> u32;
    fn report(text: *const u8, length: u32);
}

pub fn page_mode() -> u32 {
    #[cfg(target_family = "wasm")]
    // SAFETY: plain values cross the boundary.
    unsafe {
        mode()
    }
    #[cfg(not(target_family = "wasm"))]
    0
}

pub fn emit(text: &str) {
    #[cfg(target_family = "wasm")]
    // SAFETY: the page decodes the text before returning.
    unsafe {
        report(text.as_ptr(), text.len() as u32)
    };
    #[cfg(not(target_family = "wasm"))]
    println!("{text}");
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Flat,
    Solid,
    Suite,
    /// A still picture of every shape, for comparing renderers.
    Gallery,
    /// Many moving shapes and turned sprites.
    Vector,
}

struct Space {
    world: PhysicsWorld,
    bodies: Vec<BodyId>,
    heroes: Vec<CapsuleController>,
    ground: Mesh,
    cube: Mesh,
    ball: Mesh,
    builder: SceneBuilder,
    frame: EngineScene,
}

struct Plane {
    world: PhysicsWorld,
    bodies: Vec<(BodyId, bool)>,
    particles: Vec<[f32; 4]>,
    tiles: Vec<u16>,
    rays: Vec<(Vec3, Vec3)>,
}

pub struct Bench {
    mode: Mode,
    space: Option<Box<Space>>,
    plane: Option<Box<Plane>>,
    tick: u64,
    next_case: usize,
    rand: Rand,
    pub tick_ms: Vec<f64>,
    pub prepare_ms: Vec<f64>,
    pub draw_ms: std::cell::RefCell<Vec<f64>>,
}

fn ms(t: Timer) -> f64 {
    t.elapsed_ns() as f64 * 1e-6
}

fn height(x: f32, z: f32) -> f32 {
    libm::sinf(x * 0.11) * 2.0 + libm::cosf(z * 0.13) * 2.0
}

fn solid(count: usize) -> Space {
    let mut world = PhysicsWorld::default();
    let cells = 100;
    let heights = (0..=cells)
        .flat_map(|z| (0..=cells).map(move |x| height(x as f32 - 50.0, z as f32 - 50.0)))
        .collect();
    let field = HeightField::new(cells + 1, cells + 1, 1.0, 1.0, heights).expect("field");
    world
        .insert_collider(ColliderDesc::new(Shape::HeightField(field.into())), None)
        .expect("ground");
    let mut r = Rand(3);
    let bodies = (0..count)
        .map(|i| {
            let p = Vec3(
                r.range(-15.0, 15.0),
                r.range(5.0, 30.0),
                r.range(-15.0, 15.0),
            );
            let shape = match i % 3 {
                0 => Shape::cuboid(Vec3(0.5, 0.5, 0.5)),
                1 => Shape::sphere(0.5),
                _ => Shape::capsule(0.3, 0.4),
            };
            let id = world.add_body(BodyDesc::dynamic(p)).expect("body");
            world
                .insert_collider(ColliderDesc::new(shape), Some(id))
                .expect("collider");
            id
        })
        .collect();
    let heroes = (0..20)
        .map(|i| {
            let x = i as f32 * 2.0 - 20.0;
            CapsuleController::new(
                CharacterConfig::default(),
                Vec3(x, height(x, 20.0) + 2.0, 20.0),
            )
        })
        .collect();
    Space {
        world,
        bodies,
        heroes,
        ground: suite::terrain_mesh(100),
        cube: cube(),
        ball: suite::sphere_mesh(10, 16),
        builder: SceneBuilder::default(),
        frame: EngineScene::default(),
    }
}

fn cube() -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for (n, u, v) in [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (-Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (-Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (-Vec3::Z, Vec3::Y, Vec3::X),
    ] {
        let base = positions.len() as u32;
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            positions.push((n + u * a + v * b).to_array());
            normals.push(n.to_array());
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }
    Mesh::from_indexed(&positions, Some(&normals), None, &indices).expect("cube")
}

fn flat(count: usize) -> Plane {
    let mut world = PhysicsWorld::default();
    world.gravity = Vec3(0.0, 20.0, 0.0);
    // Screen pixels divided by 40.
    for (a, b) in [
        (Vec3(0.0, 17.0, -1.0), Vec3(32.0, 18.0, 1.0)),
        (Vec3(-1.0, 0.0, -1.0), Vec3(0.0, 18.0, 1.0)),
        (Vec3(32.0, 0.0, -1.0), Vec3(33.0, 18.0, 1.0)),
    ] {
        world.add_collider(Aabb::new(a, b));
    }
    let mut r = Rand(5);
    let bodies = (0..count)
        .map(|i| {
            let round = i % 2 == 0;
            let p = Vec3(
                0.6 + (i % 50) as f32 * 0.61,
                16.0 - (i / 50) as f32 * 0.65,
                0.0,
            );
            let shape = if round {
                Shape::sphere(0.28)
            } else {
                Shape::cuboid(Vec3(0.28, 0.28, 0.28))
            };
            let id = world.add_body(BodyDesc::dynamic(p).planar()).expect("body");
            world
                .insert_collider(ColliderDesc::new(shape), Some(id))
                .expect("collider");
            (id, round)
        })
        .collect();
    let particles = (0..3000)
        .map(|_| {
            [
                r.range(0.0, 1280.0),
                r.range(0.0, 720.0),
                r.range(-60.0, 60.0),
                r.range(-60.0, 60.0),
            ]
        })
        .collect();
    Plane {
        world,
        bodies,
        particles,
        tiles: (0..40 * 23).map(|_| r.range(0.0, 16.0) as u16).collect(),
        rays: Vec::new(),
    }
}

impl Bench {
    pub fn new(mode: Mode, count: usize) -> Self {
        Self {
            mode,
            space: (mode == Mode::Solid).then(|| Box::new(solid(count))),
            plane: (mode == Mode::Flat).then(|| Box::new(flat(count))),
            tick: 0,
            next_case: 0,
            rand: Rand(71),
            tick_ms: Vec::new(),
            prepare_ms: Vec::new(),
            draw_ms: Default::default(),
        }
    }
}

impl Game for Bench {
    fn tick(&mut self, _: &mut World, _: Tick<'_>, _: &mut AudioControl) -> Flow {
        let timer = Timer::start(true);
        self.tick += 1;
        if let Some(s) = &mut self.space {
            // Drop one again now and then so the pile never fully sleeps.
            for _ in 0..4 {
                let i = (self.rand.unit() * s.bodies.len() as f32) as usize;
                let p = Vec3(
                    self.rand.range(-15.0, 15.0),
                    25.0,
                    self.rand.range(-15.0, 15.0),
                );
                if let Some(&id) = s.bodies.get(i) {
                    s.world.set_pose(id, Pose::at(p));
                    s.world.wake(id);
                }
            }
            s.world.simulate(DT);
            for (i, hero) in s.heroes.iter_mut().enumerate() {
                let angle = self.tick as f32 * DT + i as f32;
                let input = CharacterInput {
                    direction: Vec3(libm::cosf(angle), 0.0, libm::sinf(angle)),
                    ..Default::default()
                };
                hero.step(&mut s.world, input, DT);
            }
        }
        if let Some(p) = &mut self.plane {
            for _ in 0..3 {
                let i = (self.rand.unit() * p.bodies.len() as f32) as usize;
                if let Some(&(id, _)) = p.bodies.get(i) {
                    let up = Vec3(self.rand.range(-3.0, 3.0), -12.0, 0.0);
                    p.world.set_velocity(id, up, Vec3::ZERO);
                }
            }
            p.world.simulate(DT);
            for q in &mut p.particles {
                q[0] = (q[0] + q[2] * DT).rem_euclid(1280.0);
                q[1] = (q[1] + q[3] * DT).rem_euclid(720.0);
            }
            p.rays.clear();
            let from = Vec3(16.0, 2.0, 0.0);
            for i in 0..90 {
                let a = i as f32 / 90.0 * core::f32::consts::TAU + self.tick as f32 * 0.01;
                let to = from + Vec3(libm::cosf(a), libm::sinf(a), 0.0) * 30.0;
                let end = p.world.raycast(from, to).map_or(to, |h| h.position);
                p.rays.push((from, end));
            }
        }
        self.tick_ms.push(ms(timer));
        Flow::Present
    }

    fn prepare_render(&mut self, _: &World, _: f32) {
        if self.mode == Mode::Suite {
            let cases = suite::cases();
            if self.next_case == 0 {
                emit(suite::HEADER);
            }
            // The first frames let the page settle.
            if self.tick > 10 {
                // Twice: the first pass also pays for the browser's compiler.
                if self.next_case < cases.len() * 2 {
                    let case = &cases[self.next_case % cases.len()];
                    emit(&suite::run(case, 300.0, 4.0).line());
                } else if self.next_case == cases.len() * 2 {
                    emit("done");
                }
                self.next_case += 1;
            }
            return;
        }
        let timer = Timer::start(true);
        let tick = self.tick;
        if let Some(s) = &mut self.space {
            let angle = tick as f32 * 0.004;
            let camera = Camera {
                eye: Vec3(libm::sinf(angle) * 40.0, 22.0, libm::cosf(angle) * 40.0),
                target: Vec3::ZERO,
                up: Vec3::Y,
                vertical_fov: 1.0,
                aspect: 16.0 / 9.0,
                near: 0.1,
                far: 200.0,
            };
            let light = DirectionalLight {
                to_light: Vec3(-0.4, 1.0, 0.5),
                color: Vec3(1.0, 0.95, 0.9),
                intensity: 1.7,
                shadow_center: Vec3::ZERO,
                shadow_radius: 30.0,
                shadow_size: 1024,
            };
            s.builder.begin(camera, light, 0.5, Vec3(0.05, 0.07, 0.1));
            let paint = |c: Vec3| Material::new(c, 0.6, 0.0, 0.0);
            s.builder.submit(MeshInstance::new(
                &s.ground,
                Mat4::IDENTITY,
                paint(Vec3(0.25, 0.3, 0.2)),
            ));
            for &id in &s.bodies {
                let body = s.world.body(id).expect("body");
                let pose = body.pose();
                let collider = s.world.collider(body.colliders()[0]).expect("collider");
                let (mesh, size, color) = match collider.shape() {
                    Shape::Box { half } => (&s.cube, *half, Vec3(0.8, 0.4, 0.15)),
                    Shape::Sphere { radius } => (&s.ball, Vec3::ONE * *radius, Vec3(0.2, 0.5, 0.8)),
                    _ => (&s.ball, Vec3(0.3, 0.7, 0.3), Vec3(0.7, 0.2, 0.4)),
                };
                let matrix = Mat4::from_axes(
                    pose.rotation.rotate(Vec3::X * size.0),
                    pose.rotation.rotate(Vec3::Y * size.1),
                    pose.rotation.rotate(Vec3::Z * size.2),
                    pose.position,
                );
                s.builder
                    .submit(MeshInstance::new(mesh, matrix, paint(color)));
            }
            for hero in &s.heroes {
                let matrix = Mat4::from_axes(
                    Vec3::X * 0.35,
                    Vec3::Y * 0.9,
                    Vec3::Z * 0.35,
                    hero.position(),
                );
                s.builder.submit(MeshInstance::new(
                    &s.ball,
                    matrix,
                    paint(Vec3(0.2, 0.9, 0.4)),
                ));
            }
            s.frame = s.builder.frame();
        }
        self.prepare_ms.push(ms(timer));
        if cfg!(target_family = "wasm") && self.prepare_ms.len().is_multiple_of(30) {
            let mean = |v: &[f64]| v.iter().rev().take(30).sum::<f64>() / v.len().min(30) as f64;
            emit(&format!(
                "frames={} ticks={} tick_ms={:.2} prepare_ms={:.2} draw_ms={:.2}",
                self.prepare_ms.len(),
                self.tick,
                mean(&self.tick_ms),
                mean(&self.prepare_ms),
                mean(&self.draw_ms.borrow()),
            ));
        }
    }

    fn picture(&self) -> Picture<'_> {
        Picture {
            world: self
                .space
                .as_ref()
                .map(|s| (&s.frame, s.builder.vertices())),
            ..Default::default()
        }
    }

    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        let timer = Timer::start(true);
        canvas.clear(if self.space.is_some() {
            0
        } else {
            rgb(0x0b1220)
        });
        canvas.paint(|d| {
            if self.mode == Mode::Gallery {
                gallery(d);
                return;
            }
            if self.mode == Mode::Vector {
                vector(d, self.tick);
            }
            if let Some(p) = &self.plane {
                let art = Texture::fixed(128, 128, suite::art()).expect("art");
                let atlas = Atlas::new(art, 32, 32).expect("atlas");
                d.tiles(atlas, &p.tiles, 40, (0, 0));
                d.fill(0, 0, 1280, 720, 0xb020_120b);
                for (i, q) in p.particles.iter().enumerate() {
                    let cell = (i % 16) as i32;
                    d.sprite(
                        art,
                        Rect::new(cell % 4 * 32, cell / 4 * 32, 32, 32),
                        Rect::new(q[0] as i32, q[1] as i32, 8, 8),
                        0x90ff_ffff,
                        Flip::None,
                    );
                }
                // There is no line primitive, so a ray is a row of dots.
                for &(a, b) in &p.rays {
                    for k in 0..24 {
                        let q = a.lerp(b, k as f32 / 23.0) * 40.0;
                        d.fill(q.0 as i32, q.1 as i32, 2, 2, 0xff40_e0ff);
                    }
                }
                for &(id, round) in &p.bodies {
                    let at = p.world.body(id).expect("body").position() * 40.0;
                    let source = Rect::new(0, if round { 0 } else { 64 }, 32, 32);
                    let dest = Rect::new(at.0 as i32 - 12, at.1 as i32 - 12, 24, 24);
                    d.sprite(art, source, dest, 0xffff_ffff, Flip::None);
                }
            }
            let title = match self.mode {
                Mode::Flat => "2D: tilemap, particles, planar bodies, rays",
                Mode::Solid => "3D: heightfield, rigid bodies, capsule characters, shadows",
                Mode::Suite => "running the suite",
                Mode::Vector => "lines, circles, triangles, turned sprites",
                Mode::Gallery => "",
            };
            d.text(16, 12, 2, title, 0xffff_ffff);
            if self.mode == Mode::Suite {
                let line = format!("case {} / {}", self.next_case, suite::cases().len());
                d.text(16, 40, 2, &line, 0xffff_ffff);
            }
        });
        self.draw_ms.borrow_mut().push(ms(timer));
    }
}

fn gallery<'a>(d: &mut engine::graphics::DrawList<'_, 'a>) {
    let art = Texture::fixed(128, 128, suite::art()).expect("art");
    d.fill(0, 0, 1280, 720, rgb(0x16202c));
    for i in 0..48 {
        let a = i as f32 * core::f32::consts::TAU / 48.0;
        let to = (180.0 + libm::cosf(a) * 170.0, 180.0 + libm::sinf(a) * 170.0);
        d.line((180.0, 180.0), to, 0.3 + i as f32 * 0.2, 0xd0ff_a040);
    }
    for i in 0..8 {
        let x = 400.0 + i as f32 * 110.0;
        d.circle((x, 60.0), 4.0 + i as f32 * 6.0, 0xc040_d0ff);
        d.ring((x, 170.0), 50.0, 1.0 + i as f32 * 3.0, 0xffff_cc00);
        d.round_rect(
            (x, 280.0),
            (90.0, 60.0),
            i as f32 * 4.0,
            i as f32 * 0.2,
            0xff50_c878,
        );
        d.round_rect_outline(
            (x, 370.0),
            (90.0, 60.0),
            12.0,
            -(i as f32) * 0.2,
            2.5,
            0xffff_ffff,
        );
        d.triangle(
            [
                (x - 45.0, 430.0),
                (x + 45.0, 440.0 + i as f32 * 6.0),
                (x - 20.0, 500.0),
            ],
            0xa0ff_60c0,
        );
        d.sprite_rotated(
            art,
            Rect::new(0, 0, 32, 32),
            Rect::new(x as i32 - 32, 540, 64, 64),
            i as f32 * 0.4,
            (32.0, 32.0),
            0xffff_ffff,
            [Flip::None, Flip::X, Flip::Y, Flip::Both][i % 4],
        );
    }
    let star: Vec<(f32, f32)> = (0..7)
        .map(|i| {
            let a = i as f32 * core::f32::consts::TAU / 7.0;
            (180.0 + libm::cosf(a) * 150.0, 530.0 + libm::sinf(a) * 150.0)
        })
        .collect();
    d.polygon(&star, 0x8060_80ff);
    d.polyline(&star, 3.0, 0xffff_ffff);
    d.additive(|d| {
        d.circle((640.0, 660.0), 55.0, 0x9040_40ff);
        d.line((420.0, 700.0), (1260.0, 620.0), 14.0, 0xb0ff_4040);
        d.sprite_rotated(
            art,
            Rect::new(32, 0, 32, 32),
            Rect::new(900, 610, 96, 96),
            0.8,
            (48.0, 48.0),
            0xffff_ffff,
            Flip::None,
        );
    });
}

/// 2,000 lines, 1,000 circles, 500 triangles and 2,000 turned sprites.
fn vector<'a>(d: &mut engine::graphics::DrawList<'_, 'a>, tick: u64) {
    let art = Texture::fixed(128, 128, suite::art()).expect("art");
    let mut r = Rand(53);
    let time = tick as f32 * DT;
    for i in 0..5500 {
        let (x, y) = (r.range(0.0, 1280.0), r.range(0.0, 720.0));
        let a = r.range(0.0, core::f32::consts::TAU) + time;
        let (s, c) = (libm::sinf(a), libm::cosf(a));
        match i {
            0..2000 => d.line((x, y), (x + c * 40.0, y + s * 40.0), 2.0, 0x9040_e0ff),
            2000..3000 => d.circle((x + c * 20.0, y + s * 20.0), 6.0, 0x80ff_8040),
            3000..3500 => d.triangle(
                [
                    (x, y),
                    (x + c * 24.0, y + s * 24.0),
                    (x - s * 24.0, y + c * 24.0),
                ],
                0x8080_ff80,
            ),
            _ => {
                d.sprite_rotated(
                    art,
                    Rect::new(0, 0, 32, 32),
                    Rect::new(x as i32, y as i32, 24, 24),
                    a,
                    (12.0, 12.0),
                    0xffff_ffff,
                    Flip::None,
                );
            }
        }
    }
}

pub fn create(mode: Mode, count: usize) -> (Runtime<Bench>, AudioRenderer) {
    Runtime::new(
        Bench::new(mode, count),
        World::default(),
        Mixer::new(Profile::Basic),
        Some(Canvas::new(1280, 720).expect("canvas")),
    )
}
