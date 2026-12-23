use alloc::vec::Vec;

use crate::{Mat4, Quat, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub fn matrix(self) -> Mat4 {
        Mat4::translation(self.translation) * self.rotation.matrix() * Mat4::scale(self.scale)
    }

    pub fn interpolate(self, other: Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub time: f32,
    pub transform: Transform,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub parent: Option<usize>,
    pub bind_local: Transform,
    pub inverse_bind: Mat4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigError {
    ParentOrder,
    InvalidKeyframes,
    TrackCount,
}

pub struct Rig {
    joints: Vec<Joint>,
}

impl Rig {
    pub(crate) fn resident_bytes(&self) -> usize {
        self.joints.capacity() * core::mem::size_of::<Joint>()
    }

    /// Joints appear in parent-first order.
    pub fn new(joints: Vec<Joint>) -> Result<Self, RigError> {
        if joints
            .iter()
            .enumerate()
            .any(|(index, joint)| joint.parent.is_some_and(|parent| parent >= index))
        {
            return Err(RigError::ParentOrder);
        }
        Ok(Self { joints })
    }

    pub fn joint_count(&self) -> usize {
        self.joints.len()
    }

    /// Samples object-space deformation matrices, reusing the caller's buffer.
    pub fn sample(
        &self,
        clip: Option<&AnimationClip>,
        seconds: f32,
        palette: &mut Vec<Mat4>,
    ) -> Result<(), RigError> {
        if clip.is_some_and(|clip| clip.tracks.len() != self.joints.len()) {
            return Err(RigError::TrackCount);
        }
        palette.clear();
        palette.reserve(self.joints.len());
        let time = clip.map_or(0.0, |clip| clip.sample_time(seconds));
        for (index, joint) in self.joints.iter().enumerate() {
            let local = clip
                .and_then(|clip| clip.track_transform(index, time))
                .unwrap_or(joint.bind_local)
                .matrix();
            let world = joint
                .parent
                .map_or(Mat4::IDENTITY, |parent| palette[parent])
                * local;
            palette.push(world);
        }
        for (matrix, joint) in palette.iter_mut().zip(&self.joints) {
            *matrix = *matrix * joint.inverse_bind;
        }
        Ok(())
    }
}

pub struct AnimationClip {
    tracks: Vec<Vec<Keyframe>>,
    duration: f32,
    looping: bool,
}

impl AnimationClip {
    pub(crate) fn resident_bytes(&self) -> usize {
        self.tracks.capacity() * core::mem::size_of::<Vec<Keyframe>>()
            + self
                .tracks
                .iter()
                .map(|track| track.capacity() * core::mem::size_of::<Keyframe>())
                .sum::<usize>()
    }

    /// One track per joint. Empty tracks use the rig's bind pose.
    pub fn new(tracks: Vec<Vec<Keyframe>>, duration: f32, looping: bool) -> Result<Self, RigError> {
        if !duration.is_finite()
            || duration < 0.0
            || tracks.iter().any(|track| {
                track
                    .iter()
                    .any(|key| !key.time.is_finite() || key.time < 0.0 || key.time > duration)
                    || track.windows(2).any(|pair| pair[0].time >= pair[1].time)
            })
        {
            return Err(RigError::InvalidKeyframes);
        }
        Ok(Self {
            tracks,
            duration,
            looping,
        })
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    fn sample_time(&self, seconds: f32) -> f32 {
        if !seconds.is_finite() || self.duration == 0.0 {
            return 0.0;
        }
        if self.looping {
            let remainder = seconds % self.duration;
            if remainder < 0.0 {
                remainder + self.duration
            } else {
                remainder
            }
        } else {
            seconds.clamp(0.0, self.duration)
        }
    }

    fn track_transform(&self, joint: usize, seconds: f32) -> Option<Transform> {
        let track = &self.tracks[joint];
        let first = track.first()?;
        let upper = track.partition_point(|key| key.time <= seconds);
        if upper == 0 {
            return Some(first.transform);
        }
        let start = track[upper - 1];
        let Some(end) = track.get(upper) else {
            return Some(start.transform);
        };
        Some(start.transform.interpolate(
            end.transform,
            (seconds - start.time) / (end.time - start.time),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinWeights {
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

impl SkinWeights {
    pub(crate) fn deform(
        self,
        position: Vec3,
        normal: Vec3,
        palette: &[Mat4],
        normal_matrices: &[Mat4],
    ) -> (Vec3, Vec3) {
        let mut result_position = Vec3::ZERO;
        let mut result_normal = Vec3::ZERO;
        let mut total = 0.0;
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if weight <= 0.0 || !weight.is_finite() {
                continue;
            }
            if let Some(matrix) = palette.get(joint as usize) {
                result_position += matrix.transform_point(position) * weight;
                result_normal += normal_matrices[joint as usize].transform_vector(normal) * weight;
                total += weight;
            }
        }
        if total > 0.0 {
            (result_position / total, result_normal / total)
        } else {
            (position, normal)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn animation_hierarchy_and_inverse_bind_move_vertices() {
        let rig = Rig::new(vec![
            Joint {
                parent: None,
                bind_local: Transform::default(),
                inverse_bind: Mat4::IDENTITY,
            },
            Joint {
                parent: Some(0),
                bind_local: Transform {
                    translation: Vec3::X,
                    ..Transform::default()
                },
                inverse_bind: Mat4::translation(-Vec3::X),
            },
        ])
        .unwrap();
        let clip = AnimationClip::new(
            vec![
                vec![
                    Keyframe {
                        time: 0.0,
                        transform: Transform::default(),
                    },
                    Keyframe {
                        time: 1.0,
                        transform: Transform {
                            translation: Vec3::Y,
                            ..Transform::default()
                        },
                    },
                ],
                Vec::new(),
            ],
            1.0,
            true,
        )
        .unwrap();
        let mut palette = Vec::new();
        rig.sample(Some(&clip), 1.5, &mut palette).unwrap();
        let normals: Vec<Mat4> = palette.iter().copied().map(Mat4::normal_matrix).collect();
        let skin = SkinWeights {
            joints: [1, 0, 0, 0],
            weights: [2.0, 0.0, 0.0, 0.0],
        };
        let (point, normal) = skin.deform(Vec3::X, Vec3::Z, &palette, &normals);
        assert_eq!(point, Vec3(1.0, 0.5, 0.0));
        assert_eq!(normal, Vec3::Z);
    }

    #[test]
    fn rotation_interpolation_rotates_about_shortest_arc() {
        let rotation = Quat::from_axis_angle(Vec3::Y, core::f32::consts::FRAC_PI_2);
        let forward = Quat::IDENTITY
            .slerp(rotation, 0.5)
            .matrix()
            .transform_vector(Vec3::Z);
        assert!((forward.0 - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.00001);
        assert!((forward.2 - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.00001);
    }
}
