use crate::host::FrameSample;
use crate::windows_quads::{Quad, QuadRenderer};
#[cfg(feature = "3d")]
use crate::windows_world::{WorldFrame, WorldRenderer};
use core::{cell::Cell, ffi::c_void, num::NonZeroIsize};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

std::thread_local! {
    static ACTIVE_BACKEND: Cell<Option<&'static str>> = const { Cell::new(None) };
}

pub(crate) fn active_backend() -> Option<&'static str> {
    ACTIVE_BACKEND.get()
}

pub(crate) fn reset_backend() {
    ACTIVE_BACKEND.set(None);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
}

const FRAME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
// The stored bytes of the frame, for quads that blend as the CPU does.
const QUAD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const _: () = assert!(size_of::<Quad>() == size_of::<crate::graphics::Quad>());
const PRESENT_SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@group(0) @binding(0) var frame_texture: texture_2d<f32>;

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> VertexOutput {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var output: VertexOutput;
    output.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    output.uv = uv;
    return output;
}

fn frame_pixel(uv: vec2<f32>) -> vec4<f32> {
    let size = textureDimensions(frame_texture);
    let pixel = min(vec2<u32>(uv * vec2<f32>(size)), size - vec2<u32>(1u));
    return textureLoad(frame_texture, vec2<i32>(pixel), 0);
}

@fragment
fn blit(input: VertexOutput) -> @location(0) vec4<f32> {
    return frame_pixel(input.uv);
}

@fragment
fn blit_unorm(input: VertexOutput) -> @location(0) vec4<f32> {
    let linear = frame_pixel(input.uv).rgb;
    let srgb = select(linear * 12.92, 1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055,
                      linear > vec3<f32>(0.0031308));
    return vec4<f32>(srgb, 1.0);
}
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Auto,
    Vulkan,
    Direct3d12,
}

pub(crate) struct FrameExtent {
    pub render: [u32; 2],
    pub client: [u32; 2],
    pub fit: bool,
}

/// Draw commands in place of an overlay, positioned on a `canvas` of this size.
pub(crate) struct QuadFrame<'a> {
    pub quads: &'a [Quad],
    pub canvas: [u32; 2],
}

struct ColorImage {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct DisplayPipelines {
    image_layout: wgpu::BindGroupLayout,
    present: wgpu::RenderPipeline,
    overlay: wgpu::RenderPipeline,
}

const TIMESTAMP_SLOTS: usize = 8;
const TIMESTAMP_BYTES: u64 = 2 * wgpu::QUERY_SIZE as u64;
const TIMESTAMP_RESOLVE_STRIDE: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
const TIMESTAMP_HISTORY: usize = 2048;
const MAP_PENDING: u8 = 0;
const MAP_READY: u8 = 1;
const MAP_FAILED: u8 = 2;

struct TimestampReadback {
    buffer: wgpu::Buffer,
    status: Arc<AtomicU8>,
    frame: Option<u64>,
}

struct GpuTimings {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readbacks: [TimestampReadback; TIMESTAMP_SLOTS],
    period_ns: f64,
    history: Box<[(u64, u64); TIMESTAMP_HISTORY]>,
}

pub(crate) struct WindowsGpu {
    /// `None` renders on the adapter with no window or display.
    surface: Option<wgpu::Surface<'static>>,
    instance: wgpu::Instance,
    window: Option<Win32WindowHandle>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    needs_configure: bool,
    display: DisplayPipelines,
    target: Option<ColorImage>,
    overlay: Option<ColorImage>,
    quads: QuadRenderer,
    #[cfg(feature = "3d")]
    world: WorldRenderer,
    timings: Option<GpuTimings>,
    error: Arc<Mutex<Option<String>>>,
}

impl WindowsGpu {
    /// A non-null HWND must have been created by this module's executable and must
    /// remain valid on the calling thread until this renderer is dropped. A null
    /// HWND renders offscreen.
    pub(crate) unsafe fn new(hwnd: *mut c_void, backend: Backend) -> Result<Self, String> {
        reset_backend();
        let window = match NonZeroIsize::new(hwnd as isize) {
            Some(hwnd) => {
                let mut window = Win32WindowHandle::new(hwnd);
                window.hinstance =
                    NonZeroIsize::new(unsafe { GetModuleHandleW(core::ptr::null()) } as isize);
                if window.hinstance.is_none() {
                    return Err("could not obtain the Windows instance handle".into());
                }
                Some(window)
            }
            None => None,
        };

        match backend {
            Backend::Vulkan => unsafe { Self::open(window, wgpu::Backends::VULKAN) }
                .map_err(|error| format!("Vulkan: {error}")),
            Backend::Direct3d12 => unsafe { Self::open(window, wgpu::Backends::DX12) }
                .map_err(|error| format!("Direct3D 12: {error}")),
            Backend::Auto => match unsafe { Self::open(window, wgpu::Backends::DX12) } {
                Ok(gpu) => Ok(gpu),
                Err(dx12_error) => {
                    unsafe { Self::open(window, wgpu::Backends::VULKAN) }.map_err(|vulkan_error| {
                        format!("Direct3D 12: {dx12_error}; Vulkan: {vulkan_error}")
                    })
                }
            },
        }
    }

