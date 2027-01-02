//! GPU drawing of `EngineFrame.quads` for the Windows host.
//!
//! The shader repeats the sampling of `runtime/core.zig` with whole texel
//! fetches. The target is a non-sRGB view, so blending happens on the stored
//! bytes as it does in the CPU rasterizer and on the other hosts.
//! `tests/render` runs this file on its own, so it depends on wgpu only.
use std::collections::HashMap;

const ATLAS_SIDE: u32 = 2048;
const SMALL_SIDE: u32 = 512; // images up to this size share the atlas
const LARGE_COUNT: usize = 64;
const LARGE_BYTES: u64 = 256 * 1024 * 1024; // beyond these, unused images go
const FLIP_X: u32 = 1;
const FLIP_Y: u32 = 2;
const SOLID: u32 = 4;
const LARGE: u32 = 8;
const ENLARGE: u32 = 16;
const ADDITIVE: u32 = 32;
const SHAPE: u32 = 64;
const TRIANGLE: u32 = 128;
const ROTATED: u32 = 256;

/// `EngineQuad` in engine_host.h.
#[repr(C)]
pub struct Quad {
    pixels: *const u8,
    key: u64,
    revision: u32,
    pitch: u32,
    height: u32,
    tint: u32,
    source: [i32; 4],
    dest: [i32; 4],
    clip: [i32; 4],
    flags: u32,
    order: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    shown: [i32; 4], // x0 y0 x1 y1 after clipping
    dest: [i32; 4],
    source: [i32; 4],
    place: [i32; 3], // atlas x y, flags
    tint: u32,
}

#[derive(Clone)]
struct Place {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    revision: Option<u64>,
}

struct Own {
    place: Place,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    used: u64,
}

struct Batch {
    large: Option<u64>,
    first: u32,
    count: u32,
}

pub struct QuadRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    canvas: wgpu::Buffer,
    atlas: wgpu::Texture,
    atlas_group: wgpu::BindGroup,
    instances: Option<wgpu::Buffer>,
    entries: HashMap<u64, Place>,
    large: HashMap<u64, Own>,
    shelf: [u32; 3], // x, y, height
    frame: u64,
}

