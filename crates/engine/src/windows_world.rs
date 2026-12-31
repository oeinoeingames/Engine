use crate::windows_gpu::linear_color;
use core::{mem::size_of_val, slice};
use scene::{DrawRange, Effect, EngineScene, EngineVertex, FixedVertices};
use wgpu::*;

pub(crate) struct WorldMaps<'a> {
    pub width: u32,
    pub height: u32,
    pub key: u64,
    pub color: &'a [u8],
    pub normal: &'a [u8],
    pub aux: Option<&'a [u8]>,
}

pub(crate) struct WorldEnvironment<'a> {
    pub width: u32,
    pub height: u32,
    pub key: u64,
    pub pixels: &'a [u16],
    pub intensity: f32,
    pub yaw: f32,
}

pub(crate) struct WorldFrame<'a> {
    pub scene: &'a EngineScene,
    pub vertices: &'a [EngineVertex],
    pub maps: Option<WorldMaps<'a>>,
    pub environment: Option<WorldEnvironment<'a>>,
    pub effects: &'a [Effect],
    /// `None` draws every vertex.
    pub view_ranges: Option<&'a [DrawRange]>,
    pub shadow_ranges: Option<&'a [DrawRange]>,
    pub fixed: Option<FixedVertices>,
    pub exposure_ev: f32,
    pub debug_view: u32,
}

impl WorldFrame<'_> {
    fn uniforms(&self) -> [f32; 68] {
        let sc = self.scene;
        let mut data = [0.0; 68];
        data[..16].copy_from_slice(&sc.view_projection);
        data[16..32].copy_from_slice(&sc.light_view_projection);
        data[32..35].copy_from_slice(&sc.eye);
        data[35] = sc.ambient;
        data[36..39].copy_from_slice(&sc.to_light);
        data[39] = sc.intensity;
        data[40..43].copy_from_slice(&sc.light_color);
        data[43] = sc.shadow_size as f32;
        for (i, light) in sc.points.iter().enumerate() {
            let start = 44 + i * 8;
            data[start..start + 3].copy_from_slice(&light.position);
            data[start + 3] = light.radius;
            data[start + 4..start + 7].copy_from_slice(&light.color);
            data[start + 7] = light.intensity;
        }
        if let Some(env) = &self.environment {
            data[60..64].copy_from_slice(&[
                env.width as f32,
                env.height as f32,
                env.intensity,
                env.yaw,
            ]);
        }
        data[64] = self.exposure_ev.exp2();
        data[65] = self.debug_view as f32;
        data[66] = if self.maps.as_ref().is_some_and(|m| m.aux.is_some()) {
            1.0
        } else {
            0.0
        };
        data
    }
}

#[derive(PartialEq, Eq, Default)]
struct MaterialKey {
    surface: Option<(u64, u32, u32, bool)>,
    environment: Option<(u64, u32, u32)>,
}

struct EffectRenderer {
    pipeline: RenderPipeline,
    layout: BindGroupLayout,
    uniforms: Buffer,
    instances: Option<Buffer>,
    /// Samples the world depth, so it is rebuilt with that texture.
    bind: Option<BindGroup>,
}

struct Depth {
    size: [u32; 2],
    view: TextureView,
}

pub(crate) struct WorldRenderer {
    world: RenderPipeline,
    world_opaque: RenderPipeline,
    shadow: RenderPipeline,
    shadow_opaque: RenderPipeline,
    effects: EffectRenderer,
    uniforms: Buffer,
    scene: BindGroup,
    material_layout: BindGroupLayout,
    shadow_layout: BindGroupLayout,
    material_key: MaterialKey,
    material: BindGroup,
    repeat_sampler: Sampler,
    clamp_sampler: Sampler,
    vertices: Option<Buffer>,
    /// Leading contents of `vertices` left over from earlier frames.
    fixed: Option<FixedVertices>,
    depth: Option<Depth>,
    shadow_depth: (Depth, BindGroup),
}

const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
const VERTEX_ATTRIBUTES: [VertexAttribute; 7] = vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
                      4 => Float32x4, 5 => Float32x4, 6 => Float32x4];
const EFFECT_ATTRIBUTES: [VertexAttribute; 4] =
    vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
const _: () = assert!(size_of::<EngineVertex>() == 7 * size_of::<[f32; 4]>());

