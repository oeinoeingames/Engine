//! Monitor resolutions and aspect-ratio helpers.
//!
//! A desktop host stretches the canvas over the render extent, so a game that
//! offers more than 16:9 sizes must resize its canvas to the same shape:
//! [`expand`] gives that size and where the original design lands in it.
use alloc::vec::Vec;

pub type Size = (u32, u32);

/// The monitor that holds the game window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    /// Panel pixels.
    pub native: Size,
    /// Sizes the operating system reports for this monitor, unsorted.
    pub modes: Vec<Size>,
}

const WIDE: [Size; 7] = [
    (960, 540),
    (1280, 720),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3200, 1800),
    (3840, 2160),
];

const COMMON: [Size; 17] = [
    (1280, 800),
    (1440, 900),
    (1680, 1050),
    (1920, 1200),
    (2560, 1600),
    (2880, 1800),
    (1024, 768),
    (1280, 960),
    (1600, 1200),
    (1280, 1024),
    (2160, 1440),
    (2560, 1080),
    (3440, 1440),
    (3840, 1600),
    (5120, 2160),
    (3840, 1080),
    (5120, 1440),
];

/// The extents every host accepts (`engine_host_render_resolution_valid`).
pub fn valid((w, h): Size) -> bool {
    (640..=7680).contains(&w) && (360..=4320).contains(&h)
}

/// Resolutions to offer on this monitor, smallest first: what the system
/// reports, plus the usual sizes of the panel's own shape, none larger than the
/// panel. Without a monitor (browser, headless) the 16:9 sizes.
pub fn resolutions(display: Option<&Display>) -> Vec<Size> {
    let Some(display) = display else {
        return WIDE.to_vec();
    };
    let (nw, nh) = display.native;
    // Within 2%: 3440×1440 and 2560×1080 are both sold as 21:9.
    let same_shape = |(w, h): Size| {
        let (a, b) = (u64::from(w) * u64::from(nh), u64::from(h) * u64::from(nw));
        a.abs_diff(b) * 50 <= b
    };
    let mut list: Vec<Size> = WIDE
        .iter()
        .chain(&COMMON)
        .copied()
        .filter(|&size| same_shape(size))
        .chain(display.modes.iter().copied())
        .chain([display.native])
        .filter(|&(w, h)| valid((w, h)) && w >= 800 && h >= 540 && w <= nw && h <= nh)
        .collect();
    list.sort_unstable_by_key(|&(w, h)| (u64::from(w) * u64::from(h), w));
    list.dedup();
    list
}

/// Output sizes to offer for a Switch in the hand (its panel is 720p).
pub const HANDHELD: [Size; 2] = [(960, 540), (1280, 720)];
/// Output sizes to offer for a Switch in its dock.
pub const DOCKED: [Size; 4] = [(960, 540), (1280, 720), (1600, 900), (1920, 1080)];

/// A Switch's render sizes in the hand and in the dock. Return
/// [`DockProfile::current`] from `render_resolution` to apply it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockProfile {
    /// Switch to `docked` in the dock. Off, `handheld` is used everywhere.
    pub auto: bool,
    pub handheld: Size,
    pub docked: Size,
}

impl Default for DockProfile {
    fn default() -> Self {
        Self {
            auto: true,
            handheld: (1280, 720),
            docked: (1920, 1080),
        }
    }
}

impl DockProfile {
    pub fn resolution(&self, docked: bool) -> Size {
        if self.auto && docked {
            self.docked
        } else {
            self.handheld
        }
    }

    /// The size for the console's present mode; `None` off Switch.
    pub fn current(&self) -> Option<Size> {
        crate::host::docked().map(|docked| self.resolution(docked))
    }
}

/// The marketing name of the closest common shape.
pub fn aspect_label((w, h): Size) -> &'static str {
    const NAMES: [(&str, f32); 7] = [
        ("5:4", 1.25),
        ("4:3", 4.0 / 3.0),
        ("3:2", 1.5),
        ("16:10", 1.6),
        ("16:9", 16.0 / 9.0),
        ("21:9", 2.37),
        ("32:9", 32.0 / 9.0),
    ];
    let ratio = w as f32 / h.max(1) as f32;
    NAMES
        .iter()
        .min_by(|a, b| (a.1 - ratio).abs().total_cmp(&(b.1 - ratio).abs()))
        .map_or("16:9", |n| n.0)
}

/// Grow `design` along one axis until it has the shape of `render`. Returns the
/// canvas size and the offset that centres the design in it.
pub fn expand(design: Size, render: Size) -> (Size, (i32, i32)) {
    let [dw, dh] = [design.0, design.1].map(u64::from);
    let [rw, rh] = [render.0, render.1].map(u64::from);
    if dw == 0 || dh == 0 || rw == 0 || rh == 0 {
        return (design, (0, 0));
    }
    let canvas = if rw * dh > rh * dw {
        (((dh * rw + rh / 2) / rh) as u32, design.1)
    } else {
        (design.0, ((dw * rh + rw / 2) / rw) as u32)
    };
    let offset = (
        (canvas.0 - design.0) as i32 / 2,
        (canvas.1 - design.1) as i32 / 2,
    );
    (canvas, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_follows_the_monitor() {
        let ultrawide = Display {
            native: (3440, 1440),
            modes: [(1920, 1080), (2560, 1080), (640, 480), (3840, 2160)].into(),
        };
        let list = resolutions(Some(&ultrawide));
        assert_eq!(list, [(1920, 1080), (2560, 1080), (3440, 1440)]);
        let laptop = Display {
            native: (2560, 1600),
            modes: Vec::new(),
        };
        assert_eq!(
            resolutions(Some(&laptop)),
            [(1280, 800), (1440, 900), (1680, 1050), (1920, 1200), (2560, 1600)]
        );
        assert!(resolutions(None).contains(&(1920, 1080)));
        assert!(resolutions(None).iter().all(|&s| aspect_label(s) == "16:9"));
    }

    #[test]
    fn the_dock_changes_the_size_only_when_automatic() {
        let mut profile = DockProfile {
            handheld: (960, 540),
            ..Default::default()
        };
        assert_eq!(profile.resolution(false), (960, 540));
        assert_eq!(profile.resolution(true), (1920, 1080));
        profile.auto = false;
        assert_eq!(profile.resolution(true), (960, 540));
    }

    #[test]
    fn expanding_keeps_the_design_centred() {
        let design = (1920, 1080);
        assert_eq!(expand(design, (2560, 1440)), (design, (0, 0)));
        assert_eq!(expand(design, (2560, 1080)), ((2560, 1080), (320, 0)));
        assert_eq!(expand(design, (1920, 1200)), ((1920, 1200), (0, 60)));
        assert_eq!(expand(design, (1024, 768)), ((1920, 1440), (0, 180)));
        assert_eq!(aspect_label((3440, 1440)), "21:9");
        assert_eq!(aspect_label((3840, 1080)), "32:9");
    }
}