impl QuadRenderer {
    /// `format` is the non-sRGB format of the views passed to [`Self::draw`].
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Relay quad images"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Relay quad layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Relay quad shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("windows_quads.wgsl").into()),
        });
        // The shader premultiplies and gives additive quads no coverage, so one
        // state both draws over and adds light, in array order.
        let over = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let attributes = wgpu::vertex_attr_array![
            0 => Sint32x4, 1 => Sint32x4, 2 => Sint32x4, 3 => Sint32x3, 4 => Uint32
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Relay quad pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: over,
                        alpha: over,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let canvas = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Relay quad canvas"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let side = ATLAS_SIDE.min(device.limits().max_texture_dimension_2d);
        let atlas = image(device, side, side);
        let view = atlas.create_view(&Default::default());
        let atlas_group = group(device, &layout, &view, &view, &canvas);
        Self {
            pipeline,
            layout,
            canvas,
            atlas,
            atlas_group,
            instances: None,
            entries: HashMap::new(),
            large: HashMap::new(),
            shelf: [0; 3],
            frame: 0,
        }
    }

    /// Draw over what `view` already holds. `canvas` is the size the quads are
    /// positioned in; a view of another size shows it scaled.
    ///
    /// # Safety
    /// Every quad with pixels must point at `pitch * height * 4` readable bytes.
    pub unsafe fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        canvas: [u32; 2],
        quads: &[Quad],
    ) -> Result<(), String> {
        let limit = device.limits().max_texture_dimension_2d;
        let too_large = |q: &Quad| !q.pixels.is_null() && (q.pitch > limit || q.height > limit);
        if quads.iter().any(too_large) {
            return Err(format!(
                "an image exceeds the graphics device limit of {limit}"
            ));
        }
        self.frame += 1;
        let (instances, batches) = [false, false]
            .into_iter()
            // A frame that overflows an empty atlas gives the rest their own textures.
            .find_map(|spill| {
                let list = unsafe { self.collect(device, queue, canvas, quads, spill) };
                if list.is_none() {
                    self.forget();
                }
                list
            })
            .or_else(|| unsafe { self.collect(device, queue, canvas, quads, true) })
            .ok_or("could not place the frame's images")?;
        self.trim();
        if instances.is_empty() {
            return Ok(());
        }
        let size = [canvas[0] as f32, canvas[1] as f32, 0., 0.];
        queue.write_buffer(&self.canvas, 0, unsafe { bytes(&size) });
        let data = unsafe { bytes(&instances) };
        if self
            .instances
            .as_ref()
            .is_none_or(|buffer| buffer.size() < data.len() as u64)
        {
            self.instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Relay quad instances"),
                size: (data.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.instances.as_ref().unwrap();
        queue.write_buffer(buffer, 0, data);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Relay quads"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, buffer.slice(..));
        for batch in &batches {
            let group = batch
                .large
                .map_or(&self.atlas_group, |key| &self.large[&key].bind_group);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, batch.first..batch.first + batch.count);
        }
        Ok(())
    }

    fn forget(&mut self) {
        self.entries.clear();
        self.shelf = [0; 3];
    }

    // A place in the atlas, or None when it is full.
    fn small(&mut self, key: u64, width: u32, height: u32) -> Option<Place> {
        if let Some(place) = self.entries.get(&key) {
            if (place.width, place.height) == (width, height) {
                return Some(place.clone());
            }
        }
        let side = self.atlas.width();
        let [mut x, mut y, mut row] = self.shelf;
        if x + width > side {
            (x, y, row) = (0, y + row, 0);
        }
        if y + height > side {
            return None;
        }
        self.shelf = [x + width, y, row.max(height)];
        let place = Place {
            x,
            y,
            width,
            height,
            revision: None,
        };
        self.entries.insert(key, place.clone());
        Some(place)
    }

    // A texture of its own, kept until the limits push it out.
    fn own(&mut self, device: &wgpu::Device, key: u64, width: u32, height: u32) -> &mut Own {
        if self
            .large
            .get(&key)
            .is_some_and(|own| (own.place.width, own.place.height) != (width, height))
        {
            self.large.remove(&key);
        }
        let own = self.large.entry(key).or_insert_with(|| {
            let texture = image(device, width, height);
            let bind_group = group(
                device,
                &self.layout,
                &self.atlas.create_view(&Default::default()),
                &texture.create_view(&Default::default()),
                &self.canvas,
            );
            Own {
                place: Place {
                    x: 0,
                    y: 0,
                    width,
                    height,
                    revision: None,
                },
                texture,
                bind_group,
                used: 0,
            }
        });
        own.used = self.frame;
        own
    }

    fn trim(&mut self) {
        let size = |own: &Own| u64::from(own.place.width) * u64::from(own.place.height) * 4;
        let mut total: u64 = self.large.values().map(size).sum();
        let mut idle: Vec<_> = self
            .large
            .iter()
            .filter(|(_, own)| own.used != self.frame)
            .map(|(&key, own)| (own.used, key))
            .collect();
        idle.sort_unstable();
        for (_, key) in idle {
            if self.large.len() <= LARGE_COUNT && total <= LARGE_BYTES {
                break;
            }
            if let Some(own) = self.large.remove(&key) {
                total -= size(&own);
            }
        }
    }

    // Upload what changed and list the instances. None when the atlas filled up.
    unsafe fn collect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        [width, height]: [u32; 2],
        quads: &[Quad],
        spill: bool,
    ) -> Option<(Vec<Instance>, Vec<Batch>)> {
        let mut instances = Vec::with_capacity(quads.len());
        let mut batches: Vec<Batch> = Vec::new();
        for quad in quads {
            let (d, c, s) = (quad.dest, quad.clip, quad.source);
            let x0 = d[0].max(c[0]).max(0);
            let y0 = d[1].max(c[1]).max(0);
            let x1 = d[0]
                .saturating_add(d[2])
                .min(c[0].saturating_add(c[2]))
                .min(width as i32);
            let y1 = d[1]
                .saturating_add(d[3])
                .min(c[1].saturating_add(c[3]))
                .min(height as i32);
            let (x0, y0, x1, y1) = if quad.flags & 0x2000 != 0 {
                let b = turned_bounds(d, quad.flags >> 16);
                (
                    b[0].max(c[0]).max(0),
                    b[1].max(c[1]).max(0),
                    b[2].min(c[0].saturating_add(c[2])).min(width as i32),
                    b[3].min(c[1].saturating_add(c[3])).min(height as i32),
                )
            } else {
                (x0, y0, x1, y1)
            };
            if x1 <= x0 || y1 <= y0 || quad.tint >> 24 == 0 {
                continue;
            }
            let mut flags = SOLID;
            let mut at = [0, 0];
            let mut large = None;
            if !quad.pixels.is_null() {
                let (w, h) = (quad.pitch, quad.height);
                // Unnamed pixels are read again every frame.
                let (key, revision) = if quad.key != 0 {
                    (quad.key, u64::from(quad.revision))
                } else {
                    (1 << 63 | quad.pixels as u64, self.frame << 32)
                };
                let side = self.atlas.width();
                let shared = w <= SMALL_SIDE && h <= SMALL_SIDE && w <= side && h <= side;
                let place = if shared { self.small(key, w, h) } else { None };
                if shared && place.is_none() && !spill {
                    return None;
                }
                flags = quad.flags & (FLIP_X | FLIP_Y);
                let pixels =
                    unsafe { std::slice::from_raw_parts(quad.pixels, w as usize * h as usize * 4) };
                match place {
                    Some(place) => {
                        at = [place.x, place.y];
                        if place.revision != Some(revision) {
                            upload(queue, &self.atlas, at, [w, h], pixels);
                            self.entries.get_mut(&key).unwrap().revision = Some(revision);
                        }
                    }
                    None => {
                        let own = self.own(device, key, w, h);
                        if own.place.revision != Some(revision) {
                            upload(queue, &own.texture, [0, 0], [w, h], pixels);
                            own.place.revision = Some(revision);
                        }
                        flags |= LARGE;
                        large = Some(key);
                    }
                }
                // The CPU's integer path for untinted opaque enlargements.
                if quad.flags & (0x200 | 0x400 | FLIP_X | FLIP_Y) == 0x200
                    && quad.tint == u32::MAX
                    && quad.flags & 0x2000 == 0
                    && s[2] <= 4096
                    && x1 - x0 <= 4096
                {
                    flags |= ENLARGE;
                }
            }
            if quad.flags & 0x400 != 0 {
                flags |= ADDITIVE;
            }
            // The angle or the edge mask keeps the upper bits.
            flags |= quad.flags & 0xffff_0000;
            if quad.flags & 0x2000 != 0 {
                flags |= ROTATED;
            }
            let mut dest = d;
            if quad.flags & 0x800 != 0 {
                flags |= SHAPE;
                if quad.flags & 0x1000 != 0 {
                    flags |= TRIANGLE;
                }
                // A shape has no image: these carry the rest of its geometry.
                dest = [quad.pitch as i32, quad.height as i32, 0, 0];
            }
            // Only a change of own texture starts another draw call.
            match batches.last_mut() {
                Some(batch) if large.is_none() || batch.large.is_none() || batch.large == large => {
                    batch.large = batch.large.or(large);
                    batch.count += 1;
                }
                _ => batches.push(Batch {
                    large,
                    first: instances.len() as u32,
                    count: 1,
                }),
            }
            instances.push(Instance {
                shown: [x0, y0, x1, y1],
                dest,
                source: s,
                place: [at[0] as i32, at[1] as i32, flags as i32],
                tint: quad.tint,
            });
        }
        Some((instances, batches))
    }
}

// x0 y0 x1 y1 of the pixels a turned sprite can touch, as bounds() in graphics.rs.
fn turned_bounds([x, y, w, h]: [i32; 4], turned: u32) -> [i32; 4] {
    let angle = turned as f32 * (std::f32::consts::TAU / 65536.0);
    let (sin, cos) = (angle.sin().abs(), angle.cos().abs());
    let (hx, hy) = (w as f32 * 0.5, h as f32 * 0.5);
    let (x, y) = (x as f32 + hx, y as f32 + hy);
    let (ex, ey) = (cos * hx + sin * hy, sin * hx + cos * hy);
    [
        (x - ex).floor() as i32,
        (y - ey).floor() as i32,
        (x + ex).ceil() as i32,
        (y + ey).ceil() as i32,
    ]
}

unsafe fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), size_of_val(values)) }
}

fn image(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Relay quad image"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    atlas: &wgpu::TextureView,
    large: &wgpu::TextureView,
    canvas: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Relay quad images"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(atlas),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(large),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: canvas.as_entire_binding(),
            },
        ],
    })
}

fn upload(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    [x, y]: [u32; 2],
    [width, height]: [u32; 2],
    pixels: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d { x, y, z: 0 },
            ..texture.as_image_copy()
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
