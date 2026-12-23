use core::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2(pub f32, pub f32);

impl Vec2 {
    pub const ZERO: Self = Self(0.0, 0.0);
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0, self.1 - other.1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3(pub f32, pub f32, pub f32);

impl Vec3 {
    pub const ZERO: Self = Self(0.0, 0.0, 0.0);
    pub const ONE: Self = Self(1.0, 1.0, 1.0);
    pub const X: Self = Self(1.0, 0.0, 0.0);
    pub const Y: Self = Self(0.0, 1.0, 0.0);
    pub const Z: Self = Self(0.0, 0.0, 1.0);

    pub fn dot(self, other: Self) -> f32 {
        self.0 * other.0 + self.1 * other.1 + self.2 * other.2
    }

    pub fn cross(self, other: Self) -> Self {
        Self(
            self.1 * other.2 - self.2 * other.1,
            self.2 * other.0 - self.0 * other.2,
            self.0 * other.1 - self.1 * other.0,
        )
    }

    pub fn length(self) -> f32 {
        libm::sqrtf(self.dot(self))
    }

    pub fn normalize_or(self, fallback: Self) -> Self {
        let length = self.length();
        if length.is_finite() && length > 1e-10 {
            self / length
        } else {
            fallback
        }
    }

    pub fn min(self, other: Self) -> Self {
        Self(
            self.0.min(other.0),
            self.1.min(other.1),
            self.2.min(other.2),
        )
    }

    pub fn max(self, other: Self) -> Self {
        Self(
            self.0.max(other.0),
            self.1.max(other.1),
            self.2.max(other.2),
        )
    }

    pub fn lerp(self, other: Self, mix: f32) -> Self {
        self * (1.0 - mix) + other * mix
    }

    pub fn is_finite(self) -> bool {
        self.0.is_finite() && self.1.is_finite() && self.2.is_finite()
    }

    pub const fn to_array(self) -> [f32; 3] {
        [self.0, self.1, self.2]
    }

    pub fn component(self, axis: usize) -> f32 {
        self.to_array()[axis]
    }
}

impl From<[f32; 3]> for Vec3 {
    fn from([x, y, z]: [f32; 3]) -> Self {
        Self(x, y, z)
    }
}

impl Add for Vec3 {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1, self.2 + other.2)
    }
}

impl AddAssign for Vec3 {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sub for Vec3 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0, self.1 - other.1, self.2 - other.2)
    }
}

impl SubAssign for Vec3 {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;

    fn mul(self, scale: f32) -> Self {
        Self(self.0 * scale, self.1 * scale, self.2 * scale)
    }
}

impl Mul<Vec3> for Vec3 {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self(self.0 * other.0, self.1 * other.1, self.2 * other.2)
    }
}

impl Div<f32> for Vec3 {
    type Output = Self;

    fn div(self, scale: f32) -> Self {
        self * (1.0 / scale)
    }
}

impl Neg for Vec3 {
    type Output = Self;

    fn neg(self) -> Self {
        self * -1.0
    }
}

/// Column-major 4×4 matrix with column-vector multiplication.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4([f32; 16]);

impl Mat4 {
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    pub const fn from_cols_array(values: [f32; 16]) -> Self {
        Self(values)
    }

    pub const fn to_cols_array(self) -> [f32; 16] {
        self.0
    }

    pub const fn from_axes(x: Vec3, y: Vec3, z: Vec3, origin: Vec3) -> Self {
        Self([
            x.0, x.1, x.2, 0.0, y.0, y.1, y.2, 0.0, z.0, z.1, z.2, 0.0, origin.0, origin.1,
            origin.2, 1.0,
        ])
    }

    pub const fn translation(offset: Vec3) -> Self {
        Self::from_axes(Vec3::X, Vec3::Y, Vec3::Z, offset)
    }

    pub const fn scale(Vec3(x, y, z): Vec3) -> Self {
        Self::from_axes(
            Vec3(x, 0.0, 0.0),
            Vec3(0.0, y, 0.0),
            Vec3(0.0, 0.0, z),
            Vec3::ZERO,
        )
    }

