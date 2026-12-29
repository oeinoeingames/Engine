//! Collision shapes, rigid poses and mass properties.

use alloc::sync::Arc;
use core::f32::consts::PI;

use super::{Aabb, HeightField, Hull, TriMesh};
use crate::{Mat3, Quat, Vec3};

/// Largest coordinate or size accepted by the simulation.
pub(crate) const LIMIT: f32 = 1.0e18;

/// A position and orientation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Vec3,
    pub rotation: Quat,
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Pose {
    pub const IDENTITY: Self = Self::new(Vec3::ZERO, Quat::IDENTITY);

    pub const fn new(position: Vec3, rotation: Quat) -> Self {
        Self { position, rotation }
    }

    pub const fn at(position: Vec3) -> Self {
        Self::new(position, Quat::IDENTITY)
    }

    /// Composes a child pose expressed in this pose's space.
    pub fn compose(self, child: Self) -> Self {
        Self::new(
            self.transform_point(child.position),
            (self.rotation * child.rotation).normalized(),
        )
    }

    pub fn inverse(self) -> Self {
        let rotation = self.rotation.conjugate();
        Self::new(rotation.rotate(-self.position), rotation)
    }

    pub fn transform_point(self, point: Vec3) -> Vec3 {
        self.position + self.rotation.rotate(point)
    }

    pub fn inverse_transform_point(self, point: Vec3) -> Vec3 {
        self.rotation.inverse_rotate(point - self.position)
    }

    /// Interpolates position linearly and orientation spherically.
    pub fn lerp(self, other: Self, mix: f32) -> Self {
        Self::new(
            self.position.lerp(other.position, mix),
            self.rotation.slerp(other.rotation, mix),
        )
    }

    /// Finite, bounded and with a usable quaternion.
    pub fn is_valid(self) -> bool {
        let q = self.rotation;
        let length = q.0 * q.0 + q.1 * q.1 + q.2 * q.2 + q.3 * q.3;
        bounded(self.position) && length.is_finite() && length > 1e-12
    }

    pub(crate) fn normalized(self) -> Self {
        Self::new(self.position, self.rotation.normalized())
    }
}

pub(crate) fn bounded(v: Vec3) -> bool {
    v.is_finite() && v.0.abs() <= LIMIT && v.1.abs() <= LIMIT && v.2.abs() <= LIMIT
}

/// Mass, center of mass and inertia tensor about that center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MassProperties {
    pub mass: f32,
    pub center: Vec3,
    pub inertia: Mat3,
}

impl MassProperties {
    pub const ZERO: Self = Self {
        mass: 0.0,
        center: Vec3::ZERO,
        inertia: Mat3::ZERO,
    };
}

/// Collision geometry in local space. Large data is shared between clones.
#[derive(Clone, Debug)]
pub enum Shape {
    Sphere {
        radius: f32,
    },
    /// Aligned with the local Y axis. `half_height` excludes the round caps.
    Capsule {
        radius: f32,
        half_height: f32,
    },
    /// Half extents. A zero extent is a flat box.
    Box {
        half: Vec3,
    },
    Hull(Arc<Hull>),
    /// Static and kinematic only.
    Mesh(Arc<TriMesh>),
    /// Static and kinematic only.
    HeightField(Arc<HeightField>),
}

impl Shape {
    pub fn sphere(radius: f32) -> Self {
        Self::Sphere { radius }
    }

    pub fn capsule(radius: f32, half_height: f32) -> Self {
        Self::Capsule {
            radius,
            half_height,
        }
    }

    pub fn cuboid(half: Vec3) -> Self {
        Self::Box { half }
    }

    /// A sixteen-sided prism along local Y.
    pub fn cylinder(radius: f32, half_height: f32) -> Option<Self> {
        Some(Self::Hull(Arc::new(Hull::cylinder(radius, half_height)?)))
    }

    /// The convex hull of a point cloud with a nonzero volume.
    pub fn hull(points: &[Vec3]) -> Option<Self> {
        Some(Self::Hull(Arc::new(Hull::new(points)?)))
    }

