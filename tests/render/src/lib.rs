//! Runs the wgpu renderers that ship on Windows without a window.
//!
//! `RELAY_GRAPHICS_BACKEND` picks `metal`, `dx12` or `vulkan`. Pictures go to
//! `RELAY_RENDER_OUTPUT` when it names a directory.
#![allow(dead_code)]

#[path = "../../../crates/engine/src/windows_quads.rs"]
pub mod windows_quads;
#[path = "../../../crates/engine/src/windows_world.rs"]
mod windows_world;

mod windows_gpu {
    pub(crate) fn linear_color(rgb: [f32; 3]) -> wgpu::Color {
        let [r, g, b] = rgb.map(|value| f64::from(super::linear(value)));
        wgpu::Color { r, g, b, a: 1. }
    }
}

use scene::*;
use std::sync::{Arc, Mutex};
use windows_world::{WorldEnvironment, WorldFrame, WorldMaps, WorldRenderer};

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub fn linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub struct Shot {
    pub scene: EngineScene,
    pub vertices: Vec<EngineVertex>,
    pub maps: Option<SurfaceMaps>,
    pub environment: Option<Environment>,
    pub effects: Vec<Effect>,
    pub size: [u32; 2],
    pub debug_view: u32,
    /// Draw only the runs chosen by `DrawPlan`, as the engine does.
    pub cull: bool,
    pub fixed: Option<FixedVertices>,
}

impl Shot {
    pub fn new(builder: &SceneBuilder, size: [u32; 2]) -> Self {
        Self {
            scene: builder.frame(),
            vertices: builder.vertices().to_vec(),
            maps: None,
            environment: None,
            effects: Vec::new(),
            size,
            debug_view: 0,
            cull: true,
            fixed: None,
        }
    }
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * self.width + x) * 4) as usize;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }

    pub fn different(&self, other: &Self) -> usize {
        assert_eq!((self.width, self.height), (other.width, other.height));
        let pairs = self.rgba.chunks(4).zip(other.rgba.chunks(4));
        pairs.filter(|(a, b)| a != b).count()
    }

    /// Mean absolute channel difference, 0 to 255.
    pub fn distance(&self, other: &[u8]) -> f64 {
        assert_eq!(self.rgba.len(), other.len());
        let pairs = self.rgba.iter().zip(other);
        pairs.map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / other.len() as f64
    }

    pub fn save(&self, name: &str) {
        let Some(directory) = std::env::var_os("RELAY_RENDER_OUTPUT") else {
            return;
        };
        std::fs::create_dir_all(&directory).unwrap();
        let path = std::path::Path::new(&directory).join(format!("{name}.png"));
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&self.rgba).unwrap();
    }
}

pub struct Gpu {
    pub name: String,
    pub software: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
    error: Arc<Mutex<Option<String>>>,
    renderer: WorldRenderer,
    plan: DrawPlan,
}