impl WorldRenderer {
    pub(crate) fn new(
        adapter: &Adapter,
        device: &Device,
        queue: &Queue,
        format: TextureFormat,
    ) -> Self {
        let downlevel = adapter.get_downlevel_capabilities().flags;
        let shadow_bias = shadow_bias(downlevel.contains(DownlevelFlags::DEPTH_BIAS_CLAMP));
        let scene_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Relay scene uniform layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new((68 * size_of::<f32>()) as u64),
                },
                count: None,
            }],
        });
        let material_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Relay material layout"),
            entries: &core::array::from_fn::<_, 6, _>(|i| BindGroupLayoutEntry {
                binding: i as u32,
                visibility: ShaderStages::FRAGMENT,
                ty: if i == 0 || i == 5 {
                    BindingType::Sampler(SamplerBindingType::Filtering)
                } else {
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    }
                },
                count: None,
            }),
        });
        let shadow_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Relay shadow layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Relay world shaders"),
            source: ShaderSource::Wgsl(include_str!("windows_world.wgsl").into()),
        });
        let world = pipeline(
            device,
            &shader,
            &[&scene_layout, &material_layout, &shadow_layout],
            Some(format),
            Some("world_fragment"),
            Default::default(),
        );
        let world_opaque = pipeline(
            device,
            &shader,
            &[&scene_layout, &material_layout, &shadow_layout],
            Some(format),
            Some("opaque_fragment"),
            Default::default(),
        );
        let shadow = pipeline(
            device,
            &shader,
            &[&scene_layout, &material_layout],
            None,
            Some("shadow_fragment"),
            shadow_bias,
        );
        let shadow_opaque = pipeline(
            device,
            &shader,
            &[&scene_layout, &material_layout],
            None,
            None,
            shadow_bias,
        );
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("Relay scene uniforms"),
            size: (68 * size_of::<f32>()) as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scene = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Relay scene uniforms"),
            layout: &scene_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let repeat_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Relay repeat material sampler"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Relay environment sampler"),
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..Default::default()
        });
        let material = material_group(
            device,
            queue,
            &material_layout,
            &repeat_sampler,
            &clamp_sampler,
            None,
            None,
        );
        let shadow_depth = shadow_target(device, &shadow_layout, 1);
        Self {
            world,
            world_opaque,
            shadow,
            shadow_opaque,
            effects: EffectRenderer::new(device, format),
            uniforms,
            scene,
            material_layout,
            shadow_layout,
            material,
            material_key: MaterialKey::default(),
            repeat_sampler,
            clamp_sampler,
            vertices: None,
            fixed: None,
            depth: None,
            shadow_depth,
        }
    }

    pub(crate) fn draw(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        size: [u32; 2],
        frame: &WorldFrame<'_>,
    ) -> Result<(), String> {
        if self.depth.as_ref().is_none_or(|depth| depth.size != size) {
            self.depth = Some(depth_target(
                device,
                size,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            ));
            self.effects.bind = None;
        }
        let shadow_size = frame.scene.shadow_size.max(1);
        if self.shadow_depth.0.size[0] != shadow_size {
            self.shadow_depth = shadow_target(device, &self.shadow_layout, shadow_size);
        }
        let material_key = MaterialKey {
            surface: frame
                .maps
                .as_ref()
                .map(|maps| (maps.key, maps.width, maps.height, maps.aux.is_some())),
            environment: frame
                .environment
                .as_ref()
                .map(|env| (env.key, env.width, env.height)),
        };
        if self.material_key != material_key {
            self.material = material_group(
                device,
                queue,
                &self.material_layout,
                &self.repeat_sampler,
                &self.clamp_sampler,
                frame.maps.as_ref(),
                frame.environment.as_ref(),
            );
            self.material_key = material_key;
        }

        let vertex_bytes = size_of_val(frame.vertices) as u64;
        let max_buffer_size = device.limits().max_buffer_size;
        if vertex_bytes == 0 || vertex_bytes > max_buffer_size {
            return Err("world geometry exceeds the graphics device vertex buffer limit".into());
        }
        if self
            .vertices
            .as_ref()
            .is_none_or(|buffer| buffer.size() < vertex_bytes)
        {
            self.vertices = Some(device.create_buffer(&BufferDescriptor {
                label: Some("Relay world vertex buffer"),
                size: vertex_bytes.next_power_of_two().min(max_buffer_size),
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.fixed = None;
        }
        let vertices = self.vertices.as_ref().unwrap();
        let resident = match frame.fixed {
            Some(fixed) if self.fixed == frame.fixed => fixed.count,
            _ => 0,
        };
        self.fixed = frame.fixed;
        // EngineVertex consists of seven packed vec4<f32> slots with no padding.
        if resident < frame.vertices.len() {
            queue.write_buffer(
                vertices,
                (resident * size_of::<EngineVertex>()) as u64,
                unsafe { initialized_bytes(&frame.vertices[resident..]) },
            );
        }
        queue.write_buffer(&self.uniforms, 0, unsafe {
            initialized_bytes(&frame.uniforms())
        });

        let cutout = frame.maps.as_ref().is_some_and(|maps| maps.aux.is_some());
        let effects = frame.debug_view == 0 && !frame.effects.is_empty();
        if frame.scene.shadow_size > 0 {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Relay directional shadow"),
                depth_stencil_attachment: Some(depth_attachment(
                    &self.shadow_depth.0.view,
                    StoreOp::Store,
                )),
                ..Default::default()
            });
            pass.set_pipeline(if cutout {
                &self.shadow
            } else {
                &self.shadow_opaque
            });
            pass.set_bind_group(0, &self.scene, &[]);
            pass.set_bind_group(1, &self.material, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..vertex_bytes));
            draw_ranges(&mut pass, frame.shadow_ranges, frame.scene.vertex_count);
        }

        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Relay world pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(linear_color(frame.scene.clear_rgb)),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(depth_attachment(
                &self.depth.as_ref().unwrap().view,
                if effects {
                    StoreOp::Store
                } else {
                    StoreOp::Discard
                },
            )),
            ..Default::default()
        });
        pass.set_pipeline(if cutout {
            &self.world
        } else {
            &self.world_opaque
        });
        pass.set_bind_group(0, &self.scene, &[]);
        pass.set_bind_group(1, &self.material, &[]);
        pass.set_bind_group(2, &self.shadow_depth.1, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..vertex_bytes));
        draw_ranges(&mut pass, frame.view_ranges, frame.scene.vertex_count);
        drop(pass);
        if effects {
            let depth = &self.depth.as_ref().unwrap().view;
            self.effects
                .draw(device, queue, encoder, target, depth, size, frame);
        }
        Ok(())
    }
}