    unsafe fn open(
        window: Option<Win32WindowHandle>,
        backends: wgpu::Backends,
    ) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Auto;
        let instance = wgpu::Instance::new(descriptor);
        let surface = match window {
            Some(window) => Some(unsafe { create_surface(&instance, window) }?),
            None => None,
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: surface.as_ref(),
            ..Default::default()
        }))
        .map_err(|error| format!("could not find a compatible graphics adapter: {error}"))?;

        // Without a window the present pipeline is never used; any format builds it.
        let mut config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
            color_space: Default::default(),
        };
        if let Some(surface) = &surface {
            let capabilities = surface.get_capabilities(&adapter);
            config = surface
                .get_default_config(&adapter, 1, 1)
                .ok_or("the adapter cannot present to the window")?;
            config.format = capabilities
                .formats
                .iter()
                .find(|format| format.has_srgb_suffix())
                .or_else(|| {
                    capabilities.formats.iter().find(|format| {
                        matches!(
                            format,
                            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
                        )
                    })
                })
                .copied()
                .ok_or("the adapter has no compatible SDR surface format")?;
            config.present_mode = wgpu::PresentMode::Fifo;
        }

        let timestamp_features =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        let can_timestamp = adapter.features().contains(timestamp_features);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Relay Windows display"),
            required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
            required_features: if can_timestamp {
                timestamp_features
            } else {
                wgpu::Features::empty()
            },
            ..Default::default()
        }))
        .map_err(|error| format!("could not create graphics device: {error}"))?;
        let error = Arc::new(Mutex::new(None));
        let uncaptured = Arc::clone(&error);
        device.on_uncaptured_error(Arc::new(move |failure: wgpu::Error| {
            uncaptured
                .lock()
                .unwrap()
                .get_or_insert_with(|| failure.to_string());
        }));
        let lost = Arc::clone(&error);
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                lost.lock()
                    .unwrap()
                    .get_or_insert_with(|| format!("graphics device lost: {message}"));
            }
        });

        let display = DisplayPipelines::new(&device, config.format);
        #[cfg(feature = "3d")]
        let world = WorldRenderer::new(&adapter, &device, &queue, FRAME_FORMAT);
        let quads = QuadRenderer::new(&device, QUAD_FORMAT);
        let period_ns = f64::from(queue.get_timestamp_period());
        let timings = if can_timestamp && period_ns.is_finite() && period_ns > 0.0 {
            Some(GpuTimings::new(&device, period_ns))
        } else {
            eprintln!(
                "Windows GPU timing unavailable: the adapter does not support frame timestamps"
            );
            None
        };
        if let Some(error) = error.lock().unwrap().take() {
            return Err(error);
        }

        ACTIVE_BACKEND.set(match adapter.get_info().backend {
            wgpu::Backend::Dx12 => Some("dx12"),
            wgpu::Backend::Vulkan => Some("vulkan"),
            _ => None,
        });

        Ok(Self {
            surface,
            instance,
            window,
            device,
            queue,
            config,
            needs_configure: true,
            display,
            target: None,
            overlay: None,
            quads,
            #[cfg(feature = "3d")]
            world,
            timings,
            error,
        })
    }

    /// # Safety
    /// The pixels the quads point at must be readable, as `EngineQuad` says.
    pub(crate) unsafe fn present(
        &mut self,
        overlay: Option<(&[u8], u32, u32)>,
        quads: Option<QuadFrame<'_>>,
        clear_rgb: [f32; 3],
        #[cfg(feature = "3d")] scene: Option<&WorldFrame<'_>>,
        extent: FrameExtent,
        frame_index: u64,
    ) -> Result<(), String> {
        self.check_error()?;
        let [width, height] = extent.render;
        let [window_width, window_height] = extent.client;
        if window_width == 0 || window_height == 0 {
            return Ok(());
        }
        let max_size = self.device.limits().max_texture_dimension_2d;
        if width == 0
            || height == 0
            || [width, height, window_width, window_height]
                .into_iter()
                .any(|n| n > max_size)
        {
            return Err(format!(
                "frame or window dimensions exceed the graphics device limit of {max_size}"
            ));
        }
        if let Some(surface) = &self.surface {
            if self.needs_configure
                || (self.config.width, self.config.height) != (window_width, window_height)
            {
                self.config.width = window_width;
                self.config.height = window_height;
                surface.configure(&self.device, &self.config);
                self.check_error()?;
                self.needs_configure = false;
            }
        }

        let acquired = self
            .surface
            .as_ref()
            .map(|surface| surface.get_current_texture());
        let surface_frame = match acquired {
            None => None,
            Some(acquired) => match acquired {
                wgpu::CurrentSurfaceTexture::Success(frame) => Some(frame),
                wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    self.needs_configure = true;
                    Some(frame)
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    None
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    self.needs_configure = true;
                    None
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    self.check_error()?;
                    // The host keeps the HWND alive until this renderer is dropped.
                    if let Some(window) = self.window {
                        self.surface = Some(unsafe { create_surface(&self.instance, window) }?);
                    }
                    self.needs_configure = true;
                    None
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    self.check_error()?;
                    return Err("could not acquire a graphics surface texture".into());
                }
            },
        };

        let target = color_image(
            &mut self.target,
            &self.device,
            &self.display.image_layout,
            [width, height],
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[QUAD_FORMAT],
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let timing_slot = self
            .timings
            .as_mut()
            .and_then(|timings| timings.begin(&mut encoder));

        #[cfg(feature = "3d")]
        let has_world = if let Some(world) = scene {
            self.world.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                &target.view,
                [width, height],
                world,
            )?;
            true
        } else {
            false
        };
        #[cfg(not(feature = "3d"))]
        let has_world = false;

        if let Some((rgba, overlay_width, overlay_height)) = overlay {
            if overlay_width == 0
                || overlay_height == 0
                || overlay_width > max_size
                || overlay_height > max_size
            {
                return Err(format!(
                    "invalid overlay dimensions {overlay_width}x{overlay_height}"
                ));
            }
            let pixels = u64::from(overlay_width) * u64::from(overlay_height);
            if rgba.len() as u64 != pixels * 4 {
                return Err("RGBA buffer size does not match the overlay dimensions".into());
            }
            let overlay = color_image(
                &mut self.overlay,
                &self.device,
                &self.display.image_layout,
                [overlay_width, overlay_height],
                wgpu::TextureUsages::COPY_DST,
                &[],
            );
            self.queue.write_texture(
                overlay.texture.as_image_copy(),
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(overlay_width * 4),
                    rows_per_image: Some(overlay_height),
                },
                overlay.texture.size(),
            );
            let load = if has_world {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(linear_color(clear_rgb))
            };
            let mut pass = color_pass(&mut encoder, &target.view, load);
            draw_image(&mut pass, &self.display.overlay, overlay);
        } else if !has_world {
            color_pass(
                &mut encoder,
                &target.view,
                wgpu::LoadOp::Clear(linear_color(clear_rgb)),
            );
        }

        if let Some(frame) = quads {
            let view = target.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(QUAD_FORMAT),
                ..Default::default()
            });
            // Safety: the caller vouches for the pixels.
            unsafe {
                self.quads.draw(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &view,
                    frame.canvas,
                    frame.quads,
                )
            }?;
        }

        if let Some(frame) = &surface_frame {
            let view = frame.texture.create_view(&Default::default());
            let mut pass = color_pass(&mut encoder, &view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            if extent.fit {
                let [x, y, w, h] = fitted_viewport(extent.client, extent.render);
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                pass.set_scissor_rect(x, y, w, h);
            }
            draw_image(&mut pass, &self.display.present, target);
        }

        if let Some((timings, slot)) = self.timings.as_ref().zip(timing_slot) {
            timings.end(&mut encoder, slot);
        }
        if self.queue.submit([encoder.finish()]).is_none() {
            self.check_error()?;
            return Err("could not submit a graphics frame".into());
        }
        if let Some((timings, slot)) = self.timings.as_mut().zip(timing_slot) {
            timings.map(slot, frame_index);
        }
        if let Some(frame) = surface_frame {
            self.queue.present(frame);
        } else if self.surface.is_none() {
            // Nothing else paces submission, so frames would pile up in memory.
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| format!("graphics device did not finish a frame: {error}"))?;
        }
        self.check_error()
    }

    pub(crate) fn capture_rgba(&self) -> Result<Vec<u8>, String> {
        self.check_error()?;
        let target = self
            .target
            .as_ref()
            .ok_or("capture requested before a frame was rendered")?;
        read_rgba(&self.device, &self.queue, &target.texture)
    }

    pub(crate) fn collect_timings(
        &mut self,
        samples: &mut [FrameSample],
        last_frame_count: Option<u64>,
    ) -> [u64; 2] {
        let Some(timings) = &mut self.timings else {
            return [0; 2];
        };
        timings.collect(&self.device, samples);
        last_frame_count.map_or([0; 2], |frames| timings.percentiles(frames))
    }

    fn check_error(&self) -> Result<(), String> {
        self.error.lock().unwrap().take().map_or(Ok(()), Err)
    }
}

