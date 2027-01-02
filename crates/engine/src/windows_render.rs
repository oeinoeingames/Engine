use super::{Frame, FrameSample, RawOptions, Stats};
use crate::windows_gpu::{Backend, FrameExtent, QuadFrame, WindowsGpu};
#[cfg(feature = "3d")]
use crate::windows_world::{WorldEnvironment, WorldFrame, WorldMaps};
use core::ffi::{c_void, CStr};
use std::{env, fs::File, io::BufWriter, ptr, slice};

const MAX_PIXELS: usize = 16_777_216;

struct Renderer {
    gpu: Option<WindowsGpu>,
    initial_extent: [u32; 2],
    rendered_extent: Option<[u32; 2]>,
    rgba: Vec<u8>,
    linear: [f32; 256],
    srgb: Box<[u8; 4097]>,
    #[cfg(feature = "3d")]
    world: WorldRenderer,
}

impl Renderer {
    // A non-null HWND belongs to the host and must remain alive on this thread.
    unsafe fn new(hwnd: *mut c_void, options: &RawOptions) -> Result<Self, String> {
        let len = rgba_len(options.width, options.height)?;
        // Offscreen runs draw in software, which matches on every machine.
        // Naming a backend draws them on the adapter instead, with no display.
        let requested = env::var_os("RELAY_GRAPHICS_BACKEND").is_some();
        let backend = match env::var("RELAY_GRAPHICS_BACKEND") {
            Ok(value) => match value.to_ascii_lowercase().as_str() {
                "auto" => Backend::Auto,
                "vulkan" => Backend::Vulkan,
                "dx12" | "d3d12" => Backend::Direct3d12,
                _ => return Err(format!("unknown RELAY_GRAPHICS_BACKEND value {value:?}")),
            },
            Err(env::VarError::NotPresent) => Backend::Auto,
            Err(error) => return Err(error.to_string()),
        };
        let gpu = if hwnd.is_null() && !requested && options.offscreen != 2 {
            None
        } else {
            Some(unsafe { WindowsGpu::new(hwnd, backend)? })
        };
        let mut rgba = Vec::new();
        if gpu.is_none() {
            rgba.try_reserve_exact(len)
                .map_err(|error| error.to_string())?;
        }
        let linear = core::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let srgb = Box::new(core::array::from_fn(|i| {
            let c = i as f32 / 4096.0;
            let encoded = if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            (encoded * 255.0).round() as u8
        }));
        Ok(Self {
            gpu,
            initial_extent: [options.width, options.height],
            rendered_extent: None,
            rgba,
            linear,
            srgb,
            #[cfg(feature = "3d")]
            world: WorldRenderer::new(options),
        })
    }

    // The host passes a frame from the native update callback, with borrowed
    // picture buffers valid until the next callback.
    unsafe fn draw(
        &mut self,
        frame: &Frame,
        client: [u32; 2],
        requested: [u32; 2],
        frame_index: u64,
    ) -> Result<(), String> {
        let fit = requested != [0, 0];
        let render = if fit { requested } else { self.initial_extent };
        let [width, height] = render;
        let render_len = rgba_len(width, height)?;
        let overlay = if frame.rgba.is_null() {
            None
        } else {
            let len = rgba_len(frame.width, frame.height)?;
            Some((
                unsafe { slice::from_raw_parts(frame.rgba, len) },
                frame.width,
                frame.height,
            ))
        };
        let quads = if frame.quads.is_null() {
            None
        } else {
            rgba_len(frame.width, frame.height)?;
            Some(unsafe { slice::from_raw_parts(frame.quads, frame.quad_count as usize) })
        };
        #[cfg(feature = "3d")]
        let world = if frame.scene.vertex_count > 0 {
            Some(unsafe { world_frame(frame, self.world.exposure_ev, self.world.view as u32)? })
        } else {
            None
        };
        #[cfg(feature = "3d")]
        let clear = frame.scene.clear_rgb;
        #[cfg(not(feature = "3d"))]
        let clear = [0.0; 3];

        if let Some(gpu) = &mut self.gpu {
            if client.contains(&0) {
                return Ok(());
            }
            let quads = quads.map(|quads| QuadFrame {
                // Safety: both types are EngineQuad.
                quads: unsafe { slice::from_raw_parts(quads.as_ptr().cast(), quads.len()) },
                canvas: [frame.width, frame.height],
            });
            // Safety: the picture's buffers are borrowed until the next callback.
            let presented = unsafe { gpu.present(
                overlay,
                quads,
                clear,
                #[cfg(feature = "3d")]
                world.as_ref(),
                FrameExtent {
                    render,
                    client,
                    fit,
                },
                frame_index,
            ) };
            presented?;
        } else {
            self.rgba
                .try_reserve_exact(render_len.saturating_sub(self.rgba.len()))
                .map_err(|error| error.to_string())?;
            self.rgba.resize(render_len, 0);
            let [r, g, b] = clear.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            self.rgba.as_chunks_mut::<4>().0.fill([r, g, b, 255]);
            #[cfg(feature = "3d")]
            if let Some(world) = world.as_ref() {
                let rendered = self.world.render(world, width, height)?;
                self.rgba.copy_from_slice(rendered);
            }
            if let Some((overlay, source_width, source_height)) = overlay {
                self.composite(
                    overlay,
                    source_width as usize,
                    source_height as usize,
                    render,
                );
            }
            if let Some(quads) = quads {
                let [source_width, source_height] = [frame.width, frame.height];
                if [source_width, source_height] == render {
                    crate::graphics::rasterize_over(quads, &mut self.rgba, width, height);
                } else {
                    let mut layer = vec![0; rgba_len(source_width, source_height)?];
                    crate::graphics::rasterize(quads, &mut layer, source_width, source_height);
                    self.composite(
                        &layer,
                        source_width as usize,
                        source_height as usize,
                        render,
                    );
                }
            }
        }
        self.rendered_extent = Some(render);
        Ok(())
    }