impl EffectRenderer {
    fn new(device: &Device, format: TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Relay effect layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(size_of::<[f32; 24]>() as u64),
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Relay effect shaders"),
            source: ShaderSource::Wgsl(include_str!("windows_effects.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Relay effect pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Relay effect pipeline"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &shader,
                entry_point: Some("effect_vertex"),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: size_of::<Effect>() as u64,
                    step_mode: VertexStepMode::Instance,
                    attributes: &EFFECT_ATTRIBUTES,
                })],
                compilation_options: Default::default(),
            },
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("effect_fragment"),
                // The shader outputs premultiplied light with its own opacity,
                // so adding and blending over share one pipeline.
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("Relay effect uniforms"),
            size: size_of::<[f32; 24]>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            uniforms,
            instances: None,
            bind: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        depth: &TextureView,
        [width, height]: [u32; 2],
        frame: &WorldFrame<'_>,
    ) {
        let bytes = size_of_val(frame.effects) as u64;
        if self
            .instances
            .as_ref()
            .is_none_or(|buffer| buffer.size() < bytes)
        {
            self.instances = Some(device.create_buffer(&BufferDescriptor {
                label: Some("Relay effect instances"),
                size: bytes.next_power_of_two().max(4096),
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let instances = self.instances.as_ref().unwrap();
        // Effect consists of sixteen f32 values with no padding.
        queue.write_buffer(instances, 0, unsafe { initialized_bytes(frame.effects) });
        queue.write_buffer(&self.uniforms, 0, unsafe {
            initialized_bytes(&frame.scene.effect_view(width, height))
        });
        let bind = self.bind.get_or_insert_with(|| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("Relay effect inputs"),
                layout: &self.layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: self.uniforms.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(depth),
                    },
                ],
            })
        });
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Relay effect pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &*bind, &[]);
        pass.set_vertex_buffer(0, instances.slice(..bytes));
        pass.draw(0..4, 0..frame.effects.len() as u32);
    }
}

fn draw_ranges(pass: &mut RenderPass<'_>, ranges: Option<&[DrawRange]>, vertices: u32) {
    let all = [DrawRange {
        first: 0,
        count: vertices,
    }];
    for range in ranges.unwrap_or(&all) {
        pass.draw(range.first..range.first + range.count, 0..1);
    }
}

/// Pushes casters away from the light so that a surface does not shadow itself.
/// The Metal renderer uses the same slope and limit.
fn shadow_bias(can_clamp: bool) -> DepthBiasState {
    DepthBiasState {
        constant: 0,
        slope_scale: 1.0,
        clamp: if can_clamp { 0.002 } else { 0.0 },
    }
}