    pub fn rotation(axis: Vec3, angle: f32) -> Self {
        Quat::from_axis_angle(axis, angle).matrix()
    }

    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let back = (eye - target).normalize_or(Vec3::Z);
        let fallback = if back.1.abs() > 0.9 { Vec3::Z } else { Vec3::Y };
        let right = up
            .cross(back)
            .normalize_or(fallback.cross(back).normalize_or(Vec3::X));
        let up = back.cross(right);
        Self([
            right.0,
            up.0,
            back.0,
            0.0,
            right.1,
            up.1,
            back.1,
            0.0,
            right.2,
            up.2,
            back.2,
            0.0,
            -right.dot(eye),
            -up.dot(eye),
            -back.dot(eye),
            1.0,
        ])
    }

    pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Self {
        let y = 1.0 / libm::tanf(fov_y * 0.5);
        let x = y / aspect;
        let z = far / (near - far);
        Self([
            x,
            0.0,
            0.0,
            0.0,
            0.0,
            y,
            0.0,
            0.0,
            0.0,
            0.0,
            z,
            -1.0,
            0.0,
            0.0,
            z * near,
            0.0,
        ])
    }

    pub fn orthographic(half_width: f32, half_height: f32, near: f32, far: f32) -> Self {
        let z = 1.0 / (near - far);
        Self([
            1.0 / half_width,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0 / half_height,
            0.0,
            0.0,
            0.0,
            0.0,
            z,
            0.0,
            0.0,
            0.0,
            z * near,
            1.0,
        ])
    }

    pub fn transform_homogeneous(self, input: [f32; 4]) -> [f32; 4] {
        core::array::from_fn(|row| {
            self.0[row] * input[0]
                + self.0[row + 4] * input[1]
                + self.0[row + 8] * input[2]
                + self.0[row + 12] * input[3]
        })
    }

    pub fn transform_point(self, Vec3(x, y, z): Vec3) -> Vec3 {
        let [x, y, z, _] = self.transform_homogeneous([x, y, z, 1.0]);
        Vec3(x, y, z)
    }

    pub fn transform_vector(self, Vec3(x, y, z): Vec3) -> Vec3 {
        let [x, y, z, _] = self.transform_homogeneous([x, y, z, 0.0]);
        Vec3(x, y, z)
    }

    /// Inverse-transpose of the linear transform. Returns zero for singular matrices.
    pub fn normal_matrix(self) -> Self {
        let x = Vec3(self.0[0], self.0[1], self.0[2]);
        let y = Vec3(self.0[4], self.0[5], self.0[6]);
        let z = Vec3(self.0[8], self.0[9], self.0[10]);
        let cross = y.cross(z);
        let determinant = x.dot(cross);
        if determinant == 0.0 || !determinant.is_finite() {
            return Self::from_axes(Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
        }
        Self::from_axes(
            cross / determinant,
            z.cross(x) / determinant,
            x.cross(y) / determinant,
            Vec3::ZERO,
        )
    }

    pub(crate) fn flips_winding(self) -> bool {
        let x = Vec3(self.0[0], self.0[1], self.0[2]);
        let y = Vec3(self.0[4], self.0[5], self.0[6]);
        let z = Vec3(self.0[8], self.0[9], self.0[10]);
        x.dot(y.cross(z)) < 0.0
    }
}

impl Mul for Mat4 {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        let mut result = [0.0; 16];
        for (&source, destination) in other
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .zip(result.as_chunks_mut::<4>().0)
        {
            *destination = self.transform_homogeneous(source);
        }
        Self(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat(pub f32, pub f32, pub f32, pub f32);

impl Quat {
    pub const IDENTITY: Self = Self(0.0, 0.0, 0.0, 1.0);

    pub fn from_axis_angle(axis: Vec3, radians: f32) -> Self {
        let Vec3(x, y, z) = axis.normalize_or(Vec3::Y) * libm::sinf(radians * 0.5);
        Self(x, y, z, libm::cosf(radians * 0.5))
    }

    fn dot(self, other: Self) -> f32 {
        self.0 * other.0 + self.1 * other.1 + self.2 * other.2 + self.3 * other.3
    }

    pub fn normalized(self) -> Self {
        let length = libm::sqrtf(self.dot(self));
        if length.is_finite() && length > 1e-10 {
            Self(
                self.0 / length,
                self.1 / length,
                self.2 / length,
                self.3 / length,
            )
        } else {
            Self::IDENTITY
        }
    }

    pub fn slerp(self, other: Self, t: f32) -> Self {
        let a = self.normalized();
        let mut b = other.normalized();
        let mut dot = a.dot(b);
        if dot < 0.0 {
            b = Self(-b.0, -b.1, -b.2, -b.3);
            dot = -dot;
        }
        let (left, right) = if dot > 0.9995 {
            (1.0 - t, t)
        } else {
            let angle = libm::acosf(dot.clamp(0.0, 1.0));
            let sine = libm::sinf(angle);
            (
                libm::sinf((1.0 - t) * angle) / sine,
                libm::sinf(t * angle) / sine,
            )
        };
        Self(
            a.0 * left + b.0 * right,
            a.1 * left + b.1 * right,
            a.2 * left + b.2 * right,
            a.3 * left + b.3 * right,
        )
        .normalized()
    }

    pub fn matrix(self) -> Mat4 {
        let Self(x, y, z, w) = self.normalized();
        Mat4::from_axes(
            Vec3(
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ),
            Vec3(
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ),
            Vec3(
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ),
            Vec3::ZERO,
        )
    }
}
