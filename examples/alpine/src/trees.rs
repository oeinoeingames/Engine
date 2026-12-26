//! Project tiers of evergreen boughs onto three transparent atlas regions.
//! The tree's foot is at (0.5, 1) in local UVs. Keep the transparent margin
//! colored so bilinear filtering doesn't produce a white rim around needles.
const SIDE: usize = 2048;
const WIDTH: usize = 512;
const HEIGHT: usize = 1024;
type Point = (f32, f32);
type Color = [u8; 3];

struct Pine<'a> {
    color: &'a mut [u8],
    aux: &'a mut [u8],
    variant: usize,
    seed: u32,
}

impl Pine<'_> {
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / 16777216.0
    }

    fn pixel(&mut self, x: i32, y: i32, c: Color, opacity: u8) {
        if !(0..WIDTH as i32).contains(&x) || !(0..HEIGHT as i32).contains(&y) {
            return;
        }
        let i = 4 * ((HEIGHT + y as usize) * SIDE + self.variant * WIDTH + x as usize);
        self.color[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        self.aux[i..i + 4].copy_from_slice(&[255, 255, 255, opacity]);
    }

    fn line(&mut self, a: Point, b: Point, c: Color) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let steps = dx.abs().max(dy.abs()) as i32 + 1;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.pixel((a.0 + t * dx) as i32, (a.1 + t * dy) as i32, c, 255);
        }
    }

    fn axis(&self, y: f32) -> f32 {
        let t = 1.0 - y / HEIGHT as f32;
        256.0 + [17., -11., 3., -22.][self.variant] * t + 3.0 * libm::sinf(11.0 * t)
    }

    fn trunk(&mut self) {
        for y in 7..HEIGHT {
            let t = y as f32 / HEIGHT as f32;
            let radius = 1.2 + t * 15.0 + (t - 0.954).max(0.0) * 115.;
            let center = self.axis(y as f32);
            for dx in -(radius as i32)..=radius as i32 {
                let side = dx as f32 / radius;
                let grain = libm::sinf(dx as f32 * 21.0 + t * 44.0);
                let b = 0.55 + 0.21 * side + 0.11 * grain + 0.27 * self.random();
                self.pixel(
                    center as i32 + dx,
                    y as i32,
                    [64., 53., 42.].map(|v| (v * b) as u8),
                    255,
                );
            }
        }
    }

    // Short shoots turn towards the sky. Several alternating sprays produce
    // a broken silhouette even on the longest primary limbs.
    fn shoot(&mut self, base: Point, direction: f32, rise: f32, size: f32, sun: f32) {
        let end = (base.0 + size * direction, base.1 - size * rise);
        let pigment = [
            [52., 67., 56.],
            [51., 64., 61.],
            [63., 75., 55.],
            [55., 69., 56.],
        ][self.variant];
        self.line(base, end, pigment.map(|v| (v * sun * 0.74) as u8));
        for j in 0..(size * 1.45) as i32 {
            let t = self.random();
            let p = (base.0 + (end.0 - base.0) * t, base.1 + (end.1 - base.1) * t);
            let side = if j % 2 == 0 { -1. } else { 1. };
            let w = (0.3 + 0.7 * self.random()) * (1.0 - 0.65 * t);
            let needle = 1.0 + size * 0.42 * w;
            let q = (
                p.0 + needle * (direction + side * rise),
                p.1 + needle * (side * direction - rise),
            );
            let light = sun * (0.55 + 0.65 * self.random() + 0.2 * t);
            self.line(p, q, pigment.map(|v| (v * light) as u8));
        }
    }

    fn bough(&mut self, y: f32, reach: f32, depth: f32, juvenile: f32) {
        let dir = reach.signum();
        let fall = 0.13 + 0.25 * self.random() - 0.55 * juvenile;
        let roll = 0.65 * self.random() - 0.25;
        let light = 0.49 + 0.23 * self.random() + 0.14 * depth + 0.04 * dir;
        let shoots = 7 + (reach.abs() * 0.36) as usize;
        let mut p = (self.axis(y), y);
        for i in 1..=shoots {
            let t = i as f32 / shoots as f32;
            let droop = t * (fall + roll * (1.0 - t) - 0.13 * t * t);
            let q = (
                self.axis(y) + reach * t,
                y + reach.abs() * droop + depth * (0.17 * reach.abs()) * t + 3. * self.random(),
            );
            self.line(p, q, [40, 37, 31]);
            p = q;
            if t < 0.025 || self.random() < 0.09 {
                continue;
            }
            let size = (7.0 + reach.abs() * 0.105) * (1.0 - 0.58 * t) * (0.55 + self.random());
            let slope = self.random() * 1.65 - 0.48 + juvenile * 0.3;
            let mut shade = light * (0.7 + 0.45 * self.random() + 0.27 * t);
            if slope > 0.4 && self.random() < 0.13 {
                shade *= 1.62;
            }
            let outward = dir * (0.25 + self.random());
            self.shoot(p, outward, slope, size, shade);
        }
    }

    fn grow(&mut self) {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                self.pixel(x as i32, y as i32, [38, 48, 43], 0);
            }
        }
        let bottom = [835., 755., 900., 844.][self.variant];
        let spread = [218., 183., 200., 214.][self.variant];
        for layer in [-1., 0., 1.] {
            if layer == 0. {
                self.trunk();
            }
            let mut y = 39.;
            while y < bottom {
                let t: f32 = y / bottom;
                let length = 8. + spread * (1. - (1. - t) * (1. - t));
                let juvenile = (1. - 5. * t).max(0.);
                for side in [-1., 1.] {
                    if self.random() < 0.09 {
                        continue;
                    }
                    let radius = if layer == 0. {
                        0.67 + 0.33 * self.random()
                    } else {
                        0.14 + 0.65 * self.random()
                    };
                    let origin = y + (self.random() - 0.5) * (10. + 22. * t);
                    self.bough(origin, side * length * radius, layer, juvenile);
                }
                y += 7. + 12. * self.random() + 13. * t;
            }
        }
        let mut y = 21.;
        while y < bottom {
            let t = y / bottom;
            let x = self.axis(y);
            for _ in 0..29 {
                let u = self.random() - 0.5;
                let dx = 0.2 * u * (30. + spread * t);
                let dy = 18. * self.random();
                let size = (0.33 + self.random()) * (8. + 19. * t);
                let light = 0.43 + 0.53 * self.random();
                let rise = self.random() * 1.5 - 0.58 + (1. - 5. * t).max(0.);
                self.shoot((x + dx, y + dy), u * 2., rise, size, light);
            }
            y += 8. + self.random() * (11. + 22. * t);
        }
    }
}

pub fn paint(color: &mut [u8], aux: &mut [u8]) {
    for variant in 0..3 {
        Pine {
            color,
            aux,
            variant,
            seed: 0xd53b21 + variant as u32 * 437,
        }
        .grow();
    }
}
