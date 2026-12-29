//! Work after the solver: continuous collision, sleeping, events and hashing.

use super::*;

impl PhysicsWorld {
    /// Stops bodies that moved far compared to their size at the first
    /// surface they would have passed.
    pub(in crate::physics) fn sweep_fast_bodies(&mut self, owners: &[BodyId]) {
        let mut core = Vec::new();
        let mut scratch = Vec::new();
        let target = self.settings.contact_margin * 0.25;
        for &id in owners {
            let Some(body) = self.body(id).filter(|b| b.is_dynamic()) else {
                continue;
            };
            let delta = body.pose.transform_point(body.local_center)
                - body.previous.transform_point(body.local_center);
            let thickness = body
                .colliders
                .iter()
                .filter_map(|&c| self.collider(c))
                .map(|c| c.shape.thickness())
                .fold(f32::MAX, f32::min);
            if delta.length() <= thickness * 0.5 {
                continue;
            }
            let mut fraction = 1.0_f32;
            // Surfaces the shape already touches at the start of the tick.
            let mut touching = Vec::new();
            for &collider in &body.colliders {
                let Some(c) = self.collider(collider) else {
                    continue;
                };
                if c.kind != ColliderKind::Solid {
                    continue;
                }
                let start = body.previous.compose(c.local);
                let radius = contact::core_points(&c.shape, start, &mut core);
                let bounds = c.shape.aabb(start);
                let area = bounds.union(Aabb {
                    min: bounds.min + delta,
                    max: bounds.max + delta,
                });
                self.tree.query(area.inflated(target), |index| {
                    let Some(o) = self.colliders.at(index) else {
                        return;
                    };
                    if o.body == Some(id)
                        || o.kind != ColliderKind::Solid
                        || o.disabled
                        || o.one_way.is_some()
                        || !c.filter.matches(o.filter)
                        || (!body.desc.bullet && self.is_dynamic(o.body))
                        || self.joint_blocks(Some(id), o.body)
                    {
                        return;
                    }
                    let hit = cast_collider(&core, radius, o, delta, target, &mut scratch);
                    match hit {
                        Some(hit) if hit.t > 0.0 => fraction = fraction.min(hit.t),
                        Some(_) => touching.push((collider, index)),
                        None => {}
                    }
                });
            }
            // Contacts normally handle those, but a fast spin can defeat them.
            // Keeping a small ball at each collider's middle outside stops the
            // body from crossing while it stays free to slide and leave.
            let mut correction = delta * (fraction - 1.0);
            let mut inward = Vec::new();
            for (collider, index) in touching {
                let (Some(c), Some(o)) = (self.collider(collider), self.colliders.at(index)) else {
                    continue;
                };
                let start = body.previous.compose(c.local);
                contact::core_points(&c.shape, start, &mut core);
                let middle = core.iter().fold(Vec3::ZERO, |sum, &p| sum + p) / core.len() as f32;
                let local = body.previous.inverse_transform_point(middle);
                let travel = body.pose.transform_point(local) + correction - middle;
                let radius = c.shape.thickness() * 0.5;
                let Some(hit) = cast_collider(&[middle], radius, o, travel, target, &mut scratch)
                else {
                    continue;
                };
                let into = travel.dot(hit.normal);
                if into < 0.0 {
                    let blocked = hit.normal * (into * (1.0 - hit.t));
                    correction -= blocked;
                    inward.push(hit.normal);
                }
            }
            if correction != Vec3::ZERO {
                if let Some(body) = self.bodies.get_mut(id.slot()) {
                    body.pose.position += correction;
                    for normal in inward {
                        body.velocity -= normal * body.velocity.dot(normal).min(0.0);
                    }
                }
            }
        }
    }

