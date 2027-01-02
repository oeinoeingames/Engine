//! The Windows quad renderer against the CPU rasterizer, pixel by pixel.
use engine::graphics::{rgb, rgba, Canvas, DrawList, Flip, Rect, Texture};
use render_check::*;

const SIZE: [u32; 2] = [320, 240];
const BACK: [u8; 4] = [40, 60, 80, 255];
const OPAQUE: u32 = 0x200;

extern "C" {
    fn engine_draw(dst: *mut u32, width: u32, height: u32, quads: *const u8, count: usize);
}

fn picture(w: u32, h: u32, seed: u32, opaque: bool) -> Vec<u8> {
    let pixel = |i: u32| {
        let (x, y) = (i % w, i / w);
        let v = (x / 3 + y / 5 + seed).wrapping_mul(2_654_435_761);
        let [r, g, b, a] = v.to_le_bytes();
        [r, g, b, if opaque { 255 } else { a }]
    };
    (0..w * h).flat_map(pixel).collect()
}

/// Draws `f` with both renderers. `flags` are added to every command.
fn compare<'a>(name: &str, flags: u32, f: impl Fn(&mut DrawList<'_, 'a>)) {
    let mut canvas = Canvas::new(SIZE[0], SIZE[1]).unwrap();
    canvas.set_deferred(true);
    canvas.paint(|d| f(d));
    let quads = canvas.quads().unwrap();
    // `Quad` is 88 bytes with its flags at offset 80 on 64-bit targets.
    let length = size_of_val(quads);
    let mut raw = vec![0u64; length / 8];
    unsafe {
        std::ptr::copy_nonoverlapping(quads.as_ptr().cast::<u8>(), raw.as_mut_ptr().cast(), length)
    };
    for quad in raw.chunks_mut(11) {
        quad[10] |= u64::from(flags);
    }
    let mut cpu = vec![u32::from_le_bytes(BACK); (SIZE[0] * SIZE[1]) as usize];
    unsafe {
        engine_draw(
            cpu.as_mut_ptr(),
            SIZE[0],
            SIZE[1],
            raw.as_ptr().cast(),
            quads.len(),
        )
    };
    let cpu: Vec<u8> = cpu.into_iter().flat_map(u32::to_le_bytes).collect();
    let mut gpu = Gpu::new();
    let mut renderer = gpu.quad_renderer();
    // The second frame draws from images already uploaded.
    for frame in 0..2 {
        let image = unsafe {
            gpu.render_quads(
                &mut renderer,
                SIZE,
                BACK,
                std::slice::from_raw_parts(raw.as_ptr().cast(), quads.len()),
            )
        };
        image.save(name);
        let worst = image
            .rgba
            .iter()
            .zip(&cpu)
            .enumerate()
            .map(|(i, (a, b))| (a.abs_diff(*b), i / 4))
            .max()
            .unwrap();
        let (x, y) = (worst.1 as u32 % SIZE[0], worst.1 as u32 / SIZE[0]);
        assert!(
            worst.0 <= 2,
            "{name} frame {frame}: differs by {} at {x},{y}",
            worst.0
        );
    }
}

fn scaled(additive: bool, opaque: bool, flags: u32, name: &str) {
    let small = picture(16, 12, 3, opaque);
    let large = picture(600, 520, 7, opaque);
    let small = Texture::new(16, 12, &small).unwrap();
    let large = Texture::new(600, 520, &large).unwrap();
    compare(name, flags, |d| {
        if additive {
            d.additive(|d| pictures(d, small, large));
        } else {
            pictures(d, small, large);
        }
    });
}

fn pictures<'a>(d: &mut DrawList<'_, 'a>, small: Texture<'a>, large: Texture<'a>) {
    d.image(small, Rect::new(2, 2, 16, 12));
    d.image(small, Rect::new(24, 2, 48, 36));
    d.image(small, Rect::new(80, 2, 41, 29));
    d.image(small, Rect::new(128, 2, 7, 5));
    d.sprite(
        small,
        Rect::new(3, 2, 9, 8),
        Rect::new(140, 2, 31, 27),
        rgba(255, 180, 90, 200),
        Flip::X,
    );
    d.sprite(
        small,
        small.bounds(),
        Rect::new(176, 2, 39, 31),
        u32::MAX,
        Flip::Both,
    );
    d.image(large, Rect::new(2, 44, 150, 130));
    d.fill(100, 60, 120, 70, rgba(200, 40, 10, 120));
    d.image(large, Rect::new(230, -8, 101, 77));
}

#[test]
fn scaled_pictures_match_the_cpu() {
    scaled(false, false, 0, "quads-over");
    scaled(false, true, OPAQUE, "quads-opaque");
}

#[test]
fn additive_light_matches_the_cpu() {
    scaled(true, false, 0, "quads-add");
    scaled(true, true, OPAQUE, "quads-add-opaque");
}

#[test]
fn light_and_cover_keep_their_order() {
    compare("quads-order", 0, |d| {
        for i in 0..40 {
            let at = Rect::new(i * 7, i * 3, 60, 40);
            let color = rgba((i * 31) as u8, (i * 17) as u8, 200, 90 + i as u8 * 4);
            if i % 3 == 0 {
                d.additive(|d| d.rect(at, color));
            } else {
                d.rect(at, color);
            }
        }
    });
}

