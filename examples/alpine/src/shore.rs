use super::*;
struct Seed(u32);
impl Seed {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 16777216.
    }
}
fn shore(d: f32) -> f32 {
    3.3 - (14. - d).clamp(0., 6.) * 0.62 + 0.46 * d + 0.75 * sinf(d * 0.48) + 0.38 * sinf(d * 1.1)
        - 0.45 * (d - 25.).max(0.)
}
fn ground(x: f32, d: f32) -> f32 {
    let slope = x.abs() - shore(d);
    let back = (d - 36.) * 0.32;
    let n =
        sinf(d * 0.73 + x * 0.5) * 0.48 + cosf(x * 1.54 - d) * 0.17 + 0.09 * sinf(x * 3. + d * 2.);
    let edge = slope.max(back);
    edge * 0.32
        + edge.max(0.) * (0.135 + 0.11 * sinf(d * 0.28 + x * 0.11))
        + n * (0.5 + 0.092 * edge.max(0.))
}
fn haze(d: f32) -> [f32; 3] {
    let fog = (d - 8.).max(0.) * 0.00148;
    [fog * 0.74, fog * 0.94, fog * 1.36]
}
fn pine(v: &mut Vec<Vertex>, x: f32, y: f32, d: f32, h: f32, id: usize, light: f32) {
    quad(
        v,
        [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(u, t)| Vertex {
            uv: [u, t],
            uv_rect: [
                (id as f32 * 512. + 0.5) / 2048.,
                1024.5 / 2048.,
                511. / 2048.,
                1023. / 2048.,
            ],
            mapped: 3.,
            alpha_cutoff: 0.45,
            emission: haze(d),
            ..vertex(
                x + (u - 0.5) * h * 0.5,
                y + h * (1. - t),
                d,
                [light * (0.68 + 0.66 * (1. - u) + 0.42 * (1. - t)); 3],
            )
        }),
    );
}
fn rock(v: &mut Vec<Vertex>, rng: &mut Seed, x: f32, y: f32, d: f32, r: f32) {
    let brightness = if x > 0. { 0.07 } else { 0.23 } * (0.5 + rng.next());
    let mut ring = [Vertex::default(); 7];
    for j in 0..3 {
        let old = ring;
        for (i, p) in ring.iter_mut().enumerate() {
            let a = i as f32 * 0.8976;
            let radius = r * [0.9, 1., 0.58][j] * (0.8 + rng.next() * 0.34);
            let c =
                brightness * (0.13 + j as f32 * 0.29 + 0.24 * cosf(a)) * (0.6 + 0.55 * rng.next());
            *p = Vertex {
                emission: haze(d),
                mapped: 2.,
                uv: [i as f32 * 0.14, j as f32 * 0.3],
                uv_rect: STONE,
                ..vertex(
                    x + cosf(a) * radius,
                    y + r * (j as f32 * 0.49 - 0.39 + rng.next() * 0.22),
                    d + sinf(a) * radius,
                    [c, c * 0.95, c * 0.84],
                )
            };
        }
        for i in 0..7 {
            let k = (i + 1) % 7;
            if j > 0 {
                quad(v, [ring[i], ring[k], old[k], old[i]]);
            }
            if j == 2 && i > 0 && i < 6 {
                v.extend_from_slice(&[ring[0], ring[i], ring[k]]);
            }
        }
    }
}
pub fn build(v: &mut Vec<Vertex>) {
    let mut rng = Seed(675);
    for side in [-1., 1.] {
        let mut row = [Vertex::default(); 76];
        for j in 0..=108 {
            let d = 6. + j as f32 * 0.54;
            let mut left = Vertex::default();
            for i in 0..=75 {
                let x = side * i as f32 * (0.1 + d * 0.013);
                let y = ground(x, d);
                let k = (0.5 + rng.next() * 0.6)
                    * (0.21
                        + 0.79 * (0.5 - x * 0.085 + 0.25 * sinf(d * 0.5 + x * 0.7)).clamp(0., 1.))
                    * (1. - (y * 0.12).clamp(0., 0.76));
                let p = Vertex {
                    emission: haze(d),
                    mapped: 2.,
                    uv: [x * 0.18, d * 0.2],
                    uv_rect: STONE,
                    ..vertex(x, y, d, [0.54 * k, 0.43 * k, 0.215 * k])
                };
                let prev = row[i];
                if j > 0 && i > 0 && y > -2. {
                    quad(v, [left, prev, p, row[i - 1]]);
                }
                left = prev;
                row[i] = p;
            }
        }
        for _ in 0..6400 {
            let d = 12. + rng.next() * 46.;
            let x = side * rng.next() * d;
            let y = ground(x, d);
            if y < 0.35
                || y > 4. + d * 0.17 + 2. * cosf(x * 0.3)
                || (side < 0. && sinf(x * 0.52 + d * 0.3) > 0.56)
            {
                continue;
            }
            let h = 0.7 + rng.next() * 2.2;
            pine(
                v,
                x,
                y - 0.33,
                d,
                h,
                (rng.next() * 3.) as usize,
                (0.41 + rng.next() * 1.67) * if side > 0. { 0.54 } else { 1. },
            );
        }
        for _ in 0..180 {
            let d = 7.5 + rng.next() * 28.;
            let x = side * (shore(d) + rng.next() * 2.2 - 0.66);
            let r = 0.08 + 0.88 * libm::powf(rng.next(), 3.);
            rock(v, &mut rng, x, ground(x, d), d, r);
        }
        for _ in 0..50 {
            let x = side * rng.next() * 13.;
            let d = 35.5 + rng.next() * 1.8;
            let r = 0.15 + 0.86 * libm::powf(rng.next(), 3.);
            rock(v, &mut rng, x, ground(x, d), d, r);
        }
        for _ in 0..4400 {
            let d = 7. + rng.next() * 9.;
            let x = side * (shore(d) + rng.next() * 3.);
            let y = ground(x, d);
            if y < 0.08 {
                continue;
            }
            let h = 0.05 + 0.3 * rng.next();
            let c = (0.45 + rng.next() * 0.6) * if side < 0. { 1. } else { 0.27 };
            let base = [0.044 * c, 0.046 * c, 0.018 * c];
            v.extend_from_slice(&[
                vertex(x, y - 0.065, d, base),
                vertex(x + 0.032, y - 0.065, d, base),
                vertex(
                    x + 0.18 * (rng.next() - 0.5),
                    y + h,
                    d,
                    [0.31 * c, 0.33 * c, 0.092 * c],
                ),
            ]);
        }
    }
    pine(v, -5.10, 0.29, 9., 6.85, 0, 0.74);
    pine(v, 5.27, 0.28, 9.2, 6.89, 1, 0.49);
    pine(v, -5.84, 0.5, 7.5, 7.8, 2, 0.53);
    pine(v, 6.14, 0.3, 7.6, 8.3, 0, 0.39);
}

// The last atlas column holds stone and a rotated planar reflection.
const STONE: [f32; 4] = [1536.5 / 2048., 1024.5 / 2048., 511. / 2048., 255. / 2048.];
pub const WAVE: [f32; 4] = [1536.5 / 2048., 1280.5 / 2048., 255. / 2048., 767. / 2048.];
pub fn detail(color: &mut [u8]) {
    let mut rng = Seed(15);
    for y in 0..256 {
        for x in 0..512 {
            let a = x as f32 * core::f32::consts::TAU / 512.;
            let b = y as f32 * core::f32::consts::TAU / 512.;
            let rock = 192.
                + (rng.next() - 0.5) * 67.
                + 7. * sinf(7. * a + 12. * b + 3. * cosf(a * 5.))
                + 6. * cosf(29. * a - 17. * b + 5. * sinf(b * 9.));
            let i = ((y + 1024) * 2048 + 1536 + x) * 4;
            color[i..i + 4].copy_from_slice(&[rock as u8, rock as u8, rock as u8, 255]);
        }
    }
}
