//! Original pixel art for the bundled sample. The static layers are baked once.
use engine::{
    graphics::{alpha, rgb, rgba, Canvas, DrawList},
    time::Rng,
};
use libm::{sinf, sqrtf};

pub const W: i32 = 640;
pub const H: i32 = 360;
pub const INK: u32 = rgb(0x0c0921);
pub const CREAM: u32 = rgb(0xfff4d1);
pub const TEAL: u32 = rgb(0x48f7ec);
pub const GOLD: u32 = rgb(0xffd24d);
pub const PINK: u32 = rgb(0xff596d);

fn lerp(a: u32, b: u32, t: f32) -> u32 {
    let [ar, ag, ab, _] = a.to_le_bytes();
    let [br, bg, bb, _] = b.to_le_bytes();
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0., 1.)) as u8;
    rgba(mix(ar, br), mix(ag, bg), mix(ab, bb), 255)
}
fn skyline(d: &mut DrawList<'_, '_>, rng: &mut Rng, level: i32) {
    let mut x = -5;
    let ground = 222 + level * 6;
    while x < W {
        let w = 4 + (rng.next_u32() % (9 + level * 5) as u32) as i32;
        let low = 1.0 - 0.82 * (1. - ((x - 458) as f32).abs() / 127.).max(0.);
        let h = 4 + (rng.unit() * low * (31 + level * 19) as f32) as i32;
        let y = ground - h;
        let color = [rgb(0x964363), rgb(0x482757), rgb(0x1c1940)][level as usize];
        d.fill(x, y, w, h, color);
        d.fill(x, y, 1, h, alpha(rgb(0xff9d80), 88));
        d.fill(x + 1, y - 3, w / 2, 3, color);
        if h > 28 && rng.unit() > 0.4 {
            d.fill(x + 2, y - 12, 1, 10, color);
            d.fill(x + 2, y - 13, 1, 1, PINK);
        }
        if level > 0 {
            let light = if rng.unit() > 0.6 {
                rgb(0xff9e63)
            } else {
                rgb(0x6b91c6)
            };
            for a in (2..w - 1).step_by(3) {
                for b in (3..h - 1).step_by(4) {
                    if rng.unit() > 0.64 {
                        d.fill(
                            x + a,
                            y + b,
                            2,
                            1,
                            alpha(light, (65. + rng.unit() * 155.) as u8),
                        )
                    }
                }
            }
        }
        x += w + (rng.next_u32() % 4) as i32;
    }
}
fn tower(d: &mut DrawList<'_, '_>, x: i32, y: i32, height: i32) {
    for i in 0..height {
        let w = 1 + (i * i * 13) / (height * height);
        d.fill(x - w, y + i, 2 * w + 1, 1, rgb(0x221942));
        if i % 9 == 1 && i > 23 {
            d.fill(x - w, y + i, w + 1, 1, alpha(PINK, 147));
        }
    }
    d.fill(x, y - 19, 1, 23, rgb(0x34214b));
    d.fill(x - 2, y - 10, 5, 2, rgb(0x732a5d));
    d.fill(x - 1, y - 20, 2, 2, CREAM);
    d.fill(x - 6, y + 20, 13, 3, INK);
    d.fill(x - 5, y + 23, 11, 1, GOLD);
    d.fill(x - 8, y + 26, 17, 3, INK);
    d.fill(x - 7, y + 26, 14, 1, PINK);
}
pub fn city(seed: u64) -> Canvas {
    let mut map = Canvas::scaled(W as u32, H as u32, 2).unwrap();
    let mut rng = Rng::new(seed ^ 0x7fd49a);
    map.paint(|d| {
        let stops = [
            (0, 0x0b0b32),
            (73, 0x2a1c61),
            (124, 0x753483),
            (180, 0xec5068),
            (218, 0xff9d60),
            (250, 0x402347),
            (340, 0x101432),
            (360, 0x090b20),
        ];
        for pair in stops.windows(2) {
            let [(y0, c0), (y1, c1)] = [pair[0], pair[1]];
            for y in y0..y1 {
                d.fill(
                    0,
                    y,
                    W,
                    1,
                    lerp(rgb(c0), rgb(c1), (y - y0) as f32 / (y1 - y0) as f32),
                );
            }
        }
        for _ in 0..350 {
            let x = (rng.unit() * W as f32) as i32;
            let y = (rng.unit() * 146.) as i32;
            d.fill(x, y, 1, 1, alpha(CREAM, (rng.unit() * 205.) as u8));
        }
        for (x, y) in [
            (48, 48),
            (347, 69),
            (384, 16),
            (592, 47),
            (551, 81),
            (267, 34),
            (21, 113),
        ] {
            d.fill(x - 2, y, 5, 1, alpha(CREAM, 135));
            d.fill(x, y - 2, 1, 5, alpha(CREAM, 135));
            d.fill(x, y, 1, 1, CREAM);
        }
        for radius in (86..157).rev().step_by(4) {
            for j in -radius..=radius {
                let dx = sqrtf((radius * radius - j * j) as f32) as i32;
                d.fill(459 - dx, 142 + j, dx * 2 + 1, 1, alpha(PINK, 9));
            }
        }
        for j in -83..=83 {
            let dx = sqrtf((83 * 83 - j * j) as f32) as i32;
            let t = (j + 83) as f32 / 166.;
            let c = if t < 0.4 {
                lerp(rgb(0xfff3ac), rgb(0xffb34a), t / 0.4)
            } else {
                lerp(rgb(0xffb34a), rgb(0xff3168), (t - 0.4) / 0.6)
            };
            if j < 0 || j % 11 > j / 17 {
                d.fill(459 - dx, 142 + j, dx * 2 + 1, 1, c);
            }
        }
        for i in 0..27 {
            let x = (rng.unit() * 670.) as i32 - 50;
            let y = 76 + (rng.unit() * 122.) as i32;
            let w = 32 + (rng.unit() * 85.) as i32;
            for _ in 0..6 {
                let left = x + (rng.unit() * w as f32) as i32;
                let row = y + (rng.unit() * 7.) as i32;
                d.fill(
                    left,
                    row,
                    (rng.unit() * 52.) as i32,
                    1 + (i % 3),
                    alpha(rgb(0xf4718c), 90),
                );
            }
        }
        for layer in 0..3 {
            for x in 0..W {
                let fx = x as f32;
                let edge = ((fx - 462.).abs() / 154.).min(1.);
                let wave = 13. * sinf(fx * 0.042 + layer as f32 * 3.)
                    + 7. * sinf(fx * 0.123)
                    + sinf(fx * 0.37) * 2.5;
                let top = 206 + layer * 7 - ((40. - layer as f32 * 7. + wave) * edge) as i32;
                d.fill(
                    x,
                    top,
                    1,
                    224 - top,
                    [rgb(0xba4867), rgb(0x70355c), rgb(0x4c2757)][layer as usize],
                );
            }
        }
        for i in 0..3 {
            skyline(d, &mut rng, i);
        }
        tower(d, 569, 94, 138);
        tower(d, 344, 157, 76);
        for y in 234..314 {
            let t = (y - 234) as f32 / 80.;
            d.fill(0, y, W, 1, lerp(rgb(0x72316b), rgb(0x131438), t));
            for _ in 0..17 {
                let x = (rng.unit() * W as f32) as i32;
                d.fill(
                    x,
                    y,
                    3 + (rng.unit() * 21.) as i32,
                    1,
                    alpha(rgb(0xbc548c), 67),
                );
            }
            for _ in 0..3 {
                let x = 458 + ((rng.unit() - 0.5) * (168. - 94. * t)) as i32;
                d.fill(
                    x,
                    y,
                    3 + (rng.unit() * 38.) as i32,
                    1,
                    alpha(lerp(GOLD, PINK, t), (rng.unit() * 199.) as u8),
                );
            }
        }
        // Left-side towers in the foreground frame the distant sunset.
        for i in 0..14 {
            let x = i * 21 - 6;
            let y = 136 + (rng.unit() * 57.) as i32 + i * 5;
            d.fill(x, y, 24, 298 - y, rgb(0x14112d));
            d.fill(x + 18, y, 3, 298 - y, rgb(0x311644));
            for j in 0..7 {
                d.fill(x + 2, y + 6 + j * 7, 8, 1, alpha(TEAL, 75));
            }
        }
        d.fill(0, 297, W, 63, INK);
        for x in (0..W).step_by(42) {
            d.fill(x, 266, 3, 32, INK);
            d.fill(x + 2, 266, 1, 32, rgb(0x412348));
            d.fill(x, 266, 3, 2, rgb(0xfc6a6a));
        }
        d.fill(0, 269, W, 3, INK);
        d.fill(0, 284, W, 2, INK);
        d.fill(0, 297, W, 2, rgb(0xe2696e));
        d.fill(0, 301, W, 2, rgb(0x392147));
        d.fill(0, 315, W, 1, rgb(0x282049));
        d.fill(0, 329, W, 1, rgb(0x282049));
        for x in (0..W).step_by(63) {
            d.fill(x, 319, 39, 3, rgb(0x594060));
        }
        for x in 0..300 {
            let a = (130. * (1. - x as f32 / 300.)) as u8;
            d.fill(x, 0, 1, H, alpha(INK, a));
        }
    });
    map
}

