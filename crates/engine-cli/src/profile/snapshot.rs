//! Named initialized buffers in the existing indexed asset container. No raw
//! process pointers, uninitialized struct padding, user saves or network data.
#[cfg(feature = "3d")]
use crate::display;
use crate::{import, parent};
#[cfg(feature = "3d")]
use anyhow::bail;
use anyhow::{ensure, Context, Result};
use clap::{Args, Subcommand};
use engine::{
    assets::{id, Kind, Pack},
    diagnostics::FrameCapture,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

const NAMES: [&str; 7] = [
    "frame",
    "overlay",
    "vertices",
    "albedo",
    "normal",
    "aux",
    "environment",
];
const MAX_DUMP: usize = 192 << 20;
#[derive(Args)]
pub(crate) struct Arguments {
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// List initialized frame buffers with byte offsets, sizes and content fingerprints.
    Inspect { input: PathBuf },
    /// Count changed bytes and 4 KiB pages of each named buffer.
    Diff { before: PathBuf, after: PathBuf },
    /// Re-render the selected frame with a different debug view.
    Render {
        input: PathBuf,
        #[arg(long)]
        capture: PathBuf,
        #[arg(long)]
        hide_ui: bool,
        #[arg(long, default_value = "lit")]
        view: String,
        #[arg(long, allow_hyphen_values = true, default_value_t = 0.)]
        exposure_ev: f32,
        #[arg(long, default_value_t = 640)]
        width: u32,
    },
    /// Inspect one pixel before tone mapping and before UI composition.
    Pixel {
        input: PathBuf,
        x: u32,
        y: u32,
        #[arg(long, allow_hyphen_values = true, default_value_t = 0.)]
        exposure_ev: f32,
        #[arg(long, default_value_t = 640)]
        width: u32,
    },
}
fn get(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        fs::metadata(path)?.len() <= MAX_DUMP as u64,
        "frame dump exceeds 192 MiB"
    );
    Ok(fs::read(path)?)
}
fn validated(bytes: &[u8]) -> Result<Pack<'_>> {
    let pack = Pack::open(bytes).map_err(|e| anyhow::anyhow!("invalid dump ({e:?})"))?;
    let (e, header) = pack.get("frame", 0).context("missing dump header")?;
    ensure!(
        e.kind == Kind::Json && e.size < 65536,
        "invalid frame header"
    );
    let meta: Value = serde_json::from_slice(header)?;
    ensure!(
        meta["version"] == 1 && meta["type"] == "relay.frame",
        "unsupported frame dump"
    );
    ensure!(
        pack.directory()
            .entries()
            .iter()
            .all(|e| e.level == 0 && NAMES.iter().any(|s| e.id == id(s))),
        "unrecognized frame buffer"
    );
    Ok(pack)
}
#[cfg(feature = "3d")]
use engine::diagnostics::vertex;
#[cfg(feature = "3d")]
fn decode_vertex(bytes: &[u8; 112]) -> Result<engine::scene::EngineVertex> {
    let f: [f32; 28] =
        std::array::from_fn(|i| f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap()));
    ensure!(f.iter().all(|x| x.is_finite()), "nonfinite frame vertex");
    Ok(engine::scene::EngineVertex {
        position: f[..3].try_into()?,
        roughness: f[3],
        normal: f[4..7].try_into()?,
        metallic: f[7],
        albedo: f[8..11].try_into()?,
        emissive: f[11],
        tangent: f[12..15].try_into()?,
        handedness: f[15],
        uv: f[16..18].try_into()?,
        mapped: f[18],
        occlusion: f[19],
        uv_rect: f[20..24].try_into()?,
        emission: f[24..27].try_into()?,
        alpha_cutoff: f[27],
    })
}
pub(super) fn write(path: &Path, frame: &FrameCapture) -> Result<Value> {
    let bytes = frame.encode().map_err(anyhow::Error::msg)?;
    engine::storage::replace_file(path, &bytes)?;
    inspect(&bytes)
}
pub(super) fn describe(path: &Path) -> Result<Value> {
    inspect(&get(path)?)
}
fn inspect(bytes: &[u8]) -> Result<Value> {
    let pack = validated(bytes)?;
    let meta: Value = serde_json::from_slice(pack.get("frame", 0).unwrap().1)?;
    let regions=NAMES.iter().filter_map(|name|pack.get(name,0).map(|(e,_)|json!({
        "name":name,"offset":e.offset,"bytes":e.size,"width":e.width,"height":e.height,"fingerprint":format!("{:016x}",e.checksum)
    }))).collect::<Vec<_>>();
    Ok(
        json!({"passed":true,"fingerprint":format!("{:016x}", engine::assets::fingerprint(bytes)),"header":meta,"bytes":bytes.len(),"regions":regions}),
    )
}
pub(crate) fn read(path: &Path) -> Result<FrameCapture> {
    decode(&get(path)?)
}
pub(crate) fn decode(bytes: &[u8]) -> Result<FrameCapture> {
    ensure!(bytes.len() <= MAX_DUMP, "frame dump exceeds 192 MiB");
    let pack = validated(bytes)?;
    let meta: Value = serde_json::from_slice(pack.get("frame", 0).unwrap().1)?;
    let index = meta["frame"].as_u64().context("missing frame index")? as usize;
    let sample = meta["sample"].as_u64().context("missing sample")?;
    let map = |name: &str| -> Result<_> {
        let Some((e, bytes)) = pack.get(name, 0) else {
            return Ok(None);
        };
        ensure!(
            e.kind == Kind::Texture && e.width <= 4096 && e.height <= 4096,
            "invalid {name} texture"
        );
        Ok(Some((e.width, e.height, bytes.to_vec())))
    };
    let overlay = map("overlay")?;
    #[cfg(not(feature = "3d"))]
    ensure!(meta["scene"].is_null(), "3D dump needs the 3d feature");
    #[cfg(feature = "3d")]
    let world = if !meta["scene"].is_null() {
        use engine::scene::EngineScene;
        let s: EngineScene = serde_json::from_value(meta["scene"].clone())?;
        let data = pack.get("vertices", 0).map_or(&[][..], |(_, b)| b);
        ensure!(
            s.vertex_count.is_multiple_of(3)
                && s.vertex_count <= 1_000_000
                && s.shadow_size <= 2048
                && s.vertex_count as usize * 112 == data.len(),
            "invalid frame dimensions"
        );
        let vertices = data
            .as_chunks::<112>()
            .0
            .iter()
            .map(decode_vertex)
            .collect::<Result<Vec<_>>>()?;
        Some((s, vertices))
    } else {
        None
    };
    #[cfg(feature = "3d")]
    let surface = match (map("albedo")?, map("normal")?, map("aux")?) {
        (None, None, None) => None,
        (Some((w, h, c)), Some((nw, nh, n)), a) if w == nw && h == nh => {
            use engine::scene::SurfaceMaps;
            let m = match a {
                Some((aw, ah, a)) if aw == w && ah == h => SurfaceMaps::new_with_aux(w, h, c, n, a),
                None => SurfaceMaps::new(w, h, c, n),
                _ => bail!("invalid auxiliary map in dump"),
            };
            Some(m.map_err(|_| anyhow::anyhow!("invalid surface texture in dump"))?)
        }
        _ => bail!("incomplete material maps in dump"),
    };
    #[cfg(feature = "3d")]
    let environment = pack
        .get("environment", 0)
        .map(|(_, b)| {
            engine::scene::Environment::decode(b)
                .map_err(|_| anyhow::anyhow!("invalid environment in dump"))
        })
        .transpose()?;
    Ok(FrameCapture {
        index,
        sample,
        overlay,
        #[cfg(feature = "3d")]
        world,
        #[cfg(feature = "3d")]
        surface,
        #[cfg(feature = "3d")]
        environment,
    })
}
fn diff(before: &[u8], after: &[u8]) -> Result<Value> {
    let a = validated(before)?;
    let b = validated(after)?;
    let mut changes = vec![];
    for name in NAMES {
        let x = a.get(name, 0).map_or(&[][..], |(_, v)| v);
        let y = b.get(name, 0).map_or(&[][..], |(_, v)| v);
        if x.is_empty() && y.is_empty() {
            continue;
        }
        let mut pages = 0;
        let mut changed = 0;
        for offset in (0..x.len().max(y.len())).step_by(4096) {
            let ta = &x[offset.min(x.len())..(offset + 4096).min(x.len())];
            let tb = &y[offset.min(y.len())..(offset + 4096).min(y.len())];
            if ta != tb {
                pages += 1;
                changed +=
                    ta.len().abs_diff(tb.len()) + ta.iter().zip(tb).filter(|(u, v)| u != v).count();
            }
        }
        changes.push(
            json!({"name":name,"before":x.len(),"after":y.len(),"delta":y.len()as i64-x.len()as i64,
            "changed_bytes":changed,"changed_pages":pages}),
        );
    }
    Ok(json!({"passed":true,"page_size":4096,"changes":changes}))
}
#[cfg(feature = "3d")]
pub(super) fn render<'a>(
    frame: &FrameCapture,
    reference: &'a mut engine::scene::ReferenceRenderer,
    view: engine::scene::DebugView,
    w: u32,
    h: u32,
    ev: f32,
) -> Result<&'a [u8]> {
    let (scene, vertices) = frame.world.as_ref().context("capture has no 3D world")?;
    let settings = engine::scene::DebugSettings {
        view,
        maps: frame.surface.as_ref(),
        environment: frame.environment.as_ref(),
        exposure_ev: ev,
    };
    reference
        .render_debug(scene, vertices, w, h, settings)
        .map_err(|e| anyhow::anyhow!("reference render failed ({e:?})"))
}
#[cfg(feature = "3d")]
pub(crate) fn combine(bg: &mut [u8], w: u32, h: u32, overlay: (u32, u32, &[u8])) {
    let (ow, oh, rgba) = overlay;
    // Average premultiplied coverage so a 720p glyph survives a 360p capture.
    // Upscaling selects a single texel on each enlarged axis.
    for (index, pixel) in bg.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (index as u32 % w, index as u32 / w);
        let (x0, y0) = (x * ow / w, y * oh / h);
        let x1 = ((x + 1) * ow / w).max(x0 + 1);
        let y1 = ((y + 1) * oh / h).max(y0 + 1);
        let total = u64::from((x1 - x0) * (y1 - y0)) * 255;
        let mut alpha = 0;
        let mut rgb = [0u64; 3];
        for row in y0..y1 {
            for col in x0..x1 {
                let src = ((col + row * ow) * 4) as usize;
                let a = u64::from(rgba[src + 3]);
                alpha += a;
                for c in 0..3 {
                    rgb[c] += u64::from(rgba[src + c]) * a;
                }
            }
        }
        for c in 0..3 {
            pixel[c] = ((rgb[c] + u64::from(pixel[c]) * (total - alpha) + total / 2) / total) as u8;
        }
        pixel[3] = 255;
    }
}
#[cfg(all(test, feature = "3d"))]
#[test]
fn overlay_downsampling_preserves_coverage() {
    let mut bg = [0, 0, 255, 255];
    let rgba = [255, 0, 0, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0];
    combine(&mut bg, 1, 1, (2, 2, &rgba));
    assert_eq!(bg, [64, 0, 191, 255]);
}
pub(crate) fn run(args: Arguments) -> Result<Value> {
    match args.action {
        Action::Inspect { input } => inspect(&get(&input)?),
        Action::Diff { before, after } => diff(&get(&before)?, &get(&after)?),
        Action::Pixel {
            input,
            x,
            y,
            width,
            exposure_ev,
        } => {
            ensure!(
                (64..=2048).contains(&width) && (-16.0..=16.0).contains(&exposure_ev),
                "invalid render size or EV"
            );
            let f = read(&input)?;
            #[cfg(feature = "3d")]
            if let Some((scene, vertices)) = &f.world {
                let height = width * 9 / 16;
                ensure!(x < width && y < height, "outside reference surface");
                let mut r = engine::scene::ReferenceRenderer::default();
                let hit = r
                    .probe(
                        scene,
                        vertices,
                        [width, height],
                        [x, y],
                        engine::scene::DebugSettings {
                            maps: f.surface.as_ref(),
                            environment: f.environment.as_ref(),
                            exposure_ev,
                            ..Default::default()
                        },
                    )
                    .map_err(|e| anyhow::anyhow!("pixel inspection failed ({e:?})"))?;
                let surface = hit.surface.map(|s| json!({
                    "position":s.position, "normal":s.normal, "uv":s.uv, "albedo":s.albedo,
                    "roughness":s.roughness, "metallic":s.metallic,
                    "ambient_visibility":s.ambient_visibility, "light_visibility":s.light_visibility,
                    "reflection":s.reflection, "emission":s.emission
                }));
                let triangle = hit.triangle as usize;
                let verts = if triangle == 0 {
                    vec![]
                } else {
                    vertices[3 * triangle - 3..3 * triangle]
                        .iter()
                        .map(vertex)
                        .collect()
                };
                return Ok(
                    json!({"passed":true,"frame":f.index,"width":width,"height":height,"x":x,"y":y,
                    "rgba":hit.rgba,"depth":hit.depth,"triangle":triangle,"overdraw":hit.overdraw,
                    "linear":hit.linear,"exposure_ev":exposure_ev,"surface":surface,"vertices":verts}),
                );
            }
            let (w, h, pixels) = f.overlay.context("missing overlay")?;
            ensure!(x < w && y < h, "outside overlay");
            let offset = ((y * w + x) * 4) as usize;
            Ok(
                json!({"passed":true,"frame":f.index,"width":w,"height":h,"x":x,"y":y,"rgba":pixels[offset..offset+4]}),
            )
        }
        Action::Render {
            input,
            capture,
            hide_ui,
            view,
            exposure_ev,
            width,
        } => {
            ensure!(
                (64..=2048).contains(&width) && (-16.0..=16.0).contains(&exposure_ev),
                "invalid render size or EV"
            );
            let f = read(&input)?;
            parent(&capture)?;
            #[cfg(feature = "3d")]
            if f.world.is_some() {
                let mode = display::views()
                    .into_iter()
                    .find(|(name, _)| *name == view)
                    .context("unknown debug view")?
                    .1;
                let h = width * 9 / 16;
                let mut r = engine::scene::ReferenceRenderer::default();
                let mut pixels = render(&f, &mut r, mode, width, h, exposure_ev)?.to_vec();
                if let Some(layer) = f.overlay.as_ref().filter(|_| !hide_ui && view == "lit") {
                    combine(&mut pixels, width, h, (layer.0, layer.1, &layer.2));
                }
                import::write_png(&capture, width, h, &pixels)?;
                return Ok(json!({"passed":true,"frame":f.index,"view":view,"capture":capture}));
            }
            ensure!(
                !hide_ui && view == "lit",
                "2D dumps only contain the overlay"
            );
            let (w, h, pixels) = f.overlay.context("missing overlay")?;
            import::write_png(&capture, w, h, &pixels)?;
            Ok(json!({"passed":true,"frame":f.index,"view":view,"capture":capture}))
        }
    }
}
