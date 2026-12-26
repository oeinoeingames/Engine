//! Two overlapping glacial ridges. Bake high frequency slope lighting and
//! deposited snow into the atlas, sampling the same height field for geometry.
use alloc::{vec, vec::Vec};
use engine::scene::{EngineVertex, Vec3};

const WIDTH: usize = 2048;

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x943b_62ed) ^ (y as u32).wrapping_mul(0xe421_aa37);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    (h as i32) as f32 * (1.0 / 2147483648.0)
}

// Continuous triangular interpolation preserves the sharp edges of broken rock.
fn noise(x: f32, y: f32) -> f32 {
    let i = libm::floorf(x) as i32;
    let j = libm::floorf(y) as i32;
    let s = x - i as f32;
    let t = y - j as f32;
    let a = hash(i + 1, j);
    let b = hash(i, j + 1);
    if s + t < 1.0 {
        a * s + b * t + hash(i, j) * (1.0 - s - t)
    } else {
        a * (1.0 - t) + b * (1.0 - s) + hash(i + 1, j + 1) * (t + s - 1.0)
    }
}

fn ridge(mut x: f32, mut y: f32) -> f32 {
    let mut height = 0.0;
    let mut amplitude = 1.;
    for _ in 0..8 {
        let crease = noise(x, y).abs();
        height += amplitude * (0.33 - crease);
        amplitude *= 0.565 - 0.17 * crease;
        (x, y) = (1.92 * x - 0.74 * y + 3.1, 0.74 * x + 1.92 * y + 7.4);
    }
    height
}

struct Range {
    // Horizontal angle (x/depth), then target elevation above camera / depth.
    skyline: &'static [(f32, f32)],
    near: f32,
    span: f32,
    start: usize,
    rows: usize,
    mesh: [usize; 2],
    distant: bool,
}

fn sat(v: f32) -> f32 {
    v.clamp(0., 1.)
}

impl Range {
    fn angle(&self, i: usize) -> f32 {
        self.skyline[0].0
            + (self.skyline[self.skyline.len() - 1].0 - self.skyline[0].0) * i as f32
                / (WIDTH - 1) as f32
    }

    fn elevation(&self, x: f32) -> f32 {
        let i = self
            .skyline
            .partition_point(|p| p.0 < x)
            .clamp(1, self.skyline.len() - 1);
        let (a, h) = self.skyline[i - 1];
        let (b, k) = self.skyline[i];
        h + (k - h) * ((x - a) / (b - a))
    }

