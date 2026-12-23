use super::{Interpolation, Model, Property, Result, Track};
use crate::{Aabb, Mat4, Material, MeshInstance, Quat, SceneBuilder, Transform};
use alloc::{sync::Arc, vec, vec::Vec};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    Once,
    #[default]
    Loop,
    PingPong,
}

fn wrap(x: f32, period: f32) -> f32 {
    let value = x % period;
    if value < 0. {
        value + period
    } else {
        value
    }
}
impl Repeat {
    fn time(self, seconds: f32, duration: f32) -> f32 {
        if duration <= 0. {
            return 0.;
        }
        match self {
            Self::Once => seconds.clamp(0., duration),
            Self::Loop => wrap(seconds, duration),
            Self::PingPong => {
                let t = wrap(seconds, 2. * duration);
                if t > duration {
                    2. * duration - t
                } else {
                    t
                }
            }
        }
    }
}
fn quat(v: [f32; 4]) -> Quat {
    Quat(v[0], v[1], v[2], v[3]).normalized()
}
impl Track {
    fn group(&self, seconds: f32, index: usize, groups: usize) -> [f32; 4] {
        let upper = self.times.partition_point(|&t| t <= seconds);
        let a = upper.saturating_sub(1);
        let b = upper.min(self.times.len() - 1);
        let cubic = self.interpolation == Interpolation::CubicSpline;
        let offset = |index| if cubic { 3 * index + 1 } else { index };
        let at = |sample| self.values[sample * groups + index];
        let start = at(offset(a));
        let end = at(offset(b));
        let dt = self.times[b] - self.times[a];
        if a == b || self.interpolation == Interpolation::Step {
            start
        } else {
            let t = (seconds - self.times[a]) / dt;
            if cubic {
                // glTF cubic tangents are derivatives per second, not per key.
                let out = at(offset(a) + 1);
                let input = at(offset(b) - 1);
                let t2 = t * t;
                let t3 = t2 * t;
                core::array::from_fn(|i| {
                    (2. * t3 - 3. * t2 + 1.) * start[i]
                        + (t3 - 2. * t2 + t) * dt * out[i]
                        + (-2. * t3 + 3. * t2) * end[i]
                        + (t3 - t2) * dt * input[i]
                })
            } else if self.property == Property::Rotation {
                let Quat(x, y, z, w) = quat(start).slerp(quat(end), t);
                [x, y, z, w]
            } else {
                core::array::from_fn(|i| start[i] + (end[i] - start[i]) * t)
            }
        }
    }
    pub(super) fn sample(&self, seconds: f32, target: &mut Transform) {
        let value = self.group(seconds, 0, 1);
        let xyz = [value[0], value[1], value[2]].into();
        match self.property {
            Property::Translation => target.translation = xyz,
            Property::Scale => target.scale = xyz,
            Property::Rotation => target.rotation = quat(value),
            Property::Weights => unreachable!("shape keys use a separate pose buffer"),
        }
    }
}

