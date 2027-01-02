//! Dynamic AABB tree with fattened leaves and height rotations.

use alloc::vec::Vec;

use super::{shape::LIMIT, Aabb};
use crate::Vec3;

pub(crate) const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Node {
    bounds: Aabb,
    parent: u32,
    left: u32,
    right: u32,
    height: i32,
    data: u32,
}

#[derive(Clone)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    free: Vec<u32>,
    root: u32,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            root: NONE,
        }
    }
}

fn clamp(bounds: Aabb) -> Aabb {
    let low = Vec3::ONE * -LIMIT;
    let high = Vec3::ONE * LIMIT;
    Aabb {
        min: bounds.min.max(low).min(high),
        max: bounds.max.max(low).min(high),
    }
}

fn area(bounds: Aabb) -> f32 {
    let Vec3(x, y, z) = bounds.size();
    // Huge boxes would overflow to infinity and poison the cost comparison.
    (x * y + y * z + z * x).min(1.0e37)
}

fn contains(outer: Aabb, inner: Aabb) -> bool {
    outer.contains(inner.min) && outer.contains(inner.max)
}

impl Tree {
    pub fn insert(&mut self, bounds: Aabb, margin: f32, data: u32) -> u32 {
        let leaf = self.allocate(Node {
            bounds: clamp(bounds.inflated(margin)),
            parent: NONE,
            left: NONE,
            right: NONE,
            height: 0,
            data,
        });
        self.insert_leaf(leaf);
        leaf
    }

    pub fn remove(&mut self, leaf: u32) {
        self.remove_leaf(leaf);
        self.free.push(leaf);
    }

    /// Reinserts only when the box leaves its fattened bounds, or those became
    /// far larger than needed.
    pub fn update(&mut self, leaf: u32, bounds: Aabb, margin: f32, motion: Vec3) {
        let bounds = clamp(bounds);
        let swept = clamp(bounds.union(Aabb {
            min: bounds.min + motion,
            max: bounds.max + motion,
        }));
        let fat = self.nodes[leaf as usize].bounds;
        if contains(fat, swept) && contains(clamp(swept.inflated(margin * 8.0)), fat) {
            return;
        }
        self.remove_leaf(leaf);
        self.nodes[leaf as usize].bounds = clamp(swept.inflated(margin));
        self.insert_leaf(leaf);
    }

