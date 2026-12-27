//! Live input-to-sound test for the rhythm mixer and the native host.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;
use alloc::{format, vec::Vec};
use engine::{
    audio::{AudioControl, AudioRenderer, Bus, ClipId, Mixer, Profile},
    graphics::{rgb, Canvas},
    host::{Action, Application, Flow, Input, Picture},
};

pub struct Probe {
    surface: Canvas,
    audio: AudioControl,
    click: ClipId,
    presses: u32,
    flash_until: u64,
    suspended: bool,
}
pub fn create() -> (Probe, AudioRenderer) {
    // A short, precomputed bipolar pulse train at -15 dBFS with a decaying tail.
    let mut mixer = Mixer::new(Profile::Rhythm);
    let samples: Vec<_> = (0..480)
        .flat_map(|i| {
            let sign = if (i / 12) % 2 == 0 { 1. } else { -1. };
            let f = 0.17 * sign * (1. - i as f32 / 480.);
            [f, f]
        })
        .collect();
    let click = mixer.add_clip(samples).unwrap();
    let (audio, render) = mixer.split();
    (
        Probe {
            surface: Canvas::scaled(480, 270, 2).unwrap(),
            audio,
            click,
            presses: 0,
            flash_until: 0,
            suspended: false,
        },
        render,
    )
}
impl Application for Probe {
    fn update(&mut self, now: u64, events: &[Input]) -> Flow {
        for event in events.iter().filter(|e| e.pressed != 0) {
            match event.action() {
                Some(Action::Back | Action::Quit) => return Flow::Stop,
                Some(Action::Suspend) => {
                    self.suspended = true;
                    if !self.audio.set_paused(true) {
                        return Flow::Error;
                    }
                }
                Some(Action::Resume) => {
                    self.suspended = false;
                    if !self.audio.set_paused(false) {
                        return Flow::Error;
                    }
                }
                Some(
                    Action::Confirm | Action::Lane0 | Action::Lane1 | Action::Lane2 | Action::Lane3,
                ) if !self.suspended && now >= self.flash_until => {
                    // Use the next writable device block, with no score window.
                    if !self.audio.schedule(self.click, 0, Bus::Effects, 1., 0.) {
                        return Flow::Error;
                    }
                    self.presses = self.presses.saturating_add(1);
                    self.flash_until = now.saturating_add(100_000_000);
                }
                _ => {}
            }
        }
        let accent = rgb(0x62eec9);
        let text = rgb(0xf4f4ec);
        let active = now < self.flash_until;
        let label = if cfg!(target_os = "none") {
            "A  /  TAP      B  /  EXIT"
        } else {
            "K  /  TAP      ESC  /  EXIT"
        };
        self.surface.clear(rgb(0x0b1130));
        self.surface.paint(|d| {
            d.text(26, 24, 2, "LATENCY PROBE", text);
            d.text(324, 28, 1, "48 KHZ  /  RHYTHM", accent);
            d.fill(26, 55, 428, 1, rgb(0x32435b));
            d.fill(28, 86, 94, 94, if active { accent } else { rgb(0x1e3351) });
            d.fill(55, 131, 40, 4, if active { rgb(0x0b1130) } else { accent });
            d.text(155, 88, 2, "PULSES", accent);
            d.text(151, 119, 6, &format!("{:04}", self.presses), text);
            d.text(
                27,
                213,
                1,
                "TAP ONCE PER SECOND   /   RECORD BOTH CHANNELS",
                text,
            );
            d.text(27, 235, 1, label, accent);
        });
        Flow::Present
    }
    fn picture(&self) -> Picture<'_> {
        Picture::overlay(self.surface.texture())
    }
}
#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> Result<(), i32> {
    let (mut app, mut renderer) = create();
    let options = engine::host::Options {
        title: c"Latency Probe",
        audio_frames: if cfg!(target_os = "none") { 240 } else { 128 },
        ..Default::default()
    };
    engine::host::run(&mut app, &mut renderer, options)?;
    Ok(())
}
engine::switch_entry!(run);
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_pulse_in_next_block_no_repeats_during_debounce() {
        let (mut app, mut render) = create();
        let mut pcm = [0.; 1600];
        render.mix(&mut pcm, 0);
        assert!(pcm.iter().all(|v| *v == 0.));
        let event = Input::new(23000000, Action::Lane3, true);
        assert_eq!(app.update(24000000, &[event, event]), Flow::Present);
        render.mix(&mut pcm, 25000000);
        assert_eq!(app.presses, 1);
        assert_eq!(pcm[0], 0.17);
        assert!(pcm[960..].iter().all(|v| *v == 0.));
        assert_eq!(
            app.update(151000000, &[Input::new(151000000, Action::Back, true)]),
            Flow::Stop
        );
    }
}
