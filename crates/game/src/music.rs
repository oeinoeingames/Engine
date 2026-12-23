//! An original 120 BPM arrangement generated in short blocks on the game thread.
//! The real-time callback only reads the prefilled ring and immutable one-shots.
use crate::{Audio, Config, Screen, Snapshot, RATE};
use alloc::{vec, vec::Vec};
use core::f32::consts::TAU;
use engine::audio::{
    AudioControl, AudioRenderer, Bus, ClipId, Emitter, Mixer, Playback, Spatial, MUSIC_CAPACITY,
};

const HZ: f32 = RATE as f32;
const BLOCK: usize = 1024;

fn wave(cycles: f32) -> f32 {
    libm::sinf(TAU * cycles)
}
fn bell(freq: f32, seconds: f32) -> Vec<f32> {
    let mut pcm = Vec::with_capacity((seconds * HZ) as usize * 2);
    for i in 0..(seconds * HZ) as usize {
        let t = i as f32 / HZ;
        let envelope = (1.0 - t / seconds).powi2() * (t * 500.0).min(1.0);
        let x = (wave(t * freq) + 0.35 * wave(t * freq * 2.01) + 0.15 * wave(t * freq * 3.0))
            * envelope
            * 0.32;
        pcm.extend_from_slice(&[x, x]);
    }
    pcm
}
trait Square {
    fn powi2(self) -> Self;
}
impl Square for f32 {
    fn powi2(self) -> Self {
        self * self
    }
}
fn env(t: f32, d: f32) -> f32 {
    (1.0 - t / d).max(0.0).powi2() * (t * 800.0).min(1.0)
}

const ROOT: [f32; 8] = [
    55., 43.65353, 65.406395, 48.99943, 55., 43.65353, 65.406395, 61.73541,
];
const ARP: [f32; 16] = [
    4., 6., 8., 12., 9., 8., 6., 4., 8., 6., 4., 3., 4., 6., 8., 9.,
];
fn synth(sample: u64, beat: u64, duration: u64) -> [f32; 2] {
    let bar = sample / (beat * 4);
    let drum = (sample / beat) % 4;
    let tick = sample % (beat * 4);
    let t = tick as f32 / HZ;
    let kick_t = (tick % beat) as f32 / HZ;
    let half = beat / 2;
    let eighth_t = (tick % half) as f32 / HZ;
    let step = (sample / half) as usize;
    let root = ROOT[bar as usize % 8];
    let mut n = (sample as u32).wrapping_mul(0x9e3779b9);
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    let noise = (n as i32) as f32 / 2147483648.0;
    let pad_env = (t * 6.).min(1.) * ((beat * 4 - tick) as f32 / 4500.).min(1.);
    let pad = 0.054
        * pad_env
        * (wave(2. * root * t) + wave(3. * root * t) + 0.5 * wave(4.005 * root * t));
    let length = half as f32 / HZ;
    let pitch = root * ARP[step % 16];
    let lead = (wave(pitch * eighth_t) + 0.38 * wave(2.0 * pitch * eighth_t))
        * env(eighth_t, length)
        * 0.155;
    let bass = 0.2
        * (wave(root * kick_t) + 0.29 * wave(root * 2. * kick_t))
        * env(kick_t, beat as f32 / HZ);
    let kick =
        0.47 * wave(49. * kick_t + 2.7 * (1. - libm::expf(-40. * kick_t))) * env(kick_t, 0.21);
    let snare = if drum % 2 == 1 {
        (0.17 * noise + 0.1 * wave(190. * kick_t)) * env(kick_t, 0.16)
    } else {
        0.
    };
    let hats = noise * env(eighth_t, if step % 2 == 1 { 0.11 } else { 0.042 }) * 0.059;
    let drums = if bar == 0 {
        kick * 0.6
    } else {
        kick + snare + hats + bass
    };
    let gain = ((duration - sample) as f32 / HZ).min(1.);
    let ping = if step.is_multiple_of(2) { 0.75 } else { 1. };
    [
        (drums + pad + lead * ping) * gain,
        (drums + pad + lead * (1.75 - ping)) * gain,
    ]
}

pub struct Sound<'a> {
    control: AudioControl,
    profile: Audio,
    hits: [ClipId; 4],
    speaker: Option<[ClipId; 2]>,
    duration: u64,
    beat: u64,
    source: Option<crate::stream::Music<'a>>,
    block: Vec<f32>,
    offset: usize,
    valid: usize,
    written: u64,
    next_ping: u64,
    generation: u32,
    prime_until: u64,
    awaiting_prime: bool,
    finished: bool,
    wall: Option<bool>,
    pub rejected: u64,
    pub io_error: bool,
}
impl<'a> Sound<'a> {
    pub fn resident_bytes(&self) -> usize {
        self.control.resident_bytes()
            + self.block.capacity() * size_of::<f32>()
            + if matches!(self.source, Some(crate::stream::Music::Streamed { .. })) {
                crate::PCM_BLOCK_BYTES + 4
            } else {
                0
            }
    }