    /// Visits the data of leaves whose fat box touches `area`, in tree order.
    pub fn query(&self, area: Aabb, mut visit: impl FnMut(u32)) {
        if self.root == NONE {
            return;
        }
        let area = clamp(area);
        let mut stack = Stack::new(self.root);
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index as usize];
            if !node.bounds.overlaps(area) {
                continue;
            }
            if node.left == NONE {
                visit(node.data);
            } else {
                stack.push(node.left);
                stack.push(node.right);
            }
        }
    }

    /// Visits leaves along `from + delta * t` for `t` in `0..=limit`, with
    /// boxes grown by `half`. The callback returns the new limit.
    pub fn sweep(
        &self,
        from: Vec3,
        delta: Vec3,
        half: Vec3,
        mut visit: impl FnMut(u32, f32) -> f32,
    ) {
        if self.root == NONE || !from.is_finite() || !delta.is_finite() {
            return;
        }
        let mut limit = 1.0_f32;
        let mut stack = Stack::new(self.root);
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index as usize];
            if !reaches(node.bounds.expanded(half), from, delta, limit) {
                continue;
            }
            if node.left == NONE {
                limit = limit.min(visit(node.data, limit));
            } else {
                stack.push(node.left);
                stack.push(node.right);
            }
        }
    }

    /// Visits leaves whose fat box is within `limit` of `point`, nearer
    /// subtrees first. The callback returns the new limit.
    pub fn nearest(&self, point: Vec3, limit: f32, mut visit: impl FnMut(u32, f32) -> f32) {
        if self.root == NONE || !point.is_finite() {
            return;
        }
        // Squared, which orders the same without a square root per box. A hair
        // wider than the limit, so rounding cannot drop an equal distance.
        let square = |limit: f32| limit * limit * 1.000_001;
        let away = |index: u32| {
            let bounds = self.nodes[index as usize].bounds;
            let gap = bounds.closest_point(point) - point;
            gap.dot(gap)
        };
        let mut limit = limit;
        let mut within = square(limit);
        let mut stack = Stack::new(self.root);
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index as usize];
            if node.left == NONE {
                if away(index) <= within {
                    limit = limit.min(visit(node.data, limit));
                    within = square(limit);
                }
                continue;
            }
            let (left, right) = (away(node.left), away(node.right));
            let ordered = if left < right {
                [(node.right, right), (node.left, left)]
            } else {
                [(node.left, left), (node.right, right)]
            };
            for (child, distance) in ordered {
                if distance <= within {
                    stack.push(child);
                }
            }
        }
    }

    #[cfg(test)]
    pub fn height(&self) -> i32 {
        if self.root == NONE {
            0
        } else {
            self.nodes[self.root as usize].height
        }
    }

    fn allocate(&mut self, node: Node) -> u32 {
        if let Some(index) = self.free.pop() {
            self.nodes[index as usize] = node;
            index
        } else {
            self.nodes.push(node);
            (self.nodes.len() - 1) as u32
        }
    }

    fn insert_leaf(&mut self, leaf: u32) {
        if self.root == NONE {
            self.root = leaf;
            self.nodes[leaf as usize].parent = NONE;
            return;
        }
        let bounds = self.nodes[leaf as usize].bounds;
        let mut index = self.root;
        while self.nodes[index as usize].left != NONE {
            let node = self.nodes[index as usize];
            let current = area(node.bounds);
            let combined = area(node.bounds.union(bounds));
            let here = 2.0 * combined;
            let inherited = 2.0 * (combined - current);
            let descend = |child: u32| {
                let child = &self.nodes[child as usize];
                let grown = area(child.bounds.union(bounds));
                if child.left == NONE {
                    grown + inherited
                } else {
                    grown - area(child.bounds) + inherited
                }
            };
            let (left, right) = (descend(node.left), descend(node.right));
            if here < left && here < right {
                break;
            }
            index = if left < right { node.left } else { node.right };
        }
        let sibling = index;
        let above = self.nodes[sibling as usize].parent;
        let parent = self.allocate(Node {
            bounds: self.nodes[sibling as usize].bounds.union(bounds),
            parent: above,
            left: sibling,
            right: leaf,
            height: self.nodes[sibling as usize].height + 1,
            data: 0,
        });
        self.nodes[sibling as usize].parent = parent;
        self.nodes[leaf as usize].parent = parent;
        self.replace_child(above, sibling, parent);
        self.refit(parent);
    }

    fn remove_leaf(&mut self, leaf: u32) {
        if leaf == self.root {
            self.root = NONE;
            return;
        }
        let parent = self.nodes[leaf as usize].parent;
        let node = self.nodes[parent as usize];
        let sibling = if node.left == leaf {
            node.right
        } else {
            node.left
        };
        self.nodes[sibling as usize].parent = node.parent;
        self.replace_child(node.parent, parent, sibling);
        self.free.push(parent);
        self.refit(node.parent);
    }

    fn replace_child(&mut self, parent: u32, old: u32, new: u32) {
        if parent == NONE {
            self.root = new;
        } else if self.nodes[parent as usize].left == old {
            self.nodes[parent as usize].left = new;
        } else {
            self.nodes[parent as usize].right = new;
        }
    }

    fn refit(&mut self, mut index: u32) {
        while index != NONE {
            self.recompute(index);
            index = self.balance(index);
            index = self.nodes[index as usize].parent;
        }
    }

    fn recompute(&mut self, index: u32) {
        let node = self.nodes[index as usize];
        let (left, right) = (
            self.nodes[node.left as usize],
            self.nodes[node.right as usize],
        );
        self.nodes[index as usize].bounds = left.bounds.union(right.bounds);
        self.nodes[index as usize].height = 1 + left.height.max(right.height);
    }

    /// Rotates the taller child above `a` when the heights differ by two.
    fn balance(&mut self, a: u32) -> u32 {
        let node = self.nodes[a as usize];
        if node.left == NONE || node.height < 2 {
            return a;
        }
        let difference =
            self.nodes[node.right as usize].height - self.nodes[node.left as usize].height;
        if (-1..=1).contains(&difference) {
            return a;
        }
        let raised = if difference > 0 {
            node.right
        } else {
            node.left
        };
        let child = self.nodes[raised as usize];
        let (keep, give) =
            if self.nodes[child.left as usize].height > self.nodes[child.right as usize].height {
                (child.left, child.right)
            } else {
                (child.right, child.left)
            };
        self.nodes[raised as usize] = Node {
            left: a,
            right: keep,
            parent: node.parent,
            ..child
        };
        self.replace_child(node.parent, a, raised);
        self.nodes[a as usize].parent = raised;
        self.replace_child(a, raised, give);
        self.nodes[give as usize].parent = a;
        self.recompute(a);
        self.recompute(raised);
        raised
    }
}

/// Inline traversal stack that spills only for degenerate trees.
struct Stack {
    inline: [u32; 64],
    len: usize,
    spill: Vec<u32>,
}

impl Stack {
    fn new(root: u32) -> Self {
        let mut inline = [NONE; 64];
        inline[0] = root;
        Self {
            inline,
            len: 1,
            spill: Vec::new(),
        }
    }

    fn push(&mut self, value: u32) {
        if self.len < 64 {
            self.inline[self.len] = value;
            self.len += 1;
        } else {
            self.spill.push(value);
        }
    }

    fn pop(&mut self) -> Option<u32> {
        self.spill.pop().or_else(|| {
            self.len.checked_sub(1).map(|len| {
                self.len = len;
                self.inline[len]
            })
        })
    }
}

fn reaches(bounds: Aabb, from: Vec3, delta: Vec3, limit: f32) -> bool {
    entry(bounds, from, delta, limit).is_some()
}

/// Where `from + delta * t` enters the box, for `t` in `0..=limit`.
pub(crate) fn entry(bounds: Aabb, from: Vec3, delta: Vec3, limit: f32) -> Option<f32> {
    let mut entry = 0.0_f32;
    let mut exit = limit;
    for axis in 0..3 {
        let start = from.component(axis);
        let movement = delta.component(axis);
        let (min, max) = (bounds.min.component(axis), bounds.max.component(axis));
        if movement == 0.0 {
            if start < min || start > max {
                return None;
            }
        } else {
            let near = (min - start) / movement;
            let far = (max - start) / movement;
            entry = entry.max(near.min(far));
            exit = exit.min(near.max(far));
        }
    }
    (entry <= exit).then_some(entry)
}