    pub(in crate::physics) fn update_sleep(&mut self, seconds: f32) {
        let settings = self.settings;
        for (_, body) in self.bodies.iter_mut() {
            if !body.is_dynamic() || body.sleeping {
                continue;
            }
            let still = body.desc.can_sleep
                && body.velocity.length() <= settings.sleep_linear_speed
                && body.angular_velocity.length() <= settings.sleep_angular_speed;
            body.sleep_time = if still {
                body.sleep_time + seconds
            } else {
                0.0
            };
        }
        let mut islands = Islands::new(self.bodies.capacity());
        let mut restless = Vec::new();
        let mut link = |world: &Self, a: Option<BodyId>, b: Option<BodyId>| {
            let dynamic = |id: Option<BodyId>| world.is_dynamic(id).then_some(id).flatten();
            match (dynamic(a), dynamic(b)) {
                (Some(a), Some(b)) => islands.join(a.index(), b.index()),
                (Some(only), None) if world.is_active(b) => restless.push(only.index()),
                (None, Some(only)) if world.is_active(a) => restless.push(only.index()),
                _ => {}
            }
        };
        for contact in &self.contacts {
            let (a, b, _) = contact.key;
            let body = |id| self.collider(id).and_then(|c| c.body);
            link(self, body(a), body(b));
        }
        for (a, b) in self.joint_pairs() {
            link(self, Some(a), Some(b));
        }
        let mut awake = alloc::vec![false; self.bodies.capacity()];
        for (slot, body) in self.bodies.iter() {
            if body.is_dynamic() && !body.sleeping && body.sleep_time < settings.sleep_delay {
                awake[islands.root(slot.0 as usize)] = true;
            }
        }
        for index in restless {
            awake[islands.root(index)] = true;
        }
        for (slot, body) in self.bodies.iter_mut() {
            if body.is_dynamic() && !awake[islands.root(slot.0 as usize)] {
                body.sleeping = true;
                body.velocity = Vec3::ZERO;
                body.angular_velocity = Vec3::ZERO;
            }
        }
    }

    pub(in crate::physics) fn report_contacts(&mut self) {
        let mut current: Vec<(Touch, f32, f32)> = Vec::new();
        // Contacts are sorted, so manifolds of one pair are adjacent.
        for contact in self.contacts.iter().filter(|c| c.touching()) {
            let (a, b, _) = contact.key;
            let resting = !self.is_active(self.collider(a).and_then(|c| c.body))
                && !self.is_active(self.collider(b).and_then(|c| c.body));
            let (total, peak) = if resting {
                (0.0, 0.0)
            } else {
                (contact.impulses.total, contact.impulses.peak)
            };
            match current.last_mut() {
                Some(last) if (last.0.a, last.0.b) == (a, b) => {
                    last.1 += total;
                    last.2 = last.2.max(peak);
                }
                _ => current.push((
                    Touch {
                        a,
                        b,
                        position: contact.manifold.deepest().position,
                        normal: contact.manifold.normal,
                    },
                    total,
                    peak,
                )),
            }
        }
        let previous = core::mem::take(&mut self.touching);
        let mut old = previous.iter().peekable();
        let event = |t: &Touch, phase, impulse, max_impulse| ContactEvent {
            phase,
            a: t.a,
            b: t.b,
            position: t.position,
            normal: t.normal,
            impulse,
            max_impulse,
        };
        for (touch, total, peak) in &current {
            let key = (touch.a, touch.b);
            while let Some(gone) = old.next_if(|o| (o.a, o.b) < key) {
                self.contact_events
                    .push(event(gone, ContactPhase::Ended, 0.0, 0.0));
            }
            let phase = if old.next_if(|o| (o.a, o.b) == key).is_some() {
                ContactPhase::Persisted
            } else {
                ContactPhase::Started
            };
            self.contact_events.push(event(touch, phase, *total, *peak));
        }
        for gone in old {
            self.contact_events
                .push(event(gone, ContactPhase::Ended, 0.0, 0.0));
        }
        self.touching = current.into_iter().map(|c| c.0).collect();
    }