    fn composite(&mut self, overlay: &[u8], width: usize, height: usize, target: [u32; 2]) {
        let [tw, th] = target.map(|size| size as usize);
        let source = overlay.as_chunks::<4>().0;
        let output = self.rgba.as_chunks_mut::<4>().0;
        let blend = |dest: &mut [u8; 4], source: &[u8; 4]| match source[3] {
            0 => {}
            255 => *dest = *source,
            alpha => {
                let alpha = f32::from(alpha) / 255.0;
                for channel in 0..3 {
                    let from = self.linear[usize::from(dest[channel])];
                    let to = self.linear[usize::from(source[channel])];
                    let index = ((from + (to - from) * alpha) * 4096.0).round() as usize;
                    dest[channel] = self.srgb[index];
                }
            }
        };
        if [width, height] == [tw, th] {
            for (dest, source) in output.iter_mut().zip(source) {
                blend(dest, source);
            }
            return;
        }
        for (y, row) in output.chunks_exact_mut(tw).enumerate() {
            let sy = ((y * 2 + 1) * height) / (th * 2);
            let source_row = &source[sy * width..(sy + 1) * width];
            for (x, dest) in row.iter_mut().enumerate() {
                let sx = ((x * 2 + 1) * width) / (tw * 2);
                blend(dest, &source_row[sx]);
            }
        }
    }

    fn capture(&self, path: &CStr) -> Result<(), Box<dyn std::error::Error>> {
        let [width, height] = self
            .rendered_extent
            .ok_or("capture requested before a frame was rendered")?;
        let gpu_pixels;
        let pixels = if let Some(gpu) = &self.gpu {
            gpu_pixels = gpu.capture_rgba()?;
            gpu_pixels.as_slice()
        } else {
            self.rgba.as_slice()
        };
        let file = BufWriter::new(File::create(path.to_str()?)?);
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixels)?;
        writer.finish()?;
        Ok(())
    }
}

fn rgba_len(width: u32, height: u32) -> Result<usize, String> {
    (width as usize)
        .checked_mul(height as usize)
        .filter(|pixels| (1..=MAX_PIXELS).contains(pixels))
        .map(|pixels| pixels * 4)
        .ok_or_else(|| format!("invalid frame dimensions {width}x{height}"))
}

/// `None` draws every vertex.
#[cfg(feature = "3d")]
unsafe fn ranges<'a>(
    data: *const c_void,
    count: u32,
    vertices: u32,
) -> Result<Option<&'a [scene::DrawRange]>, String> {
    if data.is_null() {
        return Ok(None);
    }
    let ranges =
        unsafe { slice::from_raw_parts(data.cast::<scene::DrawRange>(), count as usize) };
    let inside = |range: &scene::DrawRange| {
        range
            .first
            .checked_add(range.count)
            .is_some_and(|end| end <= vertices)
    };
    if !ranges.iter().all(inside) {
        return Err("invalid draw range".into());
    }
    Ok(Some(ranges))
}

