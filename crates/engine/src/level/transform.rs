use serde::Serialize;

/// Full affine world transform of a resolved scene object. The basis is
/// row-major and preserves shear from nested rotations and nonuniform scales.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct WorldTransform {
    pub position: [f32; 3],
    pub basis: [[f32; 3]; 3],
}

impl WorldTransform {
    pub const IDENTITY: Self = Self {
        position: [0.; 3],
        basis: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };

    /// Transform a point from object space into world space.
    pub fn transform_point(self, point: [f32; 3]) -> [f32; 3] {
        core::array::from_fn(|axis| self.position[axis] + dot(self.basis[axis], point))
    }

    /// World-space half extents of the AABB enclosing a transformed local box.
    pub fn half_extents(self, local_half_extents: [f32; 3]) -> [f32; 3] {
        let half = local_half_extents.map(f32::abs);
        self.basis.map(|row| dot(row.map(f32::abs), half))
    }

    /// World-space matrix for the 3D scene renderer.
    #[cfg(feature = "3d")]
    pub fn matrix(self) -> scene::Mat4 {
        let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = self.basis;
        scene::Mat4::from_axes(
            scene::Vec3(xx, yx, zx),
            scene::Vec3(xy, yy, zy),
            scene::Vec3(xz, yz, zz),
            self.position.into(),
        )
    }

    pub(super) fn compose_local(
        self,
        position: [f32; 3],
        rotation: [f32; 3],
        scale: [f32; 3],
    ) -> Self {
        // Local transforms apply scale, then X, Y, Z rotations, then translation.
        let [(sx, cx), (sy, cy), (sz, cz)] = rotation.map(libm::sincosf);
        let local: [[f32; 3]; 3] = [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ]
        .map(|row| core::array::from_fn(|axis| row[axis] * scale[axis]));
        let basis = self.basis.map(|row| {
            core::array::from_fn(|axis| dot(row, [local[0][axis], local[1][axis], local[2][axis]]))
        });
        Self {
            position: self.transform_point(position),
            basis,
        }
    }

    pub(super) fn is_finite(self) -> bool {
        self.position
            .into_iter()
            .chain(self.basis.into_iter().flatten())
            .all(f32::is_finite)
    }
}

fn dot(left: [f32; 3], right: [f32; 3]) -> f32 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}