    pub fn new(
        config: &Config,
        duration: u64,
        beat: u64,
        source: Option<crate::stream::Music<'a>>,
    ) -> (Self, AudioRenderer) {
        let mut mixer = Mixer::new(config.audio.into());
        let hits =
            [440., 554.365, 659.255, 880.].map(|hz| mixer.add_clip(bell(hz, 0.115)).unwrap());
        let speaker = (config.audio == Audio::Spatial).then(|| {
            [
                mixer.add_clip(bell(1318.51, 0.375)).unwrap(),
                mixer.add_clip(bell(987.77, 0.19)).unwrap(),
            ]
        });
        let (mut control, renderer) = mixer.split();
        control.set_volume(config.volume);
        control.set_paused(true);
        (
            Self {
                control,
                profile: config.audio,
                hits,
                speaker,
                duration,
                beat,
                source,
                block: vec![0.; BLOCK * 2],
                offset: 0,
                valid: 0,
                written: 0,
                next_ping: 0,
                generation: 0,
                prime_until: 0,
                awaiting_prime: false,
                finished: false,
                wall: None,
                rejected: 0,
                io_error: false,
            },
            renderer,
        )
    }
    fn accepted(&mut self, ok: bool) {
        if !ok {
            self.rejected += 1
        }
    }
    pub fn playback(&self) -> Option<Playback> {
        self.control
            .playback()
            .filter(|p| p.generation == self.generation && !p.paused)
    }
    pub fn underruns(&self) -> u64 {
        self.control.underrun_frames()
    }
    pub fn hit(&mut self, lane: u8, sample: u64) {
        let ok = self.control.schedule(
            self.hits[lane as usize],
            sample,
            Bus::Effects,
            0.65,
            lane as f32 / 5. - 0.3,
        );
        self.accepted(ok);
    }
    pub fn transition(&mut self, from: Screen, to: Screen, sample: u64) {
        if from == to {
            return;
        }
        let paused = self.control.set_paused(true);
        self.accepted(paused);
        if to == Screen::Playing {
            // A stopped device can discard PCM that was submitted but not yet audible.
            // Resume at the last judged sample and wait for this transport generation.
            let reset = self.control.seek(sample as u32);
            self.accepted(reset);
            self.generation = self.generation.wrapping_add(1);
            self.awaiting_prime = true;
            self.prime_until = (sample + 800).min(self.duration);
            self.finished = false;
            self.offset = 0;
            self.valid = 0;
            self.written = sample;
            self.next_ping = sample.div_ceil(self.beat) * self.beat;
            self.wall = None;
        } else if from == Screen::Playing {
            // Release unread ring slots in the paused callback, if one runs.
            let reset = self.control.reset();
            self.accepted(reset);
            self.generation = self.generation.wrapping_add(1);
        }
    }
    fn block(&mut self) {
        self.valid = ((self.duration - self.written) as usize).min(BLOCK);
        self.offset = 0;
        if let Some(source) = &mut self.source {
            if source
                .read(self.written, &mut self.block[..self.valid * 2])
                .is_err()
            {
                self.io_error = true;
                self.block.fill(0.);
            }
            return;
        }
        for i in 0..self.valid {
            let sample = self.written + i as u64;
            let [l, r] = synth(sample, self.beat, self.duration);
            self.block[2 * i] = l;
            self.block[2 * i + 1] = r;
        }
    }
    pub fn service(&mut self, state: Snapshot) {
        if state.screen != Screen::Playing {
            return;
        }
        if self.profile == Audio::Spatial {
            if self.wall != Some(state.wall) {
                let left = self
                    .control
                    .set_emitter(Emitter::default(), spatial_params(state.wall));
                let right = self
                    .control
                    .set_emitter(Emitter::new(1).unwrap(), speaker_params(state.wall, true));
                if left && right {
                    self.wall = Some(state.wall)
                } else {
                    self.rejected += 1;
                }
            }
            while self.next_ping < self.duration
                && self.next_ping <= state.song_sample + MUSIC_CAPACITY as u64
            {
                let [left, right] = self.speaker.unwrap();
                let ok = self
                    .control
                    .schedule_at(Emitter::default(), left, self.next_ping, 1.);
                self.accepted(ok);
                let offbeat = self.next_ping + self.beat / 2;
                if offbeat < self.duration {
                    let ok =
                        self.control
                            .schedule_at(Emitter::new(1).unwrap(), right, offbeat, 0.55);
                    self.accepted(ok);
                }
                self.next_ping += self.beat;
            }
        }
        if self.finished {
            return;
        }
        // Bound producer work even when the consumer is running concurrently.
        for _ in 0..=MUSIC_CAPACITY / BLOCK {
            if self.written == self.duration {
                self.finished = self.control.finish_music();
                break;
            }
            if self.offset == self.valid {
                self.block();
            }
            let n = self
                .control
                .write_music(&self.block[self.offset * 2..self.valid * 2]);
            self.written += n as u64;
            self.offset += n;
            if self.offset < self.valid {
                break;
            }
        }
        if self.awaiting_prime && self.written >= self.prime_until && self.control.set_paused(false)
        {
            self.awaiting_prime = false
        }
    }
}
pub fn spatial_params(wall: bool) -> Spatial {
    speaker_params(wall, false)
}
#[cfg(feature = "3d")]
fn speaker_params(wall: bool, right: bool) -> Spatial {
    let g = engine::scene::Stage::speaker(wall, right);
    let listener = engine::spatial::Listener {
        position: g.listener.into(),
        right: g.listener_right.into(),
        reference_distance: 12.,
    };
    listener.parameters(g.emitter.into(), if g.occluded { 1. } else { 0. })
}
#[cfg(not(feature = "3d"))]
fn speaker_params(wall: bool, right: bool) -> Spatial {
    Spatial {
        distance: 1.,
        pan: if right { 0.5 } else { -0.5 },
        occlusion: if wall && !right { 1. } else { 0. },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baffle_only_blocks_the_left_speaker() {
        let left = speaker_params(true, false);
        let right = speaker_params(true, true);
        assert!(left.pan < 0. && right.pan > 0.);
        assert_eq!((left.occlusion, right.occlusion), (1., 0.));
        assert_eq!(speaker_params(false, false).occlusion, 0.);
    }
}
