//! An original travel poster built at a fixed cost. The panel scales this texture
//! independently of the controls, which always draw at the display density.
use engine::graphics::{rgb, Canvas};
use libm::{sinf, sqrtf};

const W: usize = 1280;
const H: usize = 480;
const HORIZON: usize = 336;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let weight = (256. * t.clamp(0., 1.)) as u32;
    let lane = |mask| (((a & mask) * (256 - weight) + (b & mask) * weight) >> 8) & mask;
    lane(0xff00ff) | lane(0xff00)
}

fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    (*seed >> 8) as f32 / 16777216.
}

pub fn paint([night, clouds, forest, ripples]: [bool; 4]) -> Canvas {
    let mut image = Canvas::new(W as u32, H as u32).unwrap();
    let pixels = image.pixels_mut();
    let (sky, glow, sun, peaks, water) = if night {
        (
            0x102341,
            0x55a4bc,
            0xe1f7fb,
            [0x416895, 0x2d507e, 0x1b3555, 0x0b1f35],
            0x15385a,
        )
    } else {
        (
            0x485879,
            0xffb572,
            0xffefb1,
            [0xc67462, 0x884f63, 0x513c58, 0x202c43],
            0x345274,
        )
    };
    let mut seed = 95;
    for x in 0..W {
        let dx = x as f32 - 892.;
        let disc = if dx.abs() > 70. {
            -1.
        } else {
            sqrtf(70. * 70. - dx * dx)
        };
        let fade = (1. - (dx / 645.).abs()).max(0.);
        for y in 0..HORIZON {
            let dy = (y as f32 - 164.).abs();
            let sky_color = mix(sky, glow, (0.08 + y as f32 / 345.) * (0.56 + fade * 0.9));
            let mut c = mix(sky_color, sun, ((disc - dy) * 1.2 + 0.5).max(0.));
            if night && random(&mut seed) < 0.0013 {
                c = 0xd5e5eb;
            }
            pixels[y * W + x] = c;
        }
    }
    seed = 14;
    if clouds {
        for (x, y) in [(598, 108), (1006, 139), (1110, 91), (752, 170), (563, 75)] {
            for _ in 0..25 {
                let start = x + (random(&mut seed) * 120.) as usize;
                let row = y + (random(&mut seed) * 16.) as usize;
                let len = (random(&mut seed) * 100.) as usize;
                for p in &mut pixels[row * W + start..row * W + start + len.min(W - start)] {
                    *p = mix(*p, sun, 0.27);
                }
            }
        }
    }
    for (i, color) in peaks.into_iter().enumerate() {
        seed = 100 + i as u32;
        let mut trees = 50 + i as u32;
        let mut noise = 0.;
        for x in 0..W {
            let f = x as f32;
            noise = noise * 0.93 + (random(&mut seed) - 0.5) * 4.;
            let h = match i {
                0 => {
                    223. + 44. * sinf(f * 0.018 - 1.2) + 11. * sinf(f * 0.041)
                        - (f - 780.).abs() * 0.08
                }
                1 => 282. + 28. * sinf(f * 0.019) - (f - 784.).abs() * 0.28,
                2 => 307. + 21. * sinf(f * 0.016) - (f - 689.).abs() * 0.19,
                _ => 366. + 16. * sinf(f * 0.021) - (f - 690.).abs() * 0.18,
            };
            let top = (h + noise).max(0.) as usize;
            for y in top..HORIZON {
                pixels[y * W + x] = mix(color, glow, (y - top) as f32 * 0.0007);
            }
            if forest && i >= 2 && x > 26 && x < W - 26 && x % 6 == 0 && top < HORIZON {
                let size = (random(&mut trees) * if i == 2 { 34. } else { 94. }) as usize + 10;
                let tree_color = mix(color, 0x0d2032, random(&mut trees) * 0.28);
                for n in 0..size {
                    let y = (top + n + 7).saturating_sub(size);
                    if y >= HORIZON {
                        continue;
                    }
                    let r = n * (7 + n % 13) / 120;
                    pixels[y * W + x - r..=y * W + x + r].fill(tree_color);
                }
            }
        }
    }
    seed = 612;
    for y in HORIZON..H {
        let depth = y - HORIZON;
        let shift = if ripples {
            (random(&mut seed) - 0.5) * (8. + depth as f32 * 0.45)
        } else {
            0.
        };
        let shine = if ripples {
            random(&mut seed) * 0.16
        } else {
            0.
        };
        for x in 0..W {
            let src = (x as f32 + shift).clamp(0., (W - 1) as f32) as usize;
            let reflected = pixels[(HORIZON - depth - 1) * W + src];
            let c = mix(reflected, water, 0.32 + depth as f32 * 0.003);
            let highlight = 1. - (src as f32 - 892.).abs() / (28. + shift.abs());
            pixels[y * W + x] = mix(c, sun, shine + (highlight * 0.62).max(0.));
        }
    }
    for (idx, c) in pixels.iter_mut().enumerate() {
        let x = (idx % W) as f32;
        *c = rgb(mix(*c, 0x0a1826, (0.66 - x * 0.0011).max(0.)));
    }
    image
}