/// Advances on explicit game time. No wall clock, file access, or per-frame
/// heap allocations. A cross-fade blends from a snapshot of the current pose.
pub struct Animator {
    model: Arc<Model>,
    current: Option<usize>,
    duration: f32,
    cursor: f32,
    speed: f32,
    repeat: Repeat,
    playing: bool,
    fade_time: f32,
    fade_duration: f32,
    source: Vec<Transform>,
    weights: Vec<f32>,
    source_weights: Vec<f32>,
    local: Vec<Transform>,
    world: Vec<Mat4>,
    palettes: Vec<Vec<Mat4>>,
}
impl Animator {
    pub fn new(model: Arc<Model>) -> Self {
        let n = model.nodes.len();
        let palettes = model
            .skins
            .iter()
            .map(|s| vec![Mat4::IDENTITY; s.joints.len()])
            .collect();
        let mut player = Self {
            weights: model.rest_weights.clone(),
            source_weights: model.rest_weights.clone(),
            model,
            current: None,
            duration: 0.,
            cursor: 0.,
            speed: 1.,
            repeat: Repeat::Loop,
            playing: false,
            fade_time: 0.,
            fade_duration: 0.,
            source: vec![Transform::default(); n],
            local: vec![Transform::default(); n],
            world: vec![Mat4::IDENTITY; n],
            palettes,
        };
        player.pose();
        player
    }
    pub fn model(&self) -> &Model {
        &self.model
    }
    pub fn clip_index(&self) -> Option<usize> {
        self.current
    }
    pub fn duration(&self) -> f32 {
        self.duration
    }
    pub fn position(&self) -> f32 {
        self.repeat.time(self.cursor, self.duration)
    }
    pub fn playing(&self) -> bool {
        self.playing
    }
    pub fn repeat(&self) -> Repeat {
        self.repeat
    }
    pub fn speed(&self) -> f32 {
        self.speed
    }
    pub fn set_speed(&mut self, speed: f32) -> Result<()> {
        if !speed.is_finite() {
            return Err("invalid playback speed");
        }
        self.speed = speed;
        Ok(())
    }
    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
        self.pose()
    }
    pub fn pause(&mut self) {
        self.playing = false;
    }
    pub fn resume(&mut self) {
        self.playing = self.current.is_some();
    }
    /// Stop playback and restore the authored bind pose.
    pub fn stop(&mut self) {
        self.current = None;
        self.playing = false;
        self.cursor = 0.;
        self.duration = 0.;
        self.fade_duration = 0.;
        self.pose();
    }
    pub fn play(&mut self, name: &str) -> Result<()> {
        let i = self
            .model
            .clips
            .iter()
            .position(|c| c.name == name)
            .ok_or("unknown animation clip")?;
        self.play_index(i)
    }
    pub fn play_index(&mut self, index: usize) -> Result<()> {
        self.cross_fade(index, 0.)
    }
    pub fn cross_fade(&mut self, index: usize, seconds: f32) -> Result<()> {
        if !seconds.is_finite() || seconds < 0. {
            return Err("invalid cross-fade duration");
        }
        let clip = self
            .model
            .clips
            .get(index)
            .ok_or("unknown animation clip")?;
        if seconds > 0. {
            self.source.copy_from_slice(&self.local);
            self.source_weights.copy_from_slice(&self.weights);
        }
        self.fade_time = 0.;
        self.fade_duration = seconds;
        self.duration = clip.duration();
        self.current = Some(index);
        self.cursor = if self.speed < 0. { self.duration } else { 0. };
        self.playing = true;
        self.pose();
        Ok(())
    }
    /// Absolute clip time, independent of speed. Seeking finishes a cross-fade.
    pub fn seek(&mut self, seconds: f32) -> Result<()> {
        if !seconds.is_finite() {
            return Err("invalid animation time");
        }
        self.cursor = seconds;
        self.fade_duration = 0.;
        self.pose();
        Ok(())
    }
    pub fn update(&mut self, dt: f32) -> Result<()> {
        if !dt.is_finite() || dt < 0. {
            return Err("invalid animation delta");
        }
        if !self.playing {
            return Ok(());
        }
        let time = self.cursor + dt * self.speed;
        if !time.is_finite() {
            return Err("animation time overflow");
        }
        self.fade_time = (self.fade_time + dt).min(self.fade_duration);
        self.cursor = match self.repeat {
            Repeat::Once => time.clamp(0., self.duration),
            Repeat::Loop if self.duration > 0. => wrap(time, self.duration),
            Repeat::PingPong if self.duration > 0. => wrap(time, 2. * self.duration),
            _ => 0.,
        };
        if self.repeat == Repeat::Once
            && self.fade_time >= self.fade_duration
            && ((self.speed > 0. && self.cursor >= self.duration)
                || (self.speed < 0. && self.cursor <= 0.))
        {
            self.playing = false;
        }
        self.pose();
        Ok(())
    }
    /// Current node transforms can drive attachments such as audio emitters.
    pub fn transforms(&self) -> &[Mat4] {
        &self.world
    }
    pub fn pose_local(&self) -> &[Transform] {
        &self.local
    }
    pub fn palette(&self, skin: usize) -> Option<&[Mat4]> {
        self.palettes.get(skin).map(Vec::as_slice)
    }
    /// Current shape key weights, in Blender's exported target order.
    pub fn morph_weights(&self, node: usize) -> &[f32] {
        &self.weights[self.model.weight_range(node)]
    }
    /// Override the current pose, e.g. after update for a procedural expression.
    /// Seeking or evaluating the next animation pose restores authored values.
    pub fn set_morph_weights(&mut self, node: usize, values: &[f32]) -> Result<()> {
        let range = self.model.weight_range(node);
        if range.is_empty() || values.len() != range.len() || values.iter().any(|v| !v.is_finite())
        {
            return Err("invalid shape key target or weights");
        }
        self.weights[range].copy_from_slice(values);
        Ok(())
    }
    fn pose(&mut self) {
        let time = self.position();
        self.weights.copy_from_slice(&self.model.rest_weights);
        for (local, node) in self.local.iter_mut().zip(&self.model.nodes) {
            *local = node.local();
        }
        if let Some(index) = self.current {
            for track in &self.model.clips[index].tracks {
                if track.property == Property::Weights {
                    let values = &mut self.weights[self.model.weight_range(track.node)];
                    let groups = values.len().div_ceil(4);
                    for (i, out) in values.chunks_mut(4).enumerate() {
                        out.copy_from_slice(&track.group(time, i, groups)[..out.len()]);
                    }
                } else {
                    track.sample(time, &mut self.local[track.node]);
                }
            }
        }
        let fade = self.fade_time < self.fade_duration;
        if fade {
            let amount = self.fade_time / self.fade_duration;
            for (value, &from) in self.weights.iter_mut().zip(&self.source_weights) {
                *value = from + (*value - from) * amount;
            }
        }
        for (i, node) in self.model.nodes.iter().enumerate() {
            if fade {
                self.local[i] =
                    self.source[i].interpolate(self.local[i], self.fade_time / self.fade_duration);
            }
            self.world[i] =
                node.parent.map_or(Mat4::IDENTITY, |p| self.world[p]) * self.local[i].matrix();
        }
        for (palette, skin) in self.palettes.iter_mut().zip(&self.model.skins) {
            for ((dst, &joint), &bind) in
                palette.iter_mut().zip(&skin.joints).zip(&skin.inverse_bind)
            {
                *dst = self.world[joint] * Mat4::from_cols_array(bind);
            }
        }
    }
    /// Tight model-space bounds of referenced vertices in the current pose.
    /// Includes weighted joints. Query when framing a camera, not per draw.
    pub fn posed_bounds(&self) -> Aabb {
        Aabb::from_points(self.positions()).expect("validated model")
    }
    fn positions(&self) -> impl Iterator<Item = crate::Vec3> + '_ {
        self.model.parts.iter().flat_map(|part| {
            part.mesh.posed_positions(
                self.world[part.node],
                part.skin.and_then(|i| self.palette(i)),
                self.morph_weights(part.node),
            )
        })
    }
    /// Center every referenced vertex of this pose inside a sphere of the
    /// requested radius. The result remains valid at every camera angle.
    pub fn fit_pose(&self, radius: f32) -> Mat4 {
        let center = self.posed_bounds().center();
        let r = self
            .positions()
            .map(|pos| (pos - center).length())
            .fold(0.0, f32::max);
        Mat4::scale(crate::Vec3::ONE * (radius / r.max(1e-6))) * Mat4::translation(-center)
    }
    pub fn submit(&self, builder: &mut SceneBuilder, root: Mat4) {
        for part in &self.model.parts {
            let m = &part.material;
            // Joint matrices already include the mesh-to-world transform.
            let (world, palette) = match part.skin {
                Some(skin) => (root, Some(self.palettes[skin].as_slice())),
                None => (root * self.world[part.node], None),
            };
            let material = Material::new(m.albedo.into(), m.roughness, m.metallic, 0.);
            let mut draw = MeshInstance::new(&part.mesh, world, material);
            draw.palette = palette;
            draw.morph_weights = self.morph_weights(part.node);
            draw.mapped = m.mapped != 0;
            draw.uv_rect = (m.mapped > 1).then_some(m.rect);
            draw.clamp_uv = matches!(m.mapped, 3 | 5);
            draw.packed_ao = m.mapped >= 4;
            draw.emission = m.emission.into();
            draw.alpha_cutoff = m.alpha_cutoff;
            builder.submit(draw);
        }
    }
    /// Unique instance buffers. Count model().resident_bytes() once per shared model.
    pub fn resident_bytes(&self) -> usize {
        (self.source.capacity() + self.local.capacity()) * size_of::<Transform>()
            + (self.source_weights.capacity() + self.weights.capacity()) * size_of::<f32>()
            + (self.world.capacity() + self.palettes.iter().map(Vec::capacity).sum::<usize>())
                * size_of::<Mat4>()
            + self.palettes.capacity() * size_of::<Vec<Mat4>>()
    }
}
