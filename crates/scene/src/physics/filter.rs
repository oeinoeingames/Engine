/// An object's layer membership and the layers it accepts. Both masks must
/// accept the other object's membership for a collision or query match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionFilter {
    pub layer: u32,
    pub mask: u32,
}

impl CollisionFilter {
    pub const ALL: Self = Self::new(u32::MAX, u32::MAX);

    pub const fn new(layer: u32, mask: u32) -> Self {
        Self { layer, mask }
    }

    pub const fn matches(self, other: Self) -> bool {
        self.layer & other.mask != 0 && other.layer & self.mask != 0
    }
}

impl Default for CollisionFilter {
    fn default() -> Self {
        Self::ALL
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColliderKind {
    Solid,
    Trigger,
}