// Same integer fit as Win32's input viewport. Each side is positive on an
// active surface, even if the client is narrower than a scaled content pixel.
fn fitted_viewport(client: [u32; 2], render: [u32; 2]) -> [u32; 4] {
    let [cw, ch] = client.map(u64::from);
    let [rw, rh] = render.map(u64::from);
    let (w, h) = if cw * rh > ch * rw {
        ((ch * rw / rh).max(1), ch)
    } else {
        (cw, (cw * rh / rw).max(1))
    };
    [(cw - w) / 2, (ch - h) / 2, w, h].map(|value| value as u32)
}

impl GpuTimings {
    fn new(device: &wgpu::Device, period_ns: f64) -> Self {
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Relay frame timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: 2 * TIMESTAMP_SLOTS as u32,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Relay timestamp resolve"),
            size: TIMESTAMP_RESOLVE_STRIDE * TIMESTAMP_SLOTS as u64,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readbacks = std::array::from_fn(|_| TimestampReadback {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Relay timestamp readback"),
                size: TIMESTAMP_BYTES,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            status: Arc::new(AtomicU8::new(MAP_PENDING)),
            frame: None,
        });
        Self {
            queries,
            resolve,
            readbacks,
            period_ns,
            history: Box::new([(0, 0); TIMESTAMP_HISTORY]),
        }
    }