#[cfg(feature = "3d")]
unsafe fn world_frame(
    frame: &Frame,
    exposure_ev: f32,
    debug_view: u32,
) -> Result<WorldFrame<'_>, String> {
    let scene = &frame.scene;
    if scene.vertices.is_null() || !scene.vertex_count.is_multiple_of(3) {
        return Err("invalid 3D vertex data".into());
    }
    if scene.shadow_size > 2048 || (scene.shadow_size != 0 && !scene.shadow_size.is_power_of_two())
    {
        return Err("invalid directional shadow size".into());
    }
    let vertices = unsafe { slice::from_raw_parts(scene.vertices, scene.vertex_count as usize) };
    let count = frame.effect_count as usize;
    if count > super::MAX_EFFECTS || (count > 0 && frame.effects.is_null()) {
        return Err("invalid effect list".into());
    }
    let effects = if count == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(frame.effects.cast::<scene::Effect>(), count) }
    };
    let view_ranges = unsafe {
        ranges(
            frame.view_ranges,
            frame.view_range_count,
            scene.vertex_count,
        )?
    };
    let shadow_ranges = unsafe {
        ranges(
            frame.shadow_ranges,
            frame.shadow_range_count,
            scene.vertex_count,
        )?
    };
    let fixed = (frame.fixed_vertices > 0).then_some(scene::FixedVertices {
        key: frame.fixed_key,
        count: frame.fixed_vertices as usize,
    });
    if fixed.is_some_and(|fixed| fixed.count > vertices.len()) {
        return Err("invalid fixed vertex count".into());
    }
    let maps = if frame.surface_color.is_null() {
        None
    } else {
        let width = frame.surface_width;
        let height = frame.surface_height;
        if frame.surface_normal.is_null() || width > 2048 || height > 2048 {
            return Err("invalid surface map".into());
        }
        let len = rgba_len(width, height)?;
        Some(WorldMaps {
            width,
            height,
            key: frame.surface_key,
            color: unsafe { slice::from_raw_parts(frame.surface_color, len) },
            normal: unsafe { slice::from_raw_parts(frame.surface_normal, len) },
            aux: if frame.surface_aux.is_null() {
                None
            } else {
                Some(unsafe { slice::from_raw_parts(frame.surface_aux, len) })
            },
        })
    };
    let environment = if frame.environment.is_null() {
        None
    } else {
        let width = frame.env_width;
        let height = frame.env_height;
        if !(32..=1024).contains(&height) || !height.is_power_of_two() || width != height * 2 {
            return Err("invalid environment atlas".into());
        }
        Some(WorldEnvironment {
            width,
            height,
            key: frame.env_key,
            pixels: unsafe {
                slice::from_raw_parts(frame.environment, (width * height * 8) as usize)
            },
            intensity: frame.env_intensity,
            yaw: frame.env_yaw,
        })
    };
    Ok(WorldFrame {
        scene,
        vertices,
        maps,
        environment,
        effects,
        view_ranges,
        shadow_ranges,
        fixed,
        exposure_ev,
        debug_view,
    })
}

#[cfg(feature = "3d")]
struct WorldRenderer {
    raster: scene::ReferenceRenderer,
    maps: Option<scene::SurfaceMaps>,
    environment: Option<scene::Environment>,
    view: scene::DebugView,
    exposure_ev: f32,
}

#[cfg(feature = "3d")]
impl WorldRenderer {
    fn new(options: &RawOptions) -> Self {
        use scene::DebugView::*;
        let views = [
            Lit, Albedo, Normal, Roughness, Metallic, Uv, Depth, Shadow, Reflection, Emission,
            Occlusion,
        ];
        Self {
            raster: scene::ReferenceRenderer::default(),
            maps: None,
            environment: None,
            view: views
                .get(options.debug_view as usize)
                .copied()
                .unwrap_or_default(),
            exposure_ev: options.exposure_ev,
        }
    }

