use crate::host::Picture;
use alloc::vec::Vec;
/// Initialized game buffers only. Native pointers, allocator slack and process
/// memory outside the picture are never copied into a diagnostic capture.
pub struct FrameCapture {
    pub index: usize,
    pub sample: u64,
    pub overlay: Option<(u32, u32, Vec<u8>)>,
    #[cfg(feature = "3d")]
    pub world: Option<(scene::EngineScene, Vec<scene::EngineVertex>)>,
    #[cfg(feature = "3d")]
    pub surface: Option<scene::SurfaceMaps>,
    #[cfg(feature = "3d")]
    pub environment: Option<scene::Environment>,
}
impl FrameCapture {
    /// Conservative extra bytes for the frame copy, encoded vertex/lighting
    /// buffers and the final packed file. Does not include the original frame.
    pub fn estimated_peak(picture: &Picture<'_>) -> usize {
        let size = picture.overlay.as_ref().map_or(0, |t| t.bytes().len());
        #[cfg(feature = "3d")]
        let size = size
            .saturating_add(picture.world.map_or(0, |(_, v)| core::mem::size_of_val(v)))
            .saturating_add(
                picture
                    .surface
                    .map_or(0, scene::SurfaceMaps::resident_bytes),
            )
            .saturating_add(
                picture
                    .environment
                    .map_or(0, scene::Environment::resident_bytes),
            );
        size.saturating_mul(3).saturating_add(64 * 1024)
    }
    pub fn new(index: usize, sample: u64, picture: Picture<'_>) -> Self {
        Self {
            index,
            sample,
            overlay: picture.overlay.map(|t| {
                let (w, h) = (t.bounds().w as u32, t.bounds().h as u32);
                let mut bytes = t.bytes().to_vec();
                // A deferred canvas has only its commands until someone asks.
                if let Some(quads) = picture.quads {
                    crate::graphics::rasterize(quads, &mut bytes, w, h);
                }
                (w, h, bytes)
            }),
            #[cfg(feature = "3d")]
            world: picture.world.map(|(s, v)| {
                let mut packet = *s;
                packet.vertices = core::ptr::null();
                let end = (packet.vertex_count as usize).min(v.len());
                packet.vertex_count = end as u32;
                (packet, v[..end].to_vec())
            }),
            #[cfg(feature = "3d")]
            surface: picture.surface.cloned(),
            #[cfg(feature = "3d")]
            environment: picture.environment.cloned(),
        }
    }
}

#[cfg(feature = "3d")]
pub fn vertex(v: &scene::EngineVertex) -> [f32; 28] {
    let mut f = [0.; 28];
    f[..3].copy_from_slice(&v.position);
    f[3] = v.roughness;
    f[4..7].copy_from_slice(&v.normal);
    f[7] = v.metallic;
    f[8..11].copy_from_slice(&v.albedo);
    f[11] = v.emissive;
    f[12..15].copy_from_slice(&v.tangent);
    f[15] = v.handedness;
    f[16..18].copy_from_slice(&v.uv);
    f[18] = v.mapped;
    f[19] = v.occlusion;
    f[20..24].copy_from_slice(&v.uv_rect);
    f[24..27].copy_from_slice(&v.emission);
    f[27] = v.alpha_cutoff;
    f
}

#[cfg(feature = "frame-dump")]
mod dump {
    use super::FrameCapture;
    use crate::assets::{encode, id, Asset, Kind};
    use alloc::{vec, vec::Vec};
    use serde_json::json;
    fn texture<'a>(name: &str, width: u32, height: u32, bytes: &'a [u8]) -> Asset<'a> {
        Asset {
            id: id(name),
            kind: Kind::Texture,
            level: 0,
            width,
            height,
            bytes,
        }
    }
    impl FrameCapture {
        /// Serialize only the selected initialized buffers into a portable .ram container.
        pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
            let frame = self;
            #[cfg(feature = "3d")]
            let scene = frame.world.as_ref().map(|(s, _)| s);
            #[cfg(not(feature = "3d"))]
            let scene = serde_json::Value::Null;
            let meta=serde_json::to_vec(&json!({"version":1,"type":"relay.frame","frame":frame.index,"sample":frame.sample,
        "scene":scene,"vertex_stride":112,"vertex_layout":"28x float32 LE","textures":"RGBA8","environment":"RENV0001 RGBA16F LE"})).map_err(|_|"frame header serialization failed")?;
            let mut parts = vec![Asset::data("frame", Kind::Json, &meta)];
            if let Some((w, h, b)) = &frame.overlay {
                parts.push(texture("overlay", *w, *h, b));
            }
            #[cfg(feature = "3d")]
            let (mut vertices, env);
            #[cfg(feature = "3d")]
            {
                if let Some((_, data)) = &frame.world {
                    if !data.is_empty() {
                        vertices = Vec::with_capacity(data.len() * 112);
                        for v in data {
                            vertices
                                .extend(super::vertex(v).into_iter().flat_map(f32::to_le_bytes));
                        }
                        parts.push(Asset::data("vertices", Kind::Data, &vertices));
                    }
                }
                if let Some(maps) = &frame.surface {
                    parts.push(texture("albedo", maps.width(), maps.height(), maps.color()));
                    parts.push(texture(
                        "normal",
                        maps.width(),
                        maps.height(),
                        maps.normal(),
                    ));
                    if let Some(aux) = maps.aux() {
                        parts.push(texture("aux", maps.width(), maps.height(), aux));
                    }
                }
                if let Some(environment) = &frame.environment {
                    env = environment.encode();
                    parts.push(Asset::data("environment", Kind::Data, &env));
                }
            }
            if parts.iter().map(|p| p.bytes.len()).sum::<usize>() + 4096 >= 192 << 20 {
                return Err("frame dump exceeds 192 MiB");
            }
            encode(&mut parts).map_err(|_| "cannot encode RAM dump")
        }
    }
}
