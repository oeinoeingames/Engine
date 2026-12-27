//! A deterministic alpine landscape. No external models or photographs.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;
use alloc::{vec, vec::Vec};
use engine::{
    audio::{AudioControl, AudioRenderer, Mixer, Profile},
    host::{Action, Flow, Picture},
    runtime::{Game, Runtime, Tick},
    scene::{
        AntiAliasing, EngineScene, EngineVertex as Vertex, Mat4, ReferenceRenderer, SurfaceMaps,
        Vec3,
    },
    world::World,
};
use libm::{atanf, cosf, sinf};
mod mountains;
mod shore;
mod trees;

fn vertex(x: f32, y: f32, d: f32, albedo: [f32; 3]) -> Vertex {
    Vertex {
        position: [x, y, -d],
        normal: [0., 1., 0.],
        roughness: 1.,
        albedo,
        emissive: 1.,
        ..Default::default()
    }
}
fn quad(out: &mut Vec<Vertex>, [a, b, c, d]: [Vertex; 4]) {
    out.extend_from_slice(&[a, b, c, a, c, d]);
}
fn frame(v: &[Vertex], height: f32, pan: f32, fov: f32, aspect: f32) -> EngineScene {
    let eye = Vec3(0., height, 0.);
    let view = Mat4::look_at(eye, Vec3(pan, height, -1.), Vec3::Y);
    let projection = Mat4::perspective(2. * atanf(fov), aspect, 0.15, 420.);
    EngineScene {
        vertices: v.as_ptr(),
        vertex_count: v.len() as u32,
        view_projection: (projection * view).to_cols_array(),
        eye: [0., height, 0.],
        clear_rgb: [0.66, 0.79, 0.89],
        ..Default::default()
    }
}
struct Landscape {
    mesh: Vec<Vertex>,
    maps: SurfaceMaps,