fn pipeline(
    device: &Device,
    shader: &ShaderModule,
    groups: &[&BindGroupLayout],
    format: Option<TextureFormat>,
    fragment: Option<&str>,
    bias: DepthBiasState,
) -> RenderPipeline {
    let groups: Vec<_> = groups.iter().map(|group| Some(*group)).collect();
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Relay geometry pipeline layout"),
        bind_group_layouts: &groups,
        immediate_size: 0,
    });
    let targets = format.map(|format| Some(ColorTargetState::from(format)));
    let world = format.is_some();
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(if world {
            "Relay world pipeline"
        } else {
            "Relay shadow pipeline"
        }),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(if world {
                "world_vertex"
            } else {
                "shadow_vertex"
            }),
            buffers: &[Some(VertexBufferLayout {
                array_stride: size_of::<EngineVertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &VERTEX_ATTRIBUTES,
            })],
            compilation_options: Default::default(),
        },
        primitive: Default::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias,
        }),
        multisample: Default::default(),
        fragment: fragment.map(|entry| FragmentState {
            module: shader,
            entry_point: Some(entry),
            targets: targets.as_slice(),
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn depth_target(device: &Device, size: [u32; 2], usage: TextureUsages) -> Depth {
    let texture = texture(device, size, DEPTH_FORMAT, usage);
    Depth {
        size,
        view: texture.create_view(&Default::default()),
    }
}

fn shadow_target(device: &Device, layout: &BindGroupLayout, size: u32) -> (Depth, BindGroup) {
    let depth = depth_target(
        device,
        [size, size],
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
    );
    let bind = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Relay directional shadow texture"),
        layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: BindingResource::TextureView(&depth.view),
        }],
    });
    (depth, bind)
}

fn depth_attachment(view: &TextureView, store: StoreOp) -> RenderPassDepthStencilAttachment<'_> {
    RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(Operations {
            load: LoadOp::Clear(1.0),
            store,
        }),
        stencil_ops: None,
    }
}

fn material_group(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    repeat: &Sampler,
    clamp: &Sampler,
    maps: Option<&WorldMaps>,
    environment: Option<&WorldEnvironment>,
) -> BindGroup {
    let size = maps.map_or([1, 1], |m| [m.width, m.height]);
    let colors = upload(
        device,
        queue,
        size,
        TextureFormat::Rgba8UnormSrgb,
        4,
        maps.map_or(&[255; 4], |m| m.color),
    );
    let normals = upload(
        device,
        queue,
        size,
        TextureFormat::Rgba8Unorm,
        4,
        maps.map_or(&[128, 128, 255, 255], |m| m.normal),
    );
    let (aux_data, aux_size) = match maps.and_then(|m| m.aux) {
        Some(data) => (data, size),
        None => ([255; 4].as_slice(), [1, 1]),
    };
    let aux = upload(
        device,
        queue,
        aux_size,
        TextureFormat::Rgba8UnormSrgb,
        4,
        aux_data,
    );
    let (env_data, env_size) = match environment {
        // Each u16 holds one little-endian half-float channel for a Windows target.
        Some(env) => (
            unsafe { initialized_bytes(env.pixels) },
            [env.width, env.height * 2],
        ),
        None => ([0; 8].as_slice(), [1, 1]),
    };
    let env = upload(
        device,
        queue,
        env_size,
        TextureFormat::Rgba16Float,
        8,
        env_data,
    );
    let resources = [
        BindingResource::Sampler(repeat),
        BindingResource::TextureView(&colors),
        BindingResource::TextureView(&normals),
        BindingResource::TextureView(&aux),
        BindingResource::TextureView(&env),
        BindingResource::Sampler(clamp),
    ];
    let entries = core::array::from_fn::<_, 6, _>(|i| BindGroupEntry {
        binding: i as u32,
        resource: resources[i].clone(),
    });
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("Relay material textures"),
        layout,
        entries: &entries,
    })
}

fn texture(
    device: &Device,
    [width, height]: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: None,
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage,
        view_formats: &[],
    })
}

fn upload(
    device: &Device,
    queue: &Queue,
    size: [u32; 2],
    format: TextureFormat,
    bytes_per_pixel: u32,
    data: &[u8],
) -> TextureView {
    let texture = texture(
        device,
        size,
        format,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    queue.write_texture(
        texture.as_image_copy(),
        data,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size[0] * bytes_per_pixel),
            rows_per_image: Some(size[1]),
        },
        texture.size(),
    );
    texture.create_view(&Default::default())
}

// The caller supplies plain numeric data whose full representation is initialized.
unsafe fn initialized_bytes<T>(values: &[T]) -> &[u8] {
    unsafe { slice::from_raw_parts(values.as_ptr().cast(), size_of_val(values)) }
}