    pub(in crate::physics) fn report_triggers(&mut self) {
        let mut current = Vec::new();
        let mut core = Vec::new();
        let mut scratch = Vec::new();
        let moving = |c: &Collider| {
            c.body
                .and_then(|id| self.body(id))
                .is_some_and(|b| b.kind() != BodyKind::Static)
        };
        for (id, trigger) in self.colliders() {
            if trigger.kind != ColliderKind::Trigger || trigger.disabled {
                continue;
            }
            self.tree.query(trigger.bounds, |index| {
                let other = ColliderId::from_slot((index, self.colliders.generation(index)));
                let Some(o) = self.collider(other) else {
                    return;
                };
                if other == id
                    || o.disabled
                    || !(moving(o) || moving(trigger))
                    || (o.body.is_some() && o.body == trigger.body)
                    || !trigger.filter.matches(o.filter)
                    || !trigger.bounds.overlaps(o.bounds)
                {
                    return;
                }
                let (convex, target) = if o.shape.is_convex() {
                    (o, trigger)
                } else {
                    (trigger, o)
                };
                if !convex.shape.is_convex() {
                    return;
                }
                let radius = contact::core_points(&convex.shape, convex.world, &mut core);
                if core_overlaps(&core, radius, target, &mut scratch) {
                    current.push((id, other));
                }
            });
        }
        current.sort_unstable();
        let previous = core::mem::take(&mut self.overlapping);
        let mut old = previous.iter().copied().peekable();
        let event = |(trigger, other), phase| OverlapEvent {
            trigger,
            other,
            phase,
        };
        for &pair in &current {
            while let Some(gone) = old.next_if(|&o| o < pair) {
                self.trigger_events.push(event(gone, TriggerPhase::Exit));
            }
            let phase = if old.next_if_eq(&pair).is_some() {
                TriggerPhase::Stay
            } else {
                TriggerPhase::Enter
            };
            self.trigger_events.push(event(pair, phase));
        }
        self.trigger_events
            .extend(old.map(|gone| event(gone, TriggerPhase::Exit)));
        self.overlapping = current;
    }

    /// Ends the contacts and overlaps of a collider about to disappear.
    pub(in crate::physics) fn forget_collider(&mut self, id: ColliderId) {
        self.contacts.retain(|c| c.key.0 != id && c.key.1 != id);
        let events = &mut self.pending_contacts;
        self.touching.retain(|t| {
            let gone = t.a == id || t.b == id;
            if gone {
                events.push(ContactEvent {
                    phase: ContactPhase::Ended,
                    a: t.a,
                    b: t.b,
                    position: t.position,
                    normal: t.normal,
                    impulse: 0.0,
                    max_impulse: 0.0,
                });
            }
            !gone
        });
        let events = &mut self.pending_triggers;
        self.overlapping.retain(|&(trigger, other)| {
            let gone = trigger == id || other == id;
            if gone {
                events.push(OverlapEvent {
                    trigger,
                    other,
                    phase: TriggerPhase::Exit,
                });
            }
            !gone
        });
    }

    /// A hash of the simulation state, for comparing replays and snapshots.
    pub fn state_hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut mix = |value: u64| {
            for byte in value.to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        let vector = |mix: &mut dyn FnMut(u64), v: Vec3| {
            for c in v.to_array() {
                mix(u64::from(c.to_bits()));
            }
        };
        let pose = |mix: &mut dyn FnMut(u64), p: Pose| {
            vector(mix, p.position);
            let q = p.rotation;
            for c in [q.0, q.1, q.2, q.3] {
                mix(u64::from(c.to_bits()));
            }
        };
        for (id, body) in self.bodies() {
            mix(id.bits());
            pose(&mut mix, body.pose);
            vector(&mut mix, body.velocity);
            vector(&mut mix, body.angular_velocity);
            mix(u64::from(body.sleeping));
            mix(u64::from(body.sleep_time.to_bits()));
        }
        for (id, collider) in self.colliders() {
            mix(id.bits());
            pose(&mut mix, collider.world);
        }
        for contact in &self.contacts {
            mix(contact.key.0.bits());
            mix(contact.key.1.bits());
            for impulse in contact.impulses.normal {
                mix(u64::from(impulse.to_bits()));
            }
        }
        self.hash_joints(&mut mix);
        hash
    }
}