    fn build(&self, vertices: &mut Vec<EngineVertex>, atlas: &mut [u8]) {
        let end = self.near + self.span;
        let w = (self.angle(WIDTH - 1) - self.angle(0)) / (WIDTH - 1) as f32;
        let dz = self.span / (self.rows - 1) as f32;
        let mut heights = vec![0.; self.rows * WIDTH];
        for i in 0..WIDTH {
            let u = self.angle(i);
            let elevation = self.elevation(u);
            let scale = if self.distant { 0.72 } else { 1. };
            for j in 0..self.rows {
                let t = j as f32 / (self.rows - 1) as f32;
                let x = (u * end + (1. - t) * u * 82.) / (scale * 14.);
                let y = t * self.span / (scale * 14.) + self.near;
                let warp = noise(2. * x, 2. * y) * 0.16 + noise(7. * x, 8. * y) * 0.045;
                let relief = ridge(x + warp, y + warp * 0.31) * 7. * scale;
                heights[j * WIDTH + i] = -4.
                    + t * (8. + elevation * end)
                    + libm::sqrtf(t) * (relief + noise(3.5 * x, 2.5 * y) * 1.6 * scale);
            }
        }

        let normal = |i: usize, j: usize| {
            let row = j * WIDTH;
            let left = i.saturating_sub(1);
            let right = (i + 1).min(WIDTH - 1);
            let near = j.saturating_sub(1);
            let far = (j + 1).min(self.rows - 1);
            let dx = w * (self.near + j as f32 * dz);
            let hx = (heights[row + right] - heights[row + left]) / ((right - left) as f32 * dx);
            let hz =
                (heights[far * WIDTH + i] - heights[near * WIDTH + i]) / ((far - near) as f32 * dz);
            Vec3(-hx, 1., hz - self.angle(i) * hx).normalize_or(Vec3::Y)
        };

        // The sun travels parallel to each row. The highest projected ridge
        // between this sample and the light defines a soft shadow boundary.
        let sun = Vec3(1., 0.68, 0.).normalize_or(Vec3::Y);
        let mut lut = [0; 4096];
        for (i, p) in lut.iter_mut().enumerate() {
            let c = i as f32 / 4095.;
            *p = (255. * (1.055 * libm::powf(c, 1. / 2.4) - 0.055) + 0.5) as u8;
        }
        for j in 0..self.rows {
            let t = j as f32 / (self.rows - 1) as f32;
            let depth = self.near + self.span * t;
            let mut horizon = -100.;
            for i in (0..WIDTH).rev() {
                let u = self.angle(i);
                let h = heights[j * WIDTH + i];
                let n = normal(i, j);
                let light = sat((h - horizon) * 1.7 + 0.52) * sat(n.dot(sun));
                horizon = h.max(horizon) - 0.68 * w * depth;
                let grain = hash(i as i32, j as i32);
                let snow_line = if self.distant { 18. } else { 26. };
                let snow = sat((h - snow_line) * 0.181 + 1.25 * (n.1 - 0.49) + grain * 0.27);
                let rock = Vec3(0.27, 0.225, 0.18)
                    * (0.78 + 0.26 * grain + 0.25 * noise(u * 172., h * 1.1 + u * 81.));
                let material = rock.lerp(Vec3(0.98, 1., 1.06), snow);
                let sky = Vec3(0.34, 0.405, 0.536) * (0.42 + 0.52 * n.1);
                let shade = if self.distant {
                    1.
                } else {
                    0.075 + 0.925 * sat(0.74 - u * 2.8 + noise(u * 13., h * 0.12) * 0.58)
                };
                let radiance = material * (sky + Vec3(1.77, 1.65, 1.48) * light * shade);
                let haze = if self.distant {
                    0.38 + 0.245 * t
                } else {
                    0.065 + 0.202 * t + 0.24 * sat(1. - 3.3 * u.abs() - h.max(0.) * 0.033)
                };
                let color = radiance.lerp(Vec3(0.295, 0.366, 0.482), haze);
                let offset = ((self.start + j) * WIDTH + i) * 4;
                for (c, v) in color.to_array().into_iter().enumerate() {
                    atlas[offset + c] = lut[(sat(v * 0.5) * 4095.) as usize];
                }
                atlas[offset + 3] = 255;
            }
        }

        let [cols, rows] = self.mesh;
        let vertex = |x: usize, y: usize| {
            let i = x * (WIDTH - 1) / cols;
            let j = y * (self.rows - 1) / rows;
            let d = self.near + j as f32 * dz;
            EngineVertex {
                position: [self.angle(i) * d, heights[j * WIDTH + i], -d],
                normal: normal(i, j).to_array(),
                roughness: 1.,
                albedo: [2.; 3],
                emissive: 1.,
                mapped: 3.,
                uv: [
                    i as f32 / (WIDTH - 1) as f32,
                    j as f32 / (self.rows - 1) as f32,
                ],
                uv_rect: [
                    0.5 / WIDTH as f32,
                    (self.start as f32 + 0.5) / WIDTH as f32,
                    (WIDTH - 1) as f32 / WIDTH as f32,
                    (self.rows - 1) as f32 / WIDTH as f32,
                ],
                ..EngineVertex::default()
            }
        };
        for y in 0..rows {
            let mut a = vertex(0, y);
            let mut b = vertex(0, y + 1);
            for x in 1..=cols {
                let c = vertex(x, y);
                let d = vertex(x, y + 1);
                vertices.extend_from_slice(&[a, c, b, b, c, d]);
                (a, b) = (c, d);
            }
        }
    }
}

pub fn build(vertices: &mut Vec<EngineVertex>, atlas: &mut [u8]) {
    Range {
        skyline: &[
            (-0.66, 0.19),
            (-0.32, 0.146),
            (-0.239, 0.242),
            (-0.18, 0.171),
            (-0.118, 0.192),
            (-0.038, 0.132),
            (0.032, 0.157),
            (0.125, 0.101),
            (0.26, 0.199),
            (0.59, 0.184),
        ],
        near: 132.,
        span: 54.,
        start: 0,
        rows: 352,
        mesh: [232, 17],
        distant: true,
    }
    .build(vertices, atlas);
    Range {
        skyline: &[
            (-1.32, 0.21),
            (-0.76, 0.29),
            (-0.61, 0.293),
            (-0.51, 0.322),
            (-0.43, 0.328),
            (-0.363, 0.321),
            (-0.31, 0.292),
            (-0.23, 0.158),
            (-0.13, 0.113),
            (-0.042, 0.018),
            (0.124, 0.10),
            (0.16, 0.174),
            (0.243, 0.245),
            (0.278, 0.258),
            (0.315, 0.328),
            (0.36, 0.284),
            (0.384, 0.272),
            (0.4, 0.286),
            (0.52, 0.229),
            (0.71, 0.306),
            (1.32, 0.22),
        ],
        near: 67.,
        span: 52.,
        start: 352,
        rows: 672,
        mesh: [434, 33],
        distant: false,
    }
    .build(vertices, atlas);
}