// A tiny original courier coupe. Reused as a texture by the menu and the HUD.
pub fn coupe() -> Canvas {
    let mut image = Canvas::new(67, 23).unwrap();
    image.paint(|d| {
        d.fill(4, 16, 59, 4, INK);
        d.fill(0, 7, 13, 2, INK);
        d.fill(4, 7, 3, 6, INK);
        for row in 0..9 {
            d.fill(18 - row, 2 + row, 18 + row * 3, 1, INK);
            if row >= 2 {
                d.fill(21 - row, 2 + row, 13 + row * 3, 1, rgb(0x48a7be));
            }
        }
        d.fill(16, 3, 21, 1, PINK);
        d.fill(25, 5, 2, 6, INK);
        d.fill(5, 10, 51, 8, PINK);
        d.fill(1, 12, 62, 6, rgb(0xc2315e));
        d.fill(7, 10, 44, 2, rgb(0xff9079));
        d.fill(1, 13, 64, 2, rgb(0xff5c63));
        d.fill(2, 17, 64, 2, INK);
        d.fill(26, 16, 15, 1, TEAL);
        d.fill(0, 13, 7, 2, GOLD);
        d.fill(56, 12, 8, 2, CREAM);
        for x in [14, 51] {
            d.fill(x - 5, 15, 11, 6, INK);
            d.fill(x - 3, 13, 7, 10, INK);
            d.fill(x - 2, 16, 5, 5, rgb(0x805181));
            d.fill(x - 1, 17, 3, 3, GOLD);
        }
    });
    image
}

#[cfg(feature = "std")]
pub fn application_icon() -> Canvas {
    use engine::graphics::{Flip, Rect, WHITE};
    let city = city(42);
    let car = coupe();
    let mut icon = Canvas::new(256, 256).unwrap();
    icon.paint(|d| {
        d.sprite(
            city.texture(),
            Rect::new(286, 0, 352, 352),
            Rect::new(0, 0, 256, 256),
            WHITE,
            Flip::None,
        );
        for i in 0..6 {
            d.fill(
                0,
                195 + i * 4,
                45 + i * 4,
                2,
                if i % 2 == 0 { PINK } else { GOLD },
            );
        }
        d.image(car.texture(), Rect::new(28, 153, 207, 71));
        d.fill(0, 229, 256, 27, INK);
        d.fill(0, 229, 256, 3, rgb(0x794770));
        d.fill(65, 237, 51, 2, CREAM);
        d.fill(205, 237, 51, 2, CREAM);
    });
    icon
}
