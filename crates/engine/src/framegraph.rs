//! On-screen frame timing for measuring on a device without a debugger.
//! Allocates nothing. Push once per presented frame, then draw on top.
use crate::graphics::{rgb, rgba, text_width, DrawList, TextBuffer};
use crate::video::Stats;
use core::fmt::Write;

const SAMPLES: usize = 120;
/// Panel size in canvas units.
pub const WIDTH: i32 = 252;
pub const HEIGHT: i32 = 54;
const PLOT: i32 = 30;
/// Microseconds at the top of the plot.
const CEILING: u32 = 40_000;
const BUDGET: u32 = 16_667;

pub struct FrameGraph {
    interval_us: [u32; SAMPLES],
    head: usize,
    count: usize,
    last_ns: Option<u64>,
}
impl Default for FrameGraph {
    fn default() -> Self {
        Self {
            interval_us: [0; SAMPLES],
            head: 0,
            count: 0,
            last_ns: None,
        }
    }
}
impl FrameGraph {
    pub fn push(&mut self, now_ns: u64) {
        let Some(last) = self.last_ns.replace(now_ns) else {
            return;
        };
        let us = now_ns.saturating_sub(last) / 1_000;
        // Sleep and the home menu are not slow frames.
        if us == 0 || us > 1_000_000 {
            return;
        }
        self.interval_us[self.head] = us as u32;
        self.head = (self.head + 1) % SAMPLES;
        self.count = (self.count + 1).min(SAMPLES);
    }
    /// Average FPS, 95th percentile and worst interval over the last 120 frames.
    pub fn summary(&self) -> (f32, f32, f32) {
        if self.count == 0 {
            return (0.0, 0.0, 0.0);
        }
        let mut sorted = self.interval_us;
        // Unfilled slots are zero and sort to the front.
        sorted.sort_unstable();
        let filled = &sorted[SAMPLES - self.count..];
        let total: u64 = filled.iter().map(|&us| u64::from(us)).sum();
        let p95 = filled[(self.count * 95).div_ceil(100) - 1];
        (
            self.count as f32 * 1e6 / total as f32,
            p95 as f32 / 1e3,
            filled[self.count - 1] as f32 / 1e3,
        )
    }
    pub fn draw(&self, d: &mut DrawList<'_, '_>, x: i32, y: i32, video: Option<Stats>) {
        d.fill(x, y, WIDTH, HEIGHT, rgba(0, 0, 0, 200));
        let (fps, p95, worst) = self.summary();
        let mut text = TextBuffer::<96>::default();
        if write!(text, "FPS {fps:.1}  P95 {p95:.1}  MAX {worst:.1} MS").is_ok() {
            d.text(x + 6, y + 3, 1, &text, rgb(0xffffff));
        }
        let base = y + 12 + PLOT;
        let start = (self.head + SAMPLES - self.count) % SAMPLES;
        for i in 0..self.count {
            let us = self.interval_us[(start + i) % SAMPLES];
            let height = (us.min(CEILING) as i32 * PLOT / CEILING as i32).max(1);
            // Within 5% of 60 Hz, within two refreshes, or worse.
            let color = if us <= BUDGET * 21 / 20 {
                rgb(0x4ee08a)
            } else if us <= BUDGET * 2 {
                rgb(0xffd25a)
            } else {
                rgb(0xff5c6c)
            };
            let column = x + 6 + (SAMPLES - self.count + i) as i32 * 2;
            d.fill(column, base - height, 2, height, color);
        }
        let budget = base - (BUDGET as i32 * PLOT / CEILING as i32);
        d.fill(
            x + 6,
            budget,
            SAMPLES as i32 * 2,
            1,
            rgba(255, 255, 255, 110),
        );
        text.clear();
        let written = match video {
            Some(v) => write!(
                text,
                "VIDEO {} {:.1} MS  SKIP {}/{}",
                v.decoder(),
                v.decode_us as f32 / 1e3,
                v.skipped,
                v.decoded
            ),
            None => write!(text, "VIDEO OFF"),
        };
        if written.is_ok() {
            let width = text_width(&text, 1);
            d.text(x + (WIDTH - width) / 2, base + 3, 1, &text, rgb(0x9fe8ff));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_covers_recent_frames_and_ignores_suspension() {
        let mut graph = FrameGraph::default();
        let mut now = 0;
        graph.push(now);
        for i in 0..200 {
            now += if i == 199 { 50_000_000 } else { 20_000_000 };
            graph.push(now);
        }
        graph.push(now + 5_000_000_000);
        let (fps, p95, worst) = graph.summary();
        assert!((fps - 49.4).abs() < 0.1, "{fps}");
        assert_eq!((p95, worst), (20.0, 50.0));
    }
}