#[test]
fn a_full_atlas_still_draws_every_image() {
    // More 500x500 images than one 2048 atlas holds.
    let pictures: Vec<_> = (0..24).map(|i| picture(500, 500, i * 11, false)).collect();
    compare("quads-atlas", 0, |d| {
        for (i, pixels) in pictures.iter().enumerate() {
            let i = i as i32;
            let texture = Texture::new(500, 500, pixels).unwrap();
            d.image(texture, Rect::new(i % 8 * 40, i / 8 * 60, 40, 60));
        }
    });
}

#[test]
fn lines_and_shapes_match_the_cpu() {
    compare("quads-shapes", 0, |d| {
        d.fill(0, 0, 320, 240, rgb(0x203040));
        for i in 0..24 {
            let a = i as f32 * std::f32::consts::TAU / 24.0;
            let to = (70.0 + a.cos() * 60.0, 70.0 + a.sin() * 60.0);
            let color = rgba(255, i * 10, 90, 160 + i * 3);
            d.line((70.0, 70.0), to, 0.4 + f32::from(i) * 0.4, color);
        }
        d.circle((180.0, 40.0), 30.0, rgba(90, 220, 255, 200));
        d.circle((215.5, 40.25), 2.3, rgb(0xffffff));
        d.ring((260.0, 40.0), 32.0, 5.0, rgb(0xffcc00));
        d.ring((260.0, 40.0), 12.0, 0.5, rgb(0xffffff));
        d.round_rect(
            (175.0, 110.0),
            (70.0, 44.0),
            12.0,
            0.0,
            rgba(40, 200, 90, 220),
        );
        d.round_rect((265.0, 110.0), (70.0, 30.0), 6.0, 0.5, rgb(0xcc4488));
        d.round_rect_outline((175.0, 180.0), (80.0, 50.0), 16.0, 0.0, 3.0, rgb(0xffffff));
        d.round_rect_outline((265.0, 180.0), (60.0, 40.0), 0.0, -0.9, 6.5, rgb(0x66ffee));
        d.triangle(
            [(10.0, 150.0), (90.0, 165.0), (30.0, 230.0)],
            rgba(255, 255, 0, 150),
        );
        // The other winding, sharing nothing with the first.
        d.triangle(
            [(100.0, 150.0), (95.0, 232.0), (140.0, 180.0)],
            rgb(0x8888ff),
        );
        let hexagon: Vec<(f32, f32)> = (0..6)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 6.0 + 0.2;
                (120.0 + a.cos() * 34.0, 135.0 + a.sin() * 34.0)
            })
            .collect();
        d.polygon(&hexagon, rgba(255, 120, 40, 128));
        d.polyline(
            &[(5.0, 5.0), (30.0, 14.0), (12.0, 30.0), (40.0, 44.0)],
            3.0,
            rgb(0xffffff),
        );
        d.additive(|d| {
            d.circle((300.0, 220.0), 40.0, rgba(80, 80, 255, 180));
            d.line((200.0, 230.0), (319.0, 200.0), 9.0, rgba(255, 60, 60, 200));
        });
        d.clipped(Rect::new(150, 200, 40, 30), |d| {
            d.circle((170.0, 215.0), 40.0, rgba(255, 255, 255, 90));
            d.line((0.0, 0.0), (320.0, 240.0), 4.0, rgb(0x00ff00));
        });
        // Far outside and edges that cross the whole canvas.
        d.line((-5000.0, -20.0), (5000.0, 260.0), 2.0, rgb(0xff00ff));
        d.circle((-100.0, -100.0), 20.0, rgb(0xffffff));
    });
}

#[test]
fn turned_sprites_match_the_cpu() {
    for (opaque, name) in [(false, "quads-turned"), (true, "quads-turned-opaque")] {
        let small = picture(16, 12, 3, opaque);
        let large = picture(600, 520, 7, opaque);
        let small = Texture::new(16, 12, &small).unwrap();
        let large = Texture::new(600, 520, &large).unwrap();
        compare(name, 0, |d| {
            d.fill(0, 0, 320, 240, rgb(0x203040));
            let all = small.bounds();
            for i in 0..12 {
                let at = Rect::new(i % 6 * 50 + 10, i / 6 * 45 + 8, 32, 24);
                let flip = [Flip::None, Flip::X, Flip::Y, Flip::Both][i as usize % 4];
                let tint = if i < 6 {
                    u32::MAX
                } else {
                    rgba(255, 180, 90, 200)
                };
                d.sprite_rotated(small, all, at, i as f32 * 0.55, (16.0, 12.0), tint, flip);
            }
            // A part of the source, turned about a corner.
            d.sprite_rotated(
                small,
                Rect::new(3, 2, 9, 8),
                Rect::new(40, 150, 45, 40),
                0.7,
                (0.0, 0.0),
                u32::MAX,
                Flip::None,
            );
            d.sprite_rotated(
                small,
                all,
                Rect::new(90, 120, 80, 60),
                std::f32::consts::FRAC_PI_2,
                (40.0, 30.0),
                u32::MAX,
                Flip::X,
            );
            d.sprite_rotated(
                large,
                large.bounds(),
                Rect::new(190, 110, 110, 95),
                -0.35,
                (55.0, 47.0),
                u32::MAX,
                Flip::None,
            );
            d.additive(|d| {
                d.sprite_rotated(
                    small,
                    all,
                    Rect::new(100, 185, 64, 48),
                    2.4,
                    (32.0, 24.0),
                    u32::MAX,
                    Flip::None,
                );
            });
        });
    }
}