    land: usize,
    frame: EngineScene,
}
const W: usize = 768;
const H: usize = 512;
impl Landscape {
    fn new() -> Self {
        let mut mesh = Vec::with_capacity(360000);
        let mut color = vec![255; 2048 * 2048 * 4];
        let mut aux = vec![255; color.len()];
        // Directional sky radiance and a warmer glow above the sunlit ridge.
        let sky = |i: usize, j: usize| {
            let u = i as f32 * 0.05 - 1.25;
            let h = j as f32 * 0.03;
            let glow = libm::expf(-((u + 0.39) * (u + 0.39) + (h - 0.44) * (h - 0.44)) * 19.);
            let base = [0.56 - h * 0.89, 0.79 - h * 0.98, 1.12 - h * 1.14];
            vertex(
                u * 330.,
                h * 330.,
                330.,
                core::array::from_fn(|k| base[k].max(0.075) + glow * [0.48, 0.37, 0.22][k]),
            )
        };
        for i in 0..50 {
            for j in 0..20 {
                quad(
                    &mut mesh,
                    [sky(i, j), sky(i + 1, j), sky(i + 1, j + 1), sky(i, j + 1)],
                );
            }
        }
        mountains::build(&mut mesh, &mut color);
        trees::paint(&mut color, &mut aux);
        shore::detail(&mut color);
        shore::build(&mut mesh);
        let maps = SurfaceMaps::new_with_aux(
            2048,
            2048,
            color,
            [128, 128, 255, 0].repeat(2048 * 2048),
            aux,
        )
        .unwrap();
        // Capture the reflected view once. Turning and zooming around a fixed
        // viewpoint preserve this projection, so ripples only perturb the lookup.
        // A submerged bank would occlude the reflection from below. Trim
        // crossing triangles to the shore and omit fully submerged ones.
        let mut dry = Vec::with_capacity(mesh.len());
        for tri in mesh.as_chunks::<3>().0 {
            if tri.iter().any(|v| v.position[1] > 0.) {
                dry.extend(tri.map(|mut v| {
                    v.position[1] = v.position[1].max(0.);
                    v
                }));
            }
        }
        let mirror = frame(&dry, -4., 0., 0.6, 2.);
        let reflection = ReferenceRenderer::default()
            .render_with_maps(&mirror, &dry, W as u32, H as u32, Some(&maps))
            .unwrap()[..W * H * 2]
            .to_vec();
        drop(dry);
        // Transpose the upper half of the mirror view into the atlas.
        let (mut pixels, normals, aux) = maps.into_channels();
        for x in 0..W {
            for y in 0..H / 2 {
                let dst = ((1280 + x) * 2048 + 1536 + y) * 4;
                let src = (y * W + x) * 4;
                pixels[dst..dst + 4].copy_from_slice(&reflection[src..src + 4]);
            }
        }
        let maps = SurfaceMaps::new_with_aux(2048, 2048, pixels, normals, aux.unwrap()).unwrap();
        let land = mesh.len();
        Self {
            mesh,
            maps,
            land,
            frame: EngineScene::default(),
        }
    }
    fn water(&mut self, t: f32) {
        self.mesh.truncate(self.land);
        const N: usize = 96;
        let mut row = [Vertex::default(); N + 1];
        for j in 0..=100 {
            let h = 0.075 + 0.435 * j as f32 / 100.;
            let d = 4. / h;
            let mut left = Vertex::default();
            for i in 0..=N {
                let u = i as f32 * 2.2 / N as f32 - 1.1;
                let x = d * u;
                let ripple = sinf(x * 1.85 + d * 12. + t * 2.1)
                    + 0.55 * sinf(d * 19. - x * 2.3 - t * 2.6)
                    + 0.26 * cosf(x * 5. + d * 43. + t * 4.);
                // Portable renderers interpolate these warped UVs and Fresnel weights.
                // Metal additionally resolves short wavelength normals per fragment.
                let grazing = 1. - h / libm::sqrtf(1. + u * u + h * h);
                let f = 0.02 + 0.98 * libm::powf(grazing, 5.);
                let p = Vertex {
                    mapped: 6.,
                    uv_rect: shore::WAVE,
                    uv: [
                        1. - (h + 0.003 * ripple) / 0.6,
                        0.5 + u / 2.4 + 0.0008 * ripple,
                    ],
                    tangent: [t, 0., 0.],
                    emission: [0.009, 0.146, 0.131].map(|v| v * (1. - f)),
                    ..vertex(x, 0., d, [0.63 * f; 3])
                };
                let prev = row[i];
                if i > 0 && j > 0 {
                    quad(&mut self.mesh, [left, prev, p, row[i - 1]]);
                }
                left = prev;
                row[i] = p;
            }
        }
    }
}
#[derive(Default)]
pub struct Alpine {
    land: Option<Landscape>,
    pub aspect: f32,
    pub time: u32,
    pub pan: i32,
    pub zoom: i32,
    pub paused: bool,
}
pub fn create(headless: bool) -> (Runtime<Alpine>, AudioRenderer) {
    let game = Alpine {
        land: (!headless).then(Landscape::new),
        aspect: 16. / 9.,
        ..Default::default()
    };
    let (mut app, audio) = Runtime::new(game, World::default(), Mixer::new(Profile::Basic), None);
    app.world.set_anti_aliasing(AntiAliasing::Msaa4x);
    app.set_rendering(!headless);
    (app, audio)
}
impl Game for Alpine {
    fn tick(&mut self, world: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
        let keys = t.buttons;
        if keys.pressed(Action::ToggleWall) {
            use AntiAliasing::*;
            world.set_anti_aliasing(match world.anti_aliasing_override().unwrap_or_default() {
                Off => Fxaa,
                Fxaa => Msaa2x,
                Msaa2x => Msaa4x,
                Msaa4x => Off,
            });
        }
        if keys.pressed(Action::Back) {
            return Flow::Stop;
        }
        if keys.pressed(Action::Pause) {
            self.paused = !self.paused;
        }
        self.pan = (self.pan + i32::from(keys.held(Action::Lane3))
            - i32::from(keys.held(Action::Lane0)))
        .clamp(-80, 80);
        self.zoom = (self.zoom + i32::from(keys.held(Action::Lane2))
            - i32::from(keys.held(Action::Lane1)))
        .clamp(0, 90);
        if !self.paused {
            self.time = self.time.wrapping_add(1);
        }
        if keys.pressed(Action::Confirm) {
            self.time = 0;
            self.pan = 0;
            self.zoom = 0;
            self.paused = false;
        }
        Flow::Present
    }
    fn prepare_render(&mut self, _: &World, _: f32) {
        if let Some(l) = &mut self.land {
            l.water((self.time % 37699) as f32 / 60.);
            l.frame = frame(
                &l.mesh,
                4.,
                self.pan as f32 * 0.002,
                (0.4 - self.zoom as f32 * 0.002) * (16. / 9.) / self.aspect,
                self.aspect,
            );
        }
    }
    fn picture(&self) -> Picture<'_> {
        if let Some(l) = &self.land {
            Picture {
                world: Some((&l.frame, &l.mesh)),
                surface: Some(&l.maps),
                ..Default::default()
            }
        } else {
            Picture::default()
        }
    }
}
#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> Result<(), i32> {
    let (mut game, mut audio) = create(false);
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Alpine",
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);