    fn begin(&self, encoder: &mut wgpu::CommandEncoder) -> Option<usize> {
        let slot = self
            .readbacks
            .iter()
            .position(|slot| slot.frame.is_none())?;
        encoder.write_timestamp(&self.queries, slot as u32 * 2);
        Some(slot)
    }

    fn end(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        // A pending frame owns its query pair and resolve range until mapped.
        let first = slot as u32 * 2;
        let offset = slot as u64 * TIMESTAMP_RESOLVE_STRIDE;
        encoder.write_timestamp(&self.queries, first + 1);
        encoder.resolve_query_set(&self.queries, first..first + 2, &self.resolve, offset);
        encoder.copy_buffer_to_buffer(
            &self.resolve,
            offset,
            &self.readbacks[slot].buffer,
            0,
            TIMESTAMP_BYTES,
        );
    }

    fn map(&mut self, slot: usize, frame_index: u64) {
        let readback = &mut self.readbacks[slot];
        readback.frame = Some(frame_index);
        readback.status.store(MAP_PENDING, Ordering::Relaxed);
        let status = Arc::clone(&readback.status);
        readback
            .buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let mapped = if result.is_ok() {
                    MAP_READY
                } else {
                    MAP_FAILED
                };
                status.store(mapped, Ordering::Release);
            });
    }

    fn collect(&mut self, device: &wgpu::Device, samples: &mut [FrameSample]) {
        if !self.readbacks.iter().any(|slot| slot.frame.is_some()) {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        for slot in &mut self.readbacks {
            let Some(frame) = slot.frame else { continue };
            let status = slot.status.load(Ordering::Acquire);
            if status == MAP_PENDING {
                continue;
            }
            slot.frame = None;
            if status == MAP_FAILED {
                continue;
            }
            let elapsed = slot.buffer.get_mapped_range(..).ok().and_then(|bytes| {
                let start = u64::from_le_bytes(bytes[..8].try_into().ok()?);
                let end = u64::from_le_bytes(bytes[8..].try_into().ok()?);
                let ns = (end.checked_sub(start)? as f64 * self.period_ns).round() as u64;
                (ns > 0).then_some(ns)
            });
            slot.buffer.unmap();
            if let Some(elapsed) = elapsed {
                self.history[(frame % TIMESTAMP_HISTORY as u64) as usize] = (frame, elapsed);
                if let Some(sample) = samples.get_mut(frame as usize) {
                    sample.gpu_ns = elapsed;
                }
            }
        }
    }

    fn percentiles(&self, frames: u64) -> [u64; 2] {
        let oldest = frames.saturating_sub(TIMESTAMP_HISTORY as u64);
        let mut elapsed: Vec<_> = self
            .history
            .iter()
            .filter_map(|&(frame, ns)| (frame >= oldest && frame < frames && ns > 0).then_some(ns))
            .collect();
        if elapsed.is_empty() {
            return [0; 2];
        }
        elapsed.sort_unstable();
        [95, 99].map(|p| elapsed[(elapsed.len() * p).div_ceil(100) - 1])
    }
}

