//! Build native icon containers directly from the same original game artwork.
use anyhow::Result;
use engine::graphics::{rgb, Canvas, Rect};
use std::path::Path;

fn draw(name: &str, rhythm: bool) -> Canvas {
    if rhythm {
        return game::application_icon();
    }
    let mut canvas = Canvas::new(256, 256).unwrap();
    let bg = rgb(0x0b1431);
    canvas.clear(bg);
    canvas.paint(|d| {
        if name == "Latency Probe" {
            let color = rgb(0x62eec9);
            for x in 30..226i32 {
                let y = match x {
                    72..=98 => 125 - (x - 72) * 3,
                    99..=132 => 47 + (x - 98) * 4,
                    133..=156 => 183 - (x - 132) * 4,
                    157..=175 => 87 + (x - 156) * 2,
                    _ => 125,
                };
                d.fill(x - 6, y - 7, 13, 15, color);
            }
        } else {
            for (i, c) in [0x47d9fd, 0x81f5ba, 0xffc362, 0xff6f85]
                .into_iter()
                .enumerate()
            {
                let x = 47 + 54 * i as i32;
                let y = [134, 83, 162, 110][i];
                d.fill(x - 3, y - 45, 6, 44, rgb(c));
                for j in -24i32..=24 {
                    let dx = 24 - j.abs();
                    d.fill(x - dx, y + j, dx * 2 + 1, 1, rgb(c));
                }
                d.fill(x - 4, y - 4, 9, 9, rgb(0xf0ffff));
            }
        }
    });
    canvas
}

pub fn jpeg(root: &Path, name: &str, rhythm: bool) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .suffix(".jpg")
        .tempfile_in(root.join("target"))?;
    let icon = draw(name, rhythm);
    jpeg_encoder::Encoder::new(file.as_file_mut(), 95).encode(
        icon.texture().bytes(),
        256,
        256,
        jpeg_encoder::ColorType::Rgba,
    )?;
    Ok(file)
}

pub fn mac(path: &Path, name: &str, rhythm: bool) -> Result<()> {
    let source = draw(name, rhythm);
    let mut icon = Canvas::new(1024, 1024).unwrap();
    icon.paint(|d| d.image(source.texture(), Rect::new(80, 80, 864, 864)));
    for (index, pixel) in icon.pixels_mut().iter_mut().enumerate() {
        let dx = ((index % 1024) as i32 - 512)
            .abs()
            .saturating_sub(244)
            .max(0);
        let dy = ((index / 1024) as i32 - 512)
            .abs()
            .saturating_sub(244)
            .max(0);
        let distance = ((dx * dx + dy * dy) as f32).sqrt();
        if distance >= 188. {
            *pixel = 0;
        } else if distance >= 187. {
            *pixel = (*pixel & 0xffffff) | ((((188. - distance) * 255.) as u32) << 24);
        }
    }
    let mut bytes = b"icns\0\0\0\0".to_vec();
    let mut side = 1024;
    let mut data = icon.texture().bytes().to_vec();
    for tag in [
        b"ic10", b"ic09", b"ic08", b"ic07", b"icp6", b"icp5", b"icp4",
    ] {
        let offset = bytes.len();
        bytes.extend_from_slice(tag);
        bytes.extend_from_slice(&[0; 4]);
        let mut png = png::Encoder::new(&mut bytes, side, side);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut writer = png.write_header()?;
        writer.write_image_data(&data)?;
        writer.finish()?;
        let len = (bytes.len() - offset) as u32;
        bytes[offset + 4..offset + 8].copy_from_slice(&len.to_be_bytes());
        (side, _, data) = crate::import::mip(side, side, &data);
    }
    let size = bytes.len() as u32;
    bytes[4..8].copy_from_slice(&size.to_be_bytes());
    std::fs::write(path, bytes)?;
    Ok(())
}