impl Gpu {
    pub fn new() -> Self {
        let backends = match std::env::var("RELAY_GRAPHICS_BACKEND").as_deref() {
            Ok("metal") => wgpu::Backends::METAL,
            Ok("dx12" | "d3d12") => wgpu::Backends::DX12,
            Ok("vulkan") => wgpu::Backends::VULKAN,
            _ if cfg!(target_os = "macos") => wgpu::Backends::METAL,
            _ => wgpu::Backends::all(),
        };
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        descriptor.flags |= wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("these checks need a graphics adapter");
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .unwrap();
        let error = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&error);
        device.on_uncaptured_error(Arc::new(move |failure| {
            slot.lock()
                .unwrap()
                .get_or_insert_with(|| failure.to_string());
        }));
        let renderer = WorldRenderer::new(&adapter, &device, &queue, FORMAT);
        let gpu = Self {
            name: format!("{} ({:?})", info.name, info.backend),
            software: info.device_type == wgpu::DeviceType::Cpu,
            device,
            queue,
            error,
            renderer,
            plan: DrawPlan::default(),
        };
        gpu.check();
        gpu
    }

    fn check(&self) {
        if let Some(error) = self.error.lock().unwrap().take() {
            panic!("graphics error: {error}");
        }
    }

    pub fn target(&self, [width, height]: [u32; 2]) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// Runs drawn for the camera and the shadow map by the last culled shot.
    pub fn plan(&self) -> &DrawPlan {
        &self.plan
    }

    pub fn draw(&mut self, shot: &Shot, target: &wgpu::Texture) {
        if shot.cull {
            self.plan.update(&shot.scene, &shot.vertices, shot.fixed);
        }
        let frame = WorldFrame {
            scene: &shot.scene,
            vertices: &shot.vertices,
            maps: shot.maps.as_ref().map(|maps| WorldMaps {
                width: maps.width(),
                height: maps.height(),
                key: maps.key(),
                color: maps.color(),
                normal: maps.normal(),
                aux: maps.aux(),
            }),
            environment: shot.environment.as_ref().map(|map| WorldEnvironment {
                width: map.width(),
                height: map.height(),
                key: map.key(),
                pixels: map.pixels(),
                intensity: map.intensity(),
                yaw: map.yaw(),
            }),
            effects: &shot.effects,
            view_ranges: shot.cull.then(|| self.plan.view()),
            shadow_ranges: shot.cull.then(|| self.plan.shadow()),
            fixed: shot.fixed,
            exposure_ev: 0.,
            debug_view: shot.debug_view,
        };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let view = target.create_view(&Default::default());
        self.renderer
            .draw(
                &self.device,
                &self.queue,
                &mut encoder,
                &view,
                shot.size,
                &frame,
            )
            .unwrap();
        self.queue.submit([encoder.finish()]);
    }

    pub fn wait(&self) {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        self.check();
    }

    pub fn render(&mut self, shot: &Shot) -> Image {
        let target = self.target(shot.size);
        self.draw(shot, &target);
        self.read(&target, shot.size)
    }

    pub fn quad_renderer(&self) -> windows_quads::QuadRenderer {
        windows_quads::QuadRenderer::new(&self.device, wgpu::TextureFormat::Rgba8Unorm)
    }

    /// Draw engine quads over `back`, a colour of stored bytes.
    ///
    /// # Safety
    /// The pixels the quads point at must still be alive.
    pub unsafe fn render_quads(
        &mut self,
        renderer: &mut windows_quads::QuadRenderer,
        [width, height]: [u32; 2],
        back: [u8; 4],
        quads: &[windows_quads::Quad],
    ) -> Image {
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let [r, g, b, a] = back.map(|value| f64::from(value) / 255.);
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        unsafe {
            renderer.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                &view,
                [width, height],
                quads,
            )
        }
        .unwrap();
        self.queue.submit([encoder.finish()]);
        self.read(&target, [width, height])
    }

    fn read(&self, target: &wgpu::Texture, [width, height]: [u32; 2]) -> Image {
        let row = (width * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            target.size(),
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
        self.wait();
        let data = buffer.get_mapped_range(..).unwrap();
        let rows = data.chunks(row as usize);
        Image {
            width,
            height,
            rgba: rows
                .flat_map(|line| line[..(width * 4) as usize].to_vec())
                .collect(),
        }
    }
}

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sphere(rings: u32) -> Mesh {
    let (mut points, mut uv, mut indices) = (vec![], vec![], vec![]);
    for y in 0..=rings {
        for x in 0..=rings {
            let (u, v) = (x as f32 / rings as f32, y as f32 / rings as f32);
            let (a, b) = (u * std::f32::consts::TAU, v * std::f32::consts::PI);
            points.push([a.cos() * b.sin(), b.cos(), -a.sin() * b.sin()]);
            uv.push([u * 4., v * 2.]);
        }
    }
    for y in 0..rings {
        for x in 0..rings {
            let (i, down) = (y * (rings + 1) + x, rings + 1);
            indices.extend([i, i + down, i + 1, i + 1, i + down, i + down + 1]);
        }
    }
    Mesh::from_indexed(&points, Some(&points), Some(&uv), &indices).unwrap()
}