fn read_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, String> {
    let row_bytes = texture.width() * 4;
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let stride = row_bytes.div_ceil(alignment) * alignment;
    let height = texture.height();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Relay PNG readback"),
        size: u64::from(stride) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    let submission = queue
        .submit([encoder.finish()])
        .ok_or("could not submit GPU capture")?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = tx.send(result);
    });
    let timeout = Duration::from_secs(10);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .map_err(|error| format!("could not complete GPU capture: {error}"))?;
    rx.recv_timeout(timeout)
        .map_err(|error| format!("could not read captured frame: {error}"))?
        .map_err(|error| format!("could not map captured frame: {error}"))?;
    let data = buffer
        .get_mapped_range(..)
        .map_err(|error| error.to_string())?;
    let mut rgba = Vec::with_capacity(row_bytes as usize * height as usize);
    for row in data.chunks_exact(stride as usize) {
        rgba.extend_from_slice(&row[..row_bytes as usize]);
    }
    Ok(rgba)
}

impl DisplayPipelines {
    fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Relay display image"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Relay display layout"),
            bind_group_layouts: &[Some(&image_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Relay display shader"),
            source: wgpu::ShaderSource::Wgsl(PRESENT_SHADER.into()),
        });
        let fragment = if surface_format.has_srgb_suffix() {
            "blit"
        } else {
            "blit_unorm"
        };
        let present = create_pipeline(device, &layout, &shader, surface_format, fragment, None);
        let overlay = create_pipeline(
            device,
            &layout,
            &shader,
            FRAME_FORMAT,
            "blit",
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );
        Self {
            image_layout,
            present,
            overlay,
        }
    }
}

fn color_image<'a>(
    image: &'a mut Option<ColorImage>,
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    [width, height]: [u32; 2],
    usage: wgpu::TextureUsages,
    view_formats: &[wgpu::TextureFormat],
) -> &'a ColorImage {
    if image
        .as_ref()
        .is_none_or(|image| (image.texture.width(), image.texture.height()) != (width, height))
    {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Relay RGBA image"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format: FRAME_FORMAT,
            usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats,
        });
        let view = texture.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        *image = Some(ColorImage {
            texture,
            view,
            bind_group,
        });
    }
    image.as_ref().unwrap()
}

unsafe fn create_surface(
    instance: &wgpu::Instance,
    window: Win32WindowHandle,
) -> Result<wgpu::Surface<'static>, String> {
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Win32(window),
        })
    }
    .map_err(|error| format!("could not create graphics surface: {error}"))
}

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    fragment: &str,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Relay display pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn color_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn draw_image(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    image: &ColorImage,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &image.bind_group, &[]);
    pass.draw(0..3, 0..1);
}

pub(crate) fn linear_color(rgb: [f32; 3]) -> wgpu::Color {
    let [r, g, b] = rgb.map(|channel| {
        let srgb = f64::from(channel.clamp(0.0, 1.0));
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    });
    wgpu::Color { r, g, b, a: 1.0 }
}
