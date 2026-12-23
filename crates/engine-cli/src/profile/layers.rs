use anyhow::Result;
use base64::{engine::general_purpose::STANDARD, Engine};
use engine::diagnostics::FrameCapture;
use serde_json::{json, Value};
use std::{fs, path::Path};

fn png(dir: &Path, name: &str, w: u32, h: u32, pixels: &[u8]) -> Result<String> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixels)?;
        writer.finish()?;
    }
    fs::write(dir.join(format!("{name}.png")), &bytes)?;
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(&bytes)))
}
pub fn build(dir: &Path, frame: &FrameCapture, _ev: f32) -> Result<Value> {
    let dir = dir.join("graphics");
    fs::create_dir_all(&dir)?;
    let mut set = json!({"index":frame.index,"sample":frame.sample,"layers":{},"textures":{},"width":640,"height":360,"world":false});
    if let Some((w, h, pixels)) = &frame.overlay {
        set["layers"]["overlay"] = png(&dir, "overlay", *w, *h, pixels)?.into();
        set["width"] = (*w).into();
        set["height"] = (*h).into();
    }
    #[cfg(feature = "3d")]
    if let Some((scene, vertices)) = &frame.world {
        use engine::scene::{DebugSettings, ReferenceRenderer};
        let (w, h) = (640, 360);
        set["world"] = true.into();
        set["width"] = w.into();
        set["height"] = h.into();
        let mut reference = ReferenceRenderer::default();
        reference
            .inspect(
                scene,
                vertices,
                w,
                h,
                DebugSettings {
                    maps: frame.surface.as_ref(),
                    environment: frame.environment.as_ref(),
                    exposure_ev: _ev,
                    ..Default::default()
                },
            )
            .map_err(|e| anyhow::anyhow!("inspection failed ({e:?})"))?;
        for (name, view) in crate::display::views() {
            set["layers"][name] = png(&dir, name, w, h, reference.layer(view).unwrap())?.into();
        }
        let packed = |x: u32| {
            let [r, g, b, _] = x.to_le_bytes();
            [r, g, b, 255]
        };
        let indices: Vec<u8> = reference
            .triangle_ids()
            .iter()
            .flat_map(|&id| packed(id))
            .collect();
        let depth: Vec<u8> = reference
            .depths()
            .iter()
            .flat_map(|&z| packed((z.clamp(0., 1.) * 16777215.).round() as u32))
            .collect();
        let coverage: Vec<u8> = reference
            .overdraw()
            .iter()
            .flat_map(|&v| packed(v))
            .collect();
        set["idMap"] = png(&dir, "id-u24", w, h, &indices)?.into();
        set["depthMap"] = png(&dir, "depth-u24", w, h, &depth)?.into();
        set["coverageMap"] = png(&dir, "coverage-u24", w, h, &coverage)?.into();
        let seen: std::collections::BTreeSet<_> = reference
            .triangle_ids()
            .iter()
            .filter(|&&v| v != 0)
            .collect();
        set["triangles"] = (vertices.len() / 3).into();
        set["visible"] = seen.len().into();
        set["peakOverdraw"] = reference
            .overdraw()
            .iter()
            .copied()
            .max()
            .unwrap_or(0)
            .into();
        let fragments = reference.overdraw().iter().map(|&v| v as u64).sum::<u64>();
        let filled = reference.triangle_ids().iter().filter(|&&v| v != 0).count();
        set["fragments"] = fragments.into();
        set["overdraw"] = (fragments as f64 / filled.max(1) as f64).into();
        let peak = reference
            .linear_radiance()
            .iter()
            .flatten()
            .copied()
            .fold(0., f32::max);
        set["peakRadiance"] = peak.into();
        if scene.shadow_size > 0 {
            let n = scene.shadow_size;
            let gray: Vec<u8> = reference
                .shadow_depths()
                .iter()
                .flat_map(|v| {
                    let c = (v * 255.) as u8;
                    [c, c, c, 255]
                })
                .collect();
            texture(&mut set, &dir, "shadow-map", n, n, &gray)?;
        }
        if let Some(maps) = frame.surface.as_ref() {
            for (name, bytes) in [
                ("base-color", Some(maps.color())),
                ("normal-map", Some(maps.normal())),
                ("emission-map", maps.aux()),
            ] {
                if let Some(bytes) = bytes {
                    texture(&mut set, &dir, name, maps.width(), maps.height(), bytes)?;
                }
            }
        }
        if let Some(env) = &frame.environment {
            let (w, h) = (env.width(), env.height());
            let mut preview = Vec::with_capacity((w * h * 4) as usize);
            for pixel in env.pixels()[..(w * h * 4) as usize].as_chunks::<4>().0 {
                for &value in &pixel[..3] {
                    let c = half::f16::from_bits(value).to_f32().max(0.) * env.intensity();
                    preview.push(((c / (1. + c)).powf(1. / 2.2) * 255.).round() as u8);
                }
                preview.push(255);
            }
            texture(&mut set, &dir, "environment", w, h, &preview)?;
        }
    }
    Ok(set)
}
#[cfg(feature = "3d")]
fn texture(set: &mut Value, dir: &Path, name: &str, w: u32, h: u32, data: &[u8]) -> Result<()> {
    let scale = w.max(h).div_ceil(768).max(1);
    let (pw, ph) = (w.div_ceil(scale), h.div_ceil(scale));
    let mut pixels = Vec::with_capacity((pw * ph * 4) as usize);
    for y in 0..ph {
        for x in 0..pw {
            let i = ((y * w + x) * scale * 4) as usize;
            pixels.extend(&data[i..i + 3]);
            pixels.push(255);
        }
    }
    set["textures"][name] = json!({"width":w,"height":h,"src":png(dir,name,pw,ph,&pixels)?});
    Ok(())
}