    /// Positive, finite and within the supported range.
    pub fn is_valid(&self) -> bool {
        let size = |v: f32| v.is_finite() && v > 0.0 && v <= LIMIT;
        match self {
            Self::Sphere { radius } => size(*radius),
            Self::Capsule {
                radius,
                half_height,
            } => size(*radius) && (*half_height == 0.0 || size(*half_height)),
            Self::Box { half } => bounded(*half) && half.0 >= 0.0 && half.1 >= 0.0 && half.2 >= 0.0,
            Self::Hull(_) | Self::Mesh(_) | Self::HeightField(_) => true,
        }
    }

    /// Whether the shape can be attached to a dynamic body.
    pub fn is_convex(&self) -> bool {
        !matches!(self, Self::Mesh(_) | Self::HeightField(_))
    }

    /// Bounds after applying a pose.
    pub fn aabb(&self, pose: Pose) -> Aabb {
        let around = |center: Vec3, half: Vec3| Aabb {
            min: center - half,
            max: center + half,
        };
        match self {
            Self::Sphere { radius } => around(pose.position, Vec3::ONE * *radius),
            Self::Capsule {
                radius,
                half_height,
            } => {
                let axis = pose.rotation.rotate(Vec3::Y * *half_height);
                let half = axis.max(-axis) + Vec3::ONE * *radius;
                around(pose.position, half)
            }
            Self::Box { half } => around(pose.position, rotated_extent(pose.rotation, *half)),
            Self::Hull(hull) => {
                Aabb::from_points(hull.vertices().iter().map(|&v| pose.transform_point(v)))
                    .expect("hull vertices")
            }
            Self::Mesh(mesh) => rotated_bounds(mesh.bounds(), pose),
            Self::HeightField(field) => rotated_bounds(field.bounds(), pose),
        }
    }

    /// The distance from the center to the nearest surface, used to detect
    /// motion fast enough to skip through geometry.
    pub(crate) fn thickness(&self) -> f32 {
        match self {
            Self::Sphere { radius } | Self::Capsule { radius, .. } => *radius,
            Self::Box { half } => half.0.min(half.1).min(half.2),
            Self::Hull(hull) => hull.inner_radius(),
            Self::Mesh(_) | Self::HeightField(_) => 0.0,
        }
    }

    /// Mass properties for a uniform density, about the local center of mass.
    pub fn mass_properties(&self, density: f32) -> MassProperties {
        if !(density.is_finite() && density > 0.0) {
            return MassProperties::ZERO;
        }
        let diagonal = |mass: f32, inertia: Vec3| MassProperties {
            mass,
            center: Vec3::ZERO,
            inertia: Mat3::diagonal(inertia),
        };
        match self {
            Self::Sphere { radius } => {
                let r = *radius;
                let mass = density * 4.0 / 3.0 * PI * r * r * r;
                diagonal(mass, Vec3::ONE * (0.4 * mass * r * r))
            }
            Self::Capsule {
                radius,
                half_height,
            } => {
                let (r, h) = (*radius, *half_height);
                let tube = density * PI * r * r * 2.0 * h;
                let caps = density * 4.0 / 3.0 * PI * r * r * r;
                let axial = tube * r * r * 0.5 + caps * r * r * 0.4;
                let side = tube * (3.0 * r * r + 4.0 * h * h) / 12.0
                    + caps * (0.4 * r * r + h * h + 0.75 * h * r);
                diagonal(tube + caps, Vec3(side, axial, side))
            }
            Self::Box { half } => {
                let Vec3(x, y, z) = *half;
                let mass = density * 8.0 * x * y * z;
                let third = mass / 3.0;
                diagonal(
                    mass,
                    Vec3(
                        third * (y * y + z * z),
                        third * (x * x + z * z),
                        third * (x * x + y * y),
                    ),
                )
            }
            Self::Hull(hull) => hull.mass_properties(density),
            Self::Mesh(_) | Self::HeightField(_) => MassProperties::ZERO,
        }
    }
}

fn rotated_extent(rotation: Quat, half: Vec3) -> Vec3 {
    let m = Mat3::from_quat(rotation);
    m.x.max(-m.x) * half.0 + m.y.max(-m.y) * half.1 + m.z.max(-m.z) * half.2
}

fn rotated_bounds(local: Aabb, pose: Pose) -> Aabb {
    let half = rotated_extent(pose.rotation, local.size() * 0.5);
    let center = pose.transform_point(local.center());
    Aabb {
        min: center - half,
        max: center + half,
    }
}