    fn render(&mut self, frame: &WorldFrame, width: u32, height: u32) -> Result<&[u8], String> {
        match &frame.maps {
            None => self.maps = None,
            Some(src)
                if !self.maps.as_ref().is_some_and(|maps| {
                    maps.key() == src.key
                        && maps.width() == src.width
                        && maps.height() == src.height
                        && maps.aux().is_some() == src.aux.is_some()
                }) =>
            {
                let color = src.color.to_vec();
                let normal = src.normal.to_vec();
                let maps = match src.aux {
                    None => scene::SurfaceMaps::new(src.width, src.height, color, normal),
                    Some(aux) => scene::SurfaceMaps::new_with_aux(
                        src.width,
                        src.height,
                        color,
                        normal,
                        aux.to_vec(),
                    ),
                };
                self.maps = Some(maps.map_err(|error| format!("invalid surface map: {error:?}"))?);
            }
            _ => {}
        }
        match &frame.environment {
            None => self.environment = None,
            Some(src)
                if !self.environment.as_ref().is_some_and(|environment| {
                    environment.key() == src.key
                        && environment.width() == src.width
                        && environment.height() == src.height
                        && environment.intensity() == src.intensity
                        && environment.yaw() == src.yaw
                }) =>
            {
                self.environment = Some(
                    scene::Environment::new(
                        src.width,
                        src.height,
                        src.pixels.to_vec(),
                        src.intensity,
                        src.yaw,
                    )
                    .map_err(|error| format!("invalid environment atlas: {error:?}"))?,
                );
            }
            _ => {}
        }
        self.raster
            .render_view(
                frame.scene,
                frame.vertices,
                width,
                height,
                scene::DebugSettings {
                    maps: self.maps.as_ref(),
                    environment: self.environment.as_ref(),
                    view: self.view,
                    exposure_ev: self.exposure_ev,
                },
            )
            .map_err(|error| format!("3D rendering failed: {error:?}"))
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_new(
    hwnd: *mut c_void,
    options: *const RawOptions,
) -> *mut c_void {
    let Some(options) = (unsafe { options.as_ref() }) else {
        return ptr::null_mut();
    };
    match unsafe { Renderer::new(hwnd, options) } {
        Ok(renderer) => Box::into_raw(Box::new(renderer)).cast(),
        Err(error) => {
            eprintln!("Windows renderer: {error}");
            ptr::null_mut()
        }
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_draw_frame(
    renderer: *mut c_void,
    frame: *const Frame,
    client_width: u32,
    client_height: u32,
    frame_index: u64,
) -> i32 {
    unsafe {
        engine_windows_renderer_draw_at_resolution(
            renderer,
            frame,
            client_width,
            client_height,
            0,
            0,
            frame_index,
        )
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_draw_at_resolution(
    renderer: *mut c_void,
    frame: *const Frame,
    client_width: u32,
    client_height: u32,
    render_width: u32,
    render_height: u32,
    frame_index: u64,
) -> i32 {
    let Some(renderer) = (unsafe { renderer.cast::<Renderer>().as_mut() }) else {
        return -1;
    };
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return -1;
    };
    match unsafe {
        renderer.draw(
            frame,
            [client_width, client_height],
            [render_width, render_height],
            frame_index,
        )
    } {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Windows renderer: {error}");
            -1
        }
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_timing(
    renderer: *mut c_void,
    samples: *mut FrameSample,
    sample_count: u32,
    stats: *mut Stats,
) {
    let Some(gpu) = (unsafe { renderer.cast::<Renderer>().as_mut() })
        .and_then(|renderer| renderer.gpu.as_mut())
    else {
        return;
    };
    // These rows have already been initialized. The C host lends the array
    // only for collection on its main thread, never to a GPU callback.
    let samples = if samples.is_null() || sample_count == 0 {
        &mut []
    } else {
        unsafe { slice::from_raw_parts_mut(samples, sample_count as usize) }
    };
    let stats = unsafe { stats.as_mut() };
    let [p95, p99] = gpu.collect_timings(samples, stats.as_ref().map(|stats| stats.frames));
    if let Some(stats) = stats {
        stats.gpu_p95_ns = p95;
        stats.gpu_p99_ns = p99;
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_capture(
    renderer: *mut c_void,
    path: *const core::ffi::c_char,
) -> i32 {
    let Some(renderer) = (unsafe { renderer.cast::<Renderer>().as_ref() }) else {
        return -1;
    };
    if path.is_null() {
        return -1;
    }
    match renderer.capture(unsafe { CStr::from_ptr(path) }) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Windows PNG capture: {error}");
            -1
        }
    }
}

#[no_mangle]
unsafe extern "C" fn engine_windows_renderer_drop(renderer: *mut c_void) {
    if !renderer.is_null() {
        // Each handle is owned by the host and dropped once before its HWND.
        drop(unsafe { Box::from_raw(renderer.cast::<Renderer>()) });
    }
}
