//! Verlet point chains for ropes and capes. They feel the world but do not
//! push it.

use alloc::{vec, vec::Vec};

use super::{shape::bounded, CollisionFilter, PhysicsWorld, QueryFilter};
use crate::Vec3;

/// An extra obstacle, usually a limb. A sphere when both ends coincide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainCapsule {
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
}

#[derive(Clone, Debug)]
pub struct Chain {
    points: Vec<Vec3>,
    previous: Vec<Vec3>,
    pins: Vec<Option<Vec3>>,
    segment: f32,
    /// Fraction of velocity lost per step.
    pub damping: f32,
    /// Acceleration added to gravity.
    pub wind: Vec3,
    pub gravity_scale: f32,
    pub radius: f32,
    pub iterations: usize,
    pub filter: CollisionFilter,
}

impl Chain {
    /// A straight chain of equal links. The first point starts pinned.
    pub fn new(start: Vec3, end: Vec3, links: usize) -> Option<Self> {
        if links == 0 || links > 4096 || !bounded(start) || !bounded(end) {
            return None;
        }
        let points: Vec<Vec3> = (0..=links)
            .map(|i| start.lerp(end, i as f32 / links as f32))
            .collect();
        let mut pins = vec![None; points.len()];
        pins[0] = Some(start);
        Some(Self {
            previous: points.clone(),
            points,
            pins,
            segment: (end - start).length() / links as f32,
            damping: 0.02,
            wind: Vec3::ZERO,
            gravity_scale: 1.0,
            radius: 0.03,
            iterations: 16,
            filter: CollisionFilter::ALL,
        })
    }

    pub fn points(&self) -> &[Vec3] {
        &self.points
    }

    pub fn link_length(&self) -> f32 {
        self.segment
    }

    /// Holds a point at a position, which may move every tick.
    pub fn pin(&mut self, index: usize, position: Vec3) -> bool {
        if !bounded(position) {
            return false;
        }
        self.pins
            .get_mut(index)
            .map(|pin| *pin = Some(position))
            .is_some()
    }

    pub fn unpin(&mut self, index: usize) -> bool {
        self.pins.get_mut(index).map(|pin| *pin = None).is_some()
    }

    pub fn step(&mut self, world: &PhysicsWorld, capsules: &[ChainCapsule], seconds: f32) {
        if !(seconds.is_finite() && seconds > 0.0) {
            return;
        }
        let mut acceleration = world.gravity * self.gravity_scale + self.wind;
        if !bounded(acceleration) {
            acceleration = Vec3::ZERO;
        }
        let keep = 1.0 - self.damping.clamp(0.0, 1.0);
        for i in 0..self.points.len() {
            let current = self.points[i];
            let next = match self.pins[i] {
                Some(pin) => pin,
                None => {
                    current
                        + (current - self.previous[i]) * keep
                        + acceleration * (seconds * seconds)
                }
            };
            self.previous[i] = current;
            if bounded(next) {
                self.points[i] = next;
            }
        }
        for _ in 0..self.iterations.clamp(1, 256) {
            for i in 0..self.points.len() - 1 {
                let delta = self.points[i + 1] - self.points[i];
                let length = delta.length();
                let (a, b) = (self.pins[i].is_none(), self.pins[i + 1].is_none());
                if length < 1.0e-9 || !(a || b) {
                    continue;
                }
                let fix = delta * ((length - self.segment) / length);
                let share = if a && b { 0.5 } else { 1.0 };
                if a {
                    self.points[i] += fix * share;
                }
                if b {
                    self.points[i + 1] -= fix * share;
                }
            }
            self.collide(world, capsules);
        }
    }

    fn collide(&mut self, world: &PhysicsWorld, capsules: &[ChainCapsule]) {
        let radius = self.radius.max(0.0);
        let filter = QueryFilter::new(self.filter);
        for i in 0..self.points.len() {
            if self.pins[i].is_some() {
                continue;
            }
            let mut point = self.points[i];
            for capsule in capsules {
                let axis = capsule.to - capsule.from;
                let t = ((point - capsule.from).dot(axis) / axis.dot(axis).max(1.0e-12))
                    .clamp(0.0, 1.0);
                let center = capsule.from + axis * t;
                let offset = point - center;
                let reach = capsule.radius + radius;
                if offset.length() < reach {
                    point = center + offset.normalize_or(Vec3::Y) * reach;
                }
            }
            if let Some(near) = world.closest_point(point, radius, &filter) {
                point = near.position + near.normal * radius;
                // Contact friction.
                self.previous[i] = self.previous[i].lerp(point, 0.2);
            }
            if bounded(point) {
                self.points[i] = point;
            }
        }
    }
}