/// A flat square of `cells * cells` tiles facing up, one unit wide.
pub fn ground(cells: u32) -> Mesh {
    let (mut points, mut uv, mut indices) = (vec![], vec![], vec![]);
    for z in 0..=cells {
        for x in 0..=cells {
            let (u, v) = (x as f32 / cells as f32, z as f32 / cells as f32);
            points.push([u - 0.5, 0., v - 0.5]);
            uv.push([u * 8., v * 8.]);
        }
    }
    for z in 0..cells {
        for x in 0..cells {
            let (i, down) = (z * (cells + 1) + x, cells + 1);
            indices.extend([i, i + down, i + 1, i + 1, i + down, i + down + 1]);
        }
    }
    Mesh::from_indexed(&points, None, Some(&uv), &indices).unwrap()
}

pub fn camera(eye: Vec3, target: Vec3, [width, height]: [u32; 2]) -> Camera {
    Camera {
        eye,
        target,
        up: Vec3::Y,
        vertical_fov: 0.96,
        aspect: width as f32 / height as f32,
        near: 0.1,
        far: 200.,
    }
}

pub fn sun(center: Vec3, shadow_size: u32) -> DirectionalLight {
    DirectionalLight {
        to_light: Vec3(0.5, 0.8, 0.35),
        color: Vec3(1., 0.95, 0.85),
        intensity: 3.,
        shadow_center: center,
        shadow_radius: 14.,
        shadow_size,
    }
}

/// Ground and a field of spheres with varied materials around the origin.
pub fn field(builder: &mut SceneBuilder, count: u32, detail: u32, mapped: bool) {
    let (ball, floor) = (sphere(detail), ground(detail * 2));
    let mut plane = MeshInstance::new(
        &floor,
        Mat4::scale(Vec3(60., 1., 60.)),
        Material::new(Vec3(0.35, 0.4, 0.3), 0.9, 0., 0.),
    );
    plane.mapped = mapped;
    builder.submit(plane);
    for index in 0..count {
        let step = index as f32;
        let (angle, reach) = (step * 2.399, 1.4 * step.sqrt());
        let at = Vec3(angle.cos() * reach, 0.8, angle.sin() * reach);
        let tint = |shift: f32| 0.5 + 0.4 * (step * 0.7 + shift).sin();
        let mut item = MeshInstance::new(
            &ball,
            Mat4::translation(at) * Mat4::scale(Vec3::ONE * (0.5 + 0.3 * tint(5.))),
            Material::new(
                Vec3(tint(0.), tint(2.), tint(4.)),
                0.2 + 0.6 * tint(1.),
                f32::from(u8::from(index % 4 == 0)),
                0.,
            ),
        );
        item.mapped = mapped;
        builder.submit(item);
    }
}

/// Tiled color, normals and, if requested, an aux map with round holes.
pub fn maps(holes: bool) -> SurfaceMaps {
    const N: u32 = 64;
    let pixel = |f: &dyn Fn(f32, f32) -> [u8; 4]| -> Vec<u8> {
        let each = (0..N * N).flat_map(|i| f((i % N) as f32 / N as f32, (i / N) as f32 / N as f32));
        each.collect()
    };
    let wave = |v: f32| (v * std::f32::consts::TAU).sin();
    let color = pixel(&|u, v| {
        let shade = 180. + 60. * wave(u * 2.) * wave(v * 2.);
        [shade as u8, (shade * 0.9) as u8, (shade * 0.8) as u8, 210]
    });
    let normal = pixel(&|u, v| {
        let (x, y) = (0.3 * wave(u * 4.), 0.3 * wave(v * 4.));
        let z = (1. - x * x - y * y).sqrt();
        [x, y, z, 1.].map(|c| (c * 127.5 + 127.5) as u8)
    });
    if !holes {
        return SurfaceMaps::new(N, N, color, normal).unwrap();
    }
    let aux = pixel(&|u, v| {
        let open = (u - 0.5).hypot(v - 0.5) < 0.3;
        [0, 0, 0, if open { 0 } else { 255 }]
    });
    SurfaceMaps::new_with_aux(N, N, color, normal, aux).unwrap()
}
