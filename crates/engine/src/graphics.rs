//! A CPU sprite batch. RGBA pixels use straight alpha. Nearest filtering is kept
//! only where it is lossless (an exact 1:1 copy or an integer magnification);
//! other magnification is bilinear and any minification averages its footprint,
//! so scaled sprites stay smooth instead of blocky. See `runtime/core.zig`.
//! A transparent target may also be presented on top of the GPU's 3D pass.
use alloc::boxed::Box;
use alloc::collections::btree_map::{BTreeMap, Entry};
use alloc::vec::Vec;
use core::{marker::PhantomData, ptr};

pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    u32::from_le_bytes([r, g, b, a])
}
pub const fn rgb(hex: u32) -> u32 {
    rgba((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
}
pub const fn alpha(c: u32, a: u8) -> u32 {
    c & 0x00ff_ffff | ((a as u32) << 24)
}
pub const WHITE: u32 = u32::MAX;

/// Width of the widest line in logical canvas units.
pub fn text_width(text: &str, size: i32) -> i32 {
    if !(1..=2048).contains(&size) {
        return 0;
    }
    let face = font::face();
    text.split('\n')
        .map(|line| {
            line.chars()
                .fold(0i32, |w, ch| {
                    w.saturating_add(font::advance(&face, ch, size))
                })
                .max(0)
        })
        .max()
        .unwrap_or(0)
}
/// Longest prefix of one line that can fit without splitting a UTF-8 scalar.
pub fn fit_text(text: &str, size: i32, width: i32) -> &str {
    if !(1..=2048).contains(&size) || width <= 0 {
        return "";
    }
    let face = font::face();
    let mut w = 0i32;
    for (index, ch) in text.char_indices() {
        w = w.saturating_add(font::advance(&face, ch, size));
        if ch == '\n' || w > width {
            return &text[..index];
        }
    }
    text
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn intersection(self, b: Self) -> Self {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        let end_x = self.x.saturating_add(self.w).min(b.x.saturating_add(b.w));
        let end_y = self.y.saturating_add(self.h).min(b.y.saturating_add(b.h));
        Self::new(
            x,
            y,
            end_x.saturating_sub(x).max(0),
            end_y.saturating_sub(y).max(0),
        )
    }
    fn scaled(self, density: i32) -> Self {
        Self::new(
            self.x.saturating_mul(density),
            self.y.saturating_mul(density),
            self.w.saturating_mul(density),
            self.h.saturating_mul(density),
        )
    }
    fn valid(self) -> bool {
        self.w > 0 && self.h > 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub(crate) width: u32,
    height: u32,
    bytes: &'a [u8],
    key: u64,
    revision: u32,
    retained: bool,
    opaque_pixels: bool,
}
impl<'a> Texture<'a> {
    pub fn new(width: u32, height: u32, bytes: &'a [u8]) -> Option<Self> {
        (pixel_count(width, height)?.checked_mul(4)? == bytes.len()).then_some(Self {
            width,
            height,
            bytes,
            key: 0,
            revision: 0,
            retained: false,
            opaque_pixels: false,
        })
    }
    /// Pixels that never change, such as embedded or leaked art. A deferred
    /// canvas points at them without copying or comparing, and a GPU host
    /// uploads them once.
    pub fn fixed(width: u32, height: u32, bytes: &'static [u8]) -> Option<Self> {
        // An immutable slice that lives forever is named by where it is. The
        // high bit keeps these apart from `texture_key` counting up from one.
        Self::new(width, height, bytes).map(|texture| Self {
            key: 1 << 62 | bytes.as_ptr() as u64,
            retained: true,
            ..texture
        })
    }
    /// Name the content so a GPU host uploads it once. Keep `key` (from
    /// [`texture_key`]) for one image and change `revision` when its pixels do.
    /// Without a key a deferred canvas compares the pixels with the previous
    /// frame's copy to find out whether to upload them again.
    pub fn keyed(self, key: u64, revision: u32) -> Self {
        Self {
            key,
            revision,
            ..self
        }
    }
    /// Every pixel has alpha 255, so the CPU can enlarge it much faster.
    pub(crate) fn opaque_pixels(self) -> Self {
        Self {
            opaque_pixels: true,
            ..self
        }
    }
    /// Let a deferred canvas point at these pixels instead of copying them.
    ///
    /// # Safety
    /// The pixels must stay alive and unchanged until the host has consumed the
    /// frame, or until the canvas is next cleared, whichever is later.
    pub unsafe fn retained(self) -> Self {
        Self {
            retained: true,
            ..self
        }
    }
    pub fn bounds(self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }
    pub fn bytes(self) -> &'a [u8] {
        self.bytes
    }
}
/// A new identity for [`Texture::keyed`]. Never zero, never repeated.
pub fn texture_key() -> u64 {
    static NEXT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}
/// Quad flag: the caller keeps the pixels alive. Hosts ignore it.
const RETAINED: u32 = 0x100;
/// Quad flag: every source pixel has alpha 255.
const OPAQUE: u32 = 0x200;
/// Quad flag: add light, `(SrcAlpha, One)`, instead of drawing over.
const ADDITIVE: u32 = 0x400;
/// Quad flag: an anti-aliased solid shape. `dest` is its bounds and `source`,
/// `pitch` and `height` its geometry in [`SHAPE_UNIT`]ths of a pixel:
/// a box is centre x, y and half width, height in `source`, the corner radius
/// in `pitch` and the stroke width (0 fills) in `height`, turned by the angle
/// in the upper 16 bits.
const SHAPE: u32 = 0x800;
/// Quad flag, with [`SHAPE`]: a triangle. `source` holds two corners and
/// `pitch`, `height` the third. Bits 16..19 mark the anti-aliased edges.
const TRIANGLE: u32 = 0x1000;
/// Quad flag: a sprite turned about the middle of `dest` by the angle in the
/// upper 16 bits, clockwise on screen in 65536ths of a turn.
const ROTATED: u32 = 0x2000;
const SHAPE_UNIT: f32 = 16.0;
/// Shape coordinates are limited to this many pixels from the origin.
const SHAPE_LIMIT: f32 = 1.0e6;

/// Radians, clockwise on screen, as the upper bits of the quad flags.
fn turn(angle: f32) -> u32 {
    let turns = angle * (0.5 * core::f32::consts::FRAC_1_PI);
    let part = turns - libm::floorf(turns);
    (libm::roundf(part * 65536.0) as u32) & 0xffff
}

fn heading(turned: u32) -> (f32, f32) {
    let angle = turned as f32 * (core::f32::consts::TAU / 65536.0);
    (libm::sinf(angle), libm::cosf(angle))
}

/// The pixels a command can touch.
fn bounds(cmd: &Quad) -> Rect {
    if cmd.flags & ROTATED == 0 {
        return cmd.dest;
    }
    let (sin, cos) = heading(cmd.flags >> 16);
    let (hx, hy) = (cmd.dest.w as f32 * 0.5, cmd.dest.h as f32 * 0.5);
    let (x, y) = (cmd.dest.x as f32 + hx, cmd.dest.y as f32 + hy);
    let ex = libm::fabsf(cos) * hx + libm::fabsf(sin) * hy;
    let ey = libm::fabsf(sin) * hx + libm::fabsf(cos) * hy;
    covering(x - ex, y - ey, x + ex, y + ey)
}

fn covering(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    let (x, y) = (libm::floorf(x0) as i32, libm::floorf(y0) as i32);
    Rect::new(
        x,
        y,
        (libm::ceilf(x1) as i32).saturating_sub(x),
        (libm::ceilf(y1) as i32).saturating_sub(y),
    )
}
/// A deferred canvas's own copy of an image it was asked to draw.
struct Held {
    pixels: Box<[u8]>,
    /// The name and revision a GPU host sees.
    key: u64,
    revision: u32,
    /// The last clear generation and paint call that drew it.
    used: u64,
    paint: u64,
}
/// Name, or address for unnamed pixels, then width, height and a number that
/// separates different contents drawn into one frame.
type HeldKey = (u64, usize, u32, u32, u32);
fn pixel_count(w: u32, h: u32) -> Option<usize> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    (w as usize).checked_mul(h as usize)
}
/// One clipped, tinted rectangle or image, in draw order. A host that draws
/// with the GPU reads these instead of pixels (`EngineQuad` in engine_host.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Quad {
    pixels: *const u8,
    key: u64,
    revision: u32,
    pitch: u32,
    height: u32,
    tint: u32,
    source: Rect,
    dest: Rect,
    clip: Rect,
    flags: u32,
    order: u32,
}
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    // SAFETY: both slices hold the given number of bytes.
    a.len() == b.len() && unsafe { engine_same(a.as_ptr(), b.as_ptr(), a.len()) }
}
// platform/web/renderer.js reads these offsets.
#[cfg(target_family = "wasm")]
const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Quad>() == 88);
    assert!(offset_of!(Quad, key) == 8);
    assert!(offset_of!(Quad, revision) == 16);
    assert!(offset_of!(Quad, pitch) == 20);
    assert!(offset_of!(Quad, height) == 24);
    assert!(offset_of!(Quad, tint) == 28);
    assert!(offset_of!(Quad, source) == 32);
    assert!(offset_of!(Quad, dest) == 48);
    assert!(offset_of!(Quad, clip) == 64);
    assert!(offset_of!(Quad, flags) == 80);
};
unsafe extern "C" {
    fn engine_same(a: *const u8, b: *const u8, length: usize) -> bool;
    fn engine_draw(dst: *mut u32, width: u32, height: u32, cmds: *const Quad, count: usize);
}

/// Fill tightly packed RGBA8 `bytes` from the commands of a deferred canvas.
pub(crate) fn rasterize(quads: &[Quad], bytes: &mut [u8], width: u32, height: u32) {
    bytes.fill(0);
    rasterize_over(quads, bytes, width, height);
}

/// Draw the commands over what `bytes` already holds.
pub(crate) fn rasterize_over(quads: &[Quad], bytes: &mut [u8], width: u32, height: u32) {
    let mut pixels: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&pixel| u32::from_le_bytes(pixel))
        .collect();
    assert_eq!(pixels.len(), width as usize * height as usize);
    // SAFETY: quads borrowed from a canvas point at pixels it keeps alive.
    unsafe {
        engine_draw(
            pixels.as_mut_ptr(),
            width,
            height,
            quads.as_ptr(),
            quads.len(),
        )
    };
    for (to, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        *to = pixel.to_le_bytes();
    }
}
pub struct Canvas {
    density: i32,
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    glyphs: font::Cache,
    scratch: Vec<Quad>,
    deferred: bool,
    held: BTreeMap<HeldKey, Held>,
    /// Counts paints, to look at each image once per call.
    paints: u64,
    /// Counts clears, to drop copies that are no longer drawn.
    generation: u64,
    /// Identity of this canvas's own pixels as a texture.
    key: u64,
    revision: u32,
}
impl Canvas {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        Self::scaled(width, height, 1)
    }
    /// Draw in logical units with `density` physical pixels per axis per unit.
    /// Width, height, pixel slices and texture bounds describe physical pixels.
    /// Sprite sources retain the source texture's own pixel coordinates.
    pub fn scaled(width: u32, height: u32, density: i32) -> Option<Self> {
        let scale = u32::try_from(density).ok()?;
        let width = width.checked_mul(scale)?;
        let height = height.checked_mul(scale)?;
        let n = pixel_count(width, height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(n).ok()?;
        pixels.resize(n, 0);
        Some(Self {
            width,
            height,
            density,
            pixels,
            glyphs: font::Cache::default(),
            scratch: Vec::new(),
            deferred: false,
            held: BTreeMap::new(),
            paints: 0,
            generation: 0,
            key: texture_key(),
            revision: 0,
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// The size in drawing units, which differs from pixels for a scaled canvas.
    pub(crate) fn logical_size(&self) -> (u32, u32) {
        let density = self.density as u32;
        (self.width / density, self.height / density)
    }
    pub fn clear(&mut self, color: u32) {
        self.revision = self.revision.wrapping_add(1);
        if !self.deferred {
            self.pixels.fill(color);
            return;
        }
        self.scratch.clear();
        // Keep what the last frame drew; the next one likely draws it again.
        let last = self.generation;
        self.held.retain(|_, image| image.used >= last);
        self.generation += 1;
        if color >> 24 != 0 {
            let (w, h) = (
                self.width as i32 / self.density,
                self.height as i32 / self.density,
            );
            self.paint(|d| d.fill(0, 0, w, h, color));
        }
    }
    /// Change the logical size, keeping the density. The contents are lost.
    /// Does nothing when the size already matches; false if it cannot be made.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        if self.logical_size() == (width, height) {
            return true;
        }
        let Some(mut next) = Self::scaled(width, height, self.density) else {
            return false;
        };
        next.deferred = self.deferred;
        *self = next;
        true
    }
    /// Keep draw commands for a GPU host instead of filling pixels. Painting
    /// accumulates until [`Self::clear`], so call that before redrawing (a frame
    /// that is not redrawn keeps showing), and writes through
    /// [`Self::pixels_mut`] are not shown.
    pub fn set_deferred(&mut self, deferred: bool) {
        // Calling it again keeps the commands, as pixels would be kept.
        if self.deferred != deferred {
            self.deferred = deferred;
            self.scratch.clear();
            self.held.clear();
        }
    }
    /// Point new commands at copies this canvas owns, so that nothing borrowed
    /// outlives [`Self::paint`].
    fn hold(&mut self, first: usize) {
        self.paints += 1;
        for quad in &mut self.scratch[first..] {
            if quad.pixels.is_null() || quad.flags & RETAINED != 0 {
                continue;
            }
            let address = if quad.key == 0 {
                quad.pixels as usize
            } else {
                0
            };
            let length = quad.pitch as usize * quad.height as usize * 4;
            // SAFETY: the texture is borrowed for the whole of paint and
            // Texture::new checked that it holds pitch x height pixels.
            let source = unsafe { core::slice::from_raw_parts(quad.pixels, length) };
            let mut slot = 0;
            let image = loop {
                let place = (quad.key, address, quad.pitch, quad.height, slot);
                let image = match self.held.entry(place) {
                    Entry::Vacant(empty) => empty.insert(Held {
                        pixels: source.into(),
                        // The high bit keeps these apart from names a game
                        // makes itself, such as addresses.
                        key: if quad.key != 0 && slot == 0 {
                            quad.key
                        } else {
                            1 << 63 | texture_key()
                        },
                        revision: quad.revision,
                        used: self.generation,
                        paint: self.paints,
                    }),
                    Entry::Occupied(found) => {
                        let image = found.into_mut();
                        // A name vouches for its revision. Unnamed pixels may
                        // have changed since they were last looked at, but not
                        // during this paint.
                        let same = match (quad.key, image.paint == self.paints) {
                            (0, true) => true,
                            (0, false) => same_bytes(&image.pixels, source),
                            _ => image.revision == quad.revision,
                        };
                        if !same {
                            // Earlier commands of this frame still read the copy.
                            if image.used == self.generation {
                                slot += 1;
                                continue;
                            }
                            image.pixels.copy_from_slice(source);
                            image.revision = if quad.key == 0 {
                                image.revision.wrapping_add(1)
                            } else {
                                quad.revision
                            };
                        }
                        image
                    }
                };
                break image;
            };
            image.used = self.generation;
            image.paint = self.paints;
            quad.pixels = image.pixels.as_ptr();
            quad.key = image.key;
            quad.revision = image.revision;
        }
    }
    /// The commands since the last clear, when deferred.
    pub fn quads(&self) -> Option<&[Quad]> {
        self.deferred.then_some(self.scratch.as_slice())
    }
    /// Fill the pixels from the retained commands, for a capture of a deferred
    /// canvas.
    pub fn rasterize(&mut self) {
        if !self.deferred {
            return;
        }
        self.pixels.fill(0);
        self.revision = self.revision.wrapping_add(1);
        // SAFETY: commands point at copies held here or at retained textures.
        unsafe {
            engine_draw(
                self.pixels.as_mut_ptr(),
                self.width,
                self.height,
                self.scratch.as_ptr(),
                self.scratch.len(),
            )
        };
    }
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.revision = self.revision.wrapping_add(1);
        &mut self.pixels
    }
    pub fn texture(&self) -> Texture<'_> {
        // SAFETY: u32 pixels have no padding and the byte view only lives with self.
        let bytes = unsafe {
            core::slice::from_raw_parts(self.pixels.as_ptr().cast(), self.pixels.len() * 4)
        };
        Texture {
            width: self.width,
            height: self.height,
            bytes,
            key: self.key,
            revision: self.revision,
            retained: false,
            opaque_pixels: false,
        }
    }
    pub fn resident_bytes(&self) -> usize {
        self.glyphs.bytes
            + self.pixels.capacity() * 4
            + self.scratch.capacity() * core::mem::size_of::<Quad>()
            + self
                .held
                .values()
                .map(|image| image.pixels.len())
                .sum::<usize>()
    }
    /// Texture borrows outlive the closure, including the final synchronous flush.
    pub fn paint<'tex>(&mut self, f: impl FnOnce(&mut DrawList<'_, 'tex>)) -> usize {
        if !self.deferred {
            self.scratch.clear();
        }
        // Retained commands point at glyph masks, so only evict between frames.
        if self.scratch.is_empty() {
            self.glyphs.begin();
        }
        let first = self.scratch.len();
        let mut list = DrawList {
            glyphs: &mut self.glyphs,
            offset: (0, 0),
            commands: &mut self.scratch,
            density: self.density,
            clip: Rect::new(
                0,
                0,
                self.width as i32 / self.density,
                self.height as i32 / self.density,
            ),
            layer: 0,
            blend: 0,
            unsorted: false,
            _textures: PhantomData,
        };
        f(&mut list);
        if list.unsorted {
            list.commands[first..].sort_unstable_by_key(|c| c.order);
        }
        let count = self.scratch.len() - first;
        self.revision = self.revision.wrapping_add(1);
        if self.deferred {
            self.hold(first);
        } else {
            // SAFETY: command texture slices and destination are valid for this synchronous draw.
            // source rectangles are checked by sprite(), destination writes are clipped in Zig.
            unsafe {
                engine_draw(
                    self.pixels.as_mut_ptr(),
                    self.width,
                    self.height,
                    self.scratch.as_ptr(),
                    count,
                )
            };
            self.scratch.clear();
        }
        count
    }
}
pub struct DrawList<'a, 'tex> {
    density: i32,
    glyphs: &'a mut font::Cache,
    commands: &'a mut Vec<Quad>,
    clip: Rect,
    offset: (i32, i32), // see [`DrawList::translated`]
    layer: u8,
    blend: u32, // see [`DrawList::additive`]
    unsorted: bool,
    _textures: PhantomData<&'tex [u8]>,
}
#[derive(Clone, Copy, Default)]
pub enum Flip {
    #[default]
    None = 0,
    X = 1,
    Y = 2,
    Both = 3,
}
impl<'tex> DrawList<'_, 'tex> {
    pub fn layer(&mut self, layer: u8) {
        self.layer = layer;
    }
    /// Draw everything in `f` moved by `(dx, dy)` logical units, including
    /// clips set inside `f`. A clip set outside stays where it is. Nests.
    pub fn translated(&mut self, dx: i32, dy: i32, f: impl FnOnce(&mut Self)) {
        let old = self.offset;
        self.offset = (old.0.saturating_add(dx), old.1.saturating_add(dy));
        f(self);
        self.offset = old;
    }
    /// Draw everything in `f` with additive blending: each colour is scaled by
    /// its alpha and added to what is below, saturating at white. Draw order
    /// and layers work as usual. Nests.
    pub fn additive(&mut self, f: impl FnOnce(&mut Self)) {
        let old = self.blend;
        self.blend = ADDITIVE;
        f(self);
        self.blend = old;
    }
    fn moved(&self, r: Rect) -> Rect {
        Rect::new(
            r.x.saturating_add(self.offset.0),
            r.y.saturating_add(self.offset.1),
            r.w,
            r.h,
        )
    }
    pub fn clipped(&mut self, clip: Rect, f: impl FnOnce(&mut Self)) {
        let old = self.clip;
        self.clip = old.intersection(self.moved(clip));
        if self.clip.valid() {
            f(self);
        }
        self.clip = old;
    }
    fn add(&mut self, mut cmd: Quad) {
        cmd.dest = cmd.dest.scaled(self.density);
        self.add_physical(cmd);
    }
    // Glyph destinations are already physical. Clips are always logical.
    fn add_physical(&mut self, mut cmd: Quad) {
        cmd.dest.x = cmd
            .dest
            .x
            .saturating_add(self.offset.0.saturating_mul(self.density));
        cmd.dest.y = cmd
            .dest
            .y
            .saturating_add(self.offset.1.saturating_mul(self.density));
        cmd.clip = self.clip.scaled(self.density);
        cmd.flags |= self.blend;
        if cmd.tint >> 24 == 0 || !cmd.clip.intersection(bounds(&cmd)).valid() {
            return;
        }
        assert!(self.commands.len() < 1 << 24, "too many draw calls");
        cmd.order = (u32::from(self.layer) << 24) | self.commands.len() as u32;
        self.unsorted |= self
            .commands
            .last()
            .is_some_and(|last| last.order > cmd.order);
        self.commands.push(cmd);
    }
    pub fn rect(&mut self, dest: Rect, tint: u32) {
        self.add(Quad {
            pixels: ptr::null(),
            pitch: 0,
            key: 0,
            revision: 0,
            height: 0,
            tint,
            source: Rect::default(),
            dest,
            clip: self.clip,
            flags: 0,
            order: 0,
        })
    }
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, tint: u32) {
        self.rect(Rect::new(x, y, w, h), tint);
    }
    pub fn sprite(
        &mut self,
        texture: Texture<'tex>,
        source: Rect,
        dest: Rect,
        tint: u32,
        flip: Flip,
    ) -> bool {
        if !source.valid() || source.intersection(texture.bounds()) != source || !dest.valid() {
            return false;
        }
        self.add(Quad {
            pixels: texture.bytes.as_ptr(),
            pitch: texture.width,
            height: texture.height,
            key: texture.key,
            revision: texture.revision,
            tint,
            source,
            dest,
            clip: self.clip,
            flags: flip as u32
                | if texture.retained { RETAINED } else { 0 }
                | if texture.opaque_pixels { OPAQUE } else { 0 },
            order: 0,
        });
        true
    }
    /// [`Self::sprite`] turned by `angle` radians, clockwise on screen.
    /// `pivot` is the point that stays put, measured from the corner of `dest`;
    /// `(dest.w as f32 / 2.0, dest.h as f32 / 2.0)` spins it in place. The
    /// centre lands on a half pixel. Edges are anti-aliased.
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_rotated(
        &mut self,
        texture: Texture<'tex>,
        source: Rect,
        dest: Rect,
        angle: f32,
        pivot: (f32, f32),
        tint: u32,
        flip: Flip,
    ) -> bool {
        if !source.valid()
            || source.intersection(texture.bounds()) != source
            || !dest.valid()
            || !angle.is_finite()
            || !(pivot.0.is_finite() && pivot.1.is_finite())
        {
            return false;
        }
        let turned = turn(angle);
        let (sin, cos) = heading(turned);
        let (ox, oy) = (dest.w as f32 * 0.5 - pivot.0, dest.h as f32 * 0.5 - pivot.1);
        // Where the middle of the sprite ends up, in physical pixels.
        let density = self.density as f32;
        let x = (dest.x as f32 + pivot.0 + ox * cos - oy * sin) * density;
        let y = (dest.y as f32 + pivot.1 + ox * sin + oy * cos) * density;
        let (w, h) = (
            dest.w.saturating_mul(self.density),
            dest.h.saturating_mul(self.density),
        );
        let placed = Rect::new(
            libm::roundf(x - w as f32 * 0.5) as i32,
            libm::roundf(y - h as f32 * 0.5) as i32,
            w,
            h,
        );
        let mut flags = flip as u32
            | if texture.retained { RETAINED } else { 0 }
            | if texture.opaque_pixels { OPAQUE } else { 0 };
        if turned != 0 {
            flags |= ROTATED | turned << 16;
        }
        self.add_physical(Quad {
            pixels: texture.bytes.as_ptr(),
            pitch: texture.width,
            height: texture.height,
            key: texture.key,
            revision: texture.revision,
            tint,
            source,
            dest: placed,
            clip: self.clip,
            flags,
            order: 0,
        });
        true
    }
    /// Logical units to physical pixels, or `None` when unusable.
    fn pixel(&self, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        let density = self.density as f32;
        let x = (x + self.offset.0 as f32) * density;
        let y = (y + self.offset.1 as f32) * density;
        (x.is_finite() && y.is_finite()).then(|| {
            (
                x.clamp(-SHAPE_LIMIT, SHAPE_LIMIT),
                y.clamp(-SHAPE_LIMIT, SHAPE_LIMIT),
            )
        })
    }
    fn solid_shape(&mut self, bounds: Rect, source: Rect, extra: [u32; 2], flags: u32, color: u32) {
        let cmd = Quad {
            pixels: ptr::null(),
            pitch: extra[0],
            key: 0,
            revision: 0,
            height: extra[1],
            tint: color,
            source,
            dest: bounds,
            clip: self.clip,
            flags: SHAPE | flags,
            order: 0,
        };
        // The offset is already part of the geometry.
        let offset = core::mem::take(&mut self.offset);
        self.add_physical(cmd);
        self.offset = offset;
    }
    /// A box in physical pixels: centre, half size, corner radius, stroke.
    fn turned_box(
        &mut self,
        (x, y): (f32, f32),
        (hx, hy): (f32, f32),
        radius: f32,
        stroke: f32,
        angle: f32,
        color: u32,
    ) {
        if !(hx > 0.0 && hy > 0.0 && radius.is_finite() && stroke.is_finite() && angle.is_finite())
        {
            return;
        }
        let (hx, hy) = (hx.min(SHAPE_LIMIT), hy.min(SHAPE_LIMIT));
        let radius = radius.clamp(0.0, hx.min(hy));
        // A stroke that meets in the middle is a fill.
        let stroke = if stroke >= hx.min(hy) {
            0.0
        } else {
            stroke.max(0.0)
        };
        let turned = turn(angle);
        let (sin, cos) = heading(turned);
        let (sin, cos) = (libm::fabsf(sin), libm::fabsf(cos));
        let (ex, ey) = (cos * hx + sin * hy, sin * hx + cos * hy);
        let fixed = |v: f32| libm::roundf(v * SHAPE_UNIT) as i32;
        self.solid_shape(
            covering(x - ex - 0.5, y - ey - 0.5, x + ex + 0.5, y + ey + 0.5),
            Rect::new(fixed(x), fixed(y), fixed(hx).max(1), fixed(hy).max(1)),
            [fixed(radius) as u32, fixed(stroke) as u32],
            turned << 16,
            color,
        );
    }
    /// Coverage under one pixel wide is drawn as a fainter one pixel.
    fn thin(width: f32, color: u32) -> (f32, u32) {
        if width >= 1.0 {
            return (width, color);
        }
        let alpha = libm::roundf((color >> 24) as f32 * width.max(0.0)) as u32;
        (1.0, color & 0x00ff_ffff | alpha << 24)
    }
    /// An anti-aliased line with round ends. Coordinates and width are logical
    /// units and may be fractional.
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: u32) {
        let (Some(a), Some(b)) = (self.pixel(from), self.pixel(to)) else {
            return;
        };
        let (width, color) = Self::thin(width * self.density as f32, color);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let half = width * 0.5;
        self.turned_box(
            ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5),
            (libm::sqrtf(dx * dx + dy * dy) * 0.5 + half, half),
            half,
            0.0,
            libm::atan2f(dy, dx),
            color,
        );
    }
    /// [`Self::line`] through each point in turn. Translucent joints overlap.
    pub fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: u32) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, color);
        }
    }
    /// A filled anti-aliased circle.
    pub fn circle(&mut self, center: (f32, f32), radius: f32, color: u32) {
        self.ring(center, radius, f32::MAX, color);
    }
    /// A circle outline of `width`, inside `radius`.
    pub fn ring(&mut self, center: (f32, f32), radius: f32, width: f32, color: u32) {
        let Some(at) = self.pixel(center) else {
            return;
        };
        let density = self.density as f32;
        let r = radius * density;
        let stroke = (width * density).min(SHAPE_LIMIT);
        self.turned_box(at, (r, r), r, stroke, 0.0, color);
    }
    /// A filled rectangle about `center`, with corners rounded by `radius` and
    /// turned by `angle` radians clockwise.
    pub fn round_rect(
        &mut self,
        center: (f32, f32),
        size: (f32, f32),
        radius: f32,
        angle: f32,
        color: u32,
    ) {
        self.round_rect_outline(center, size, radius, angle, f32::MAX, color);
    }
    /// The outline of [`Self::round_rect`], `width` wide and inside its edge.
    pub fn round_rect_outline(
        &mut self,
        center: (f32, f32),
        size: (f32, f32),
        radius: f32,
        angle: f32,
        width: f32,
        color: u32,
    ) {
        let Some(at) = self.pixel(center) else {
            return;
        };
        let density = self.density as f32;
        let half = (size.0 * density * 0.5, size.1 * density * 0.5);
        let stroke = (width * density).min(SHAPE_LIMIT);
        self.turned_box(at, half, radius * density, stroke, angle, color);
    }
    /// A filled anti-aliased triangle. Either winding.
    pub fn triangle(&mut self, corners: [(f32, f32); 3], color: u32) {
        self.fan_part(corners, 0b111, color);
    }
    /// A filled convex polygon with anti-aliased outer edges.
    pub fn polygon(&mut self, points: &[(f32, f32)], color: u32) {
        for i in 1..points.len().saturating_sub(1) {
            let first = u32::from(i == 1);
            let last = u32::from(i + 2 == points.len()) << 2;
            self.fan_part(
                [points[0], points[i], points[i + 1]],
                first | 0b010 | last,
                color,
            );
        }
    }
    /// Edge bit `n` anti-aliases the side from corner `n` to the next.
    fn fan_part(&mut self, corners: [(f32, f32); 3], mut edges: u32, color: u32) {
        let (Some(a), Some(mut b), Some(mut c)) = (
            self.pixel(corners[0]),
            self.pixel(corners[1]),
            self.pixel(corners[2]),
        ) else {
            return;
        };
        let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        if area == 0.0 {
            return;
        }
        if area < 0.0 {
            // Swapping two corners also swaps the edges that touch the first.
            core::mem::swap(&mut b, &mut c);
            edges = edges & 0b010 | (edges & 1) << 2 | (edges >> 2) & 1;
        }
        let fixed = |v: f32| libm::roundf(v * SHAPE_UNIT) as i32;
        let low = |p: f32, q: f32, r: f32| p.min(q).min(r) - 0.5;
        let high = |p: f32, q: f32, r: f32| p.max(q).max(r) + 0.5;
        self.solid_shape(
            covering(
                low(a.0, b.0, c.0),
                low(a.1, b.1, c.1),
                high(a.0, b.0, c.0),
                high(a.1, b.1, c.1),
            ),
            Rect::new(fixed(a.0), fixed(a.1), fixed(b.0), fixed(b.1)),
            [fixed(c.0) as u32, fixed(c.1) as u32],
            TRIANGLE | edges << 16,
            color,
        );
    }
    pub fn image(&mut self, texture: Texture<'tex>, dest: Rect) {
        self.sprite(texture, texture.bounds(), dest, WHITE, Flip::None);
    }
    pub fn tiles(&mut self, atlas: Atlas<'tex>, tiles: &[u16], columns: usize, origin: (i32, i32)) {
        if columns == 0 {
            return;
        }
        let w = atlas.w;
        let h = atlas.h;
        let x0 = (self.clip.x.saturating_sub(origin.0).div_euclid(w).max(0) as usize).min(columns);
        let x1 = ((self.clip.x + self.clip.w)
            .saturating_sub(origin.0)
            .saturating_add(w - 1)
            .div_euclid(w)
            .max(0) as usize)
            .min(columns);
        let y0 = self.clip.y.saturating_sub(origin.1).div_euclid(h).max(0) as usize;
        let y1 = (((self.clip.y + self.clip.h)
            .saturating_sub(origin.1)
            .saturating_add(h - 1))
        .div_euclid(h)
        .max(0) as usize)
            .min(tiles.len().div_ceil(columns));
        for row in y0..y1 {
            for col in x0..x1 {
                if let Some(source) = tiles
                    .get(row * columns + col)
                    .and_then(|&id| atlas.cell(id as u32))
                {
                    let x = origin.0.saturating_add((col as i32).saturating_mul(w));
                    let y = origin.1.saturating_add((row as i32).saturating_mul(h));
                    self.sprite(
                        atlas.texture,
                        source,
                        Rect::new(x, y, w, h),
                        WHITE,
                        Flip::None,
                    );
                }
            }
        }
    }
    /// Draw proportional text using the embedded Korean and Latin typeface.
    pub fn text(&mut self, x: i32, y: i32, size: i32, text: &str, color: u32) {
        if !(1..=2048).contains(&size) || color >> 24 == 0 {
            return;
        }
        let face = font::face();
        let (mut px, mut py) = (x, y);
        let physical = size * self.density;
        let raster = physical.min(32);
        let rescale = |v: i32| (i64::from(v) * i64::from(physical) / i64::from(raster)) as i32;
        for ch in text.chars() {
            if ch == '\n' {
                px = x;
                py = py.saturating_add(11 * size);
                continue;
            }
            if self
                .clip
                .intersection(self.moved(Rect::new(
                    px.saturating_sub(size * 3),
                    py.saturating_sub(size * 3),
                    size * 18,
                    size * 16,
                )))
                .valid()
            {
                if let Some(mask) = self.glyphs.get(&face, ch, raster) {
                    let b = mask.bounds;
                    let dest = Rect::new(
                        px * self.density + rescale(b.x),
                        (py + 7 * size) * self.density + rescale(b.y),
                        rescale(b.w),
                        rescale(b.h),
                    );
                    let cmd = Quad {
                        pixels: mask.pixels.as_ptr().cast(),
                        pitch: b.w as u32,
                        height: b.h as u32,
                        key: mask.key,
                        revision: 0,
                        tint: color,
                        source: Rect::new(0, 0, b.w, b.h),
                        dest,
                        clip: self.clip,
                        flags: 0,
                        order: 0,
                    };
                    self.add_physical(cmd);
                }
            }
            px = px.saturating_add(font::advance(&face, ch, size));
        }
    }
}
#[derive(Clone, Copy)]
pub struct Atlas<'a> {
    texture: Texture<'a>,
    w: i32,
    h: i32,
}
impl<'a> Atlas<'a> {
    pub fn new(texture: Texture<'a>, w: i32, h: i32) -> Option<Self> {
        (w > 0 && h > 0 && texture.width as i32 % w == 0 && texture.height as i32 % h == 0)
            .then_some(Self { texture, w, h })
    }
    pub fn cell(self, id: u32) -> Option<Rect> {
        let cols = self.texture.width / (self.w as u32);
        let row = id / cols;
        if row >= self.texture.height / (self.h as u32) {
            return None;
        }
        Some(Rect::new(
            (id % cols) as i32 * self.w,
            row as i32 * self.h,
            self.w,
            self.h,
        ))
    }
    pub fn animation(
        self,
        first: u32,
        count: u32,
        tick: u64,
        ticks_per_frame: u32,
    ) -> Option<Rect> {
        if count == 0 || ticks_per_frame == 0 {
            return None;
        }
        self.cell(first.checked_add(((tick / ticks_per_frame as u64) % (count as u64)) as u32)?)
    }
}
#[path = "font.rs"]
mod font;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shapes_cover_what_they_describe() {
        let mut canvas = Canvas::new(64, 64).unwrap();
        canvas.paint(|d| {
            d.circle((16.0, 16.0), 8.0, WHITE);
            d.ring((48.0, 16.0), 8.0, 2.0, WHITE);
            d.line((4.0, 40.0), (60.0, 40.0), 4.0, WHITE);
            d.round_rect((16.0, 54.0), (10.0, 6.0), 0.0, 0.0, WHITE);
            d.line((0.0, 0.0), (f32::NAN, 1.0), 4.0, WHITE);
            d.circle((10.0, 10.0), -1.0, WHITE);
        });
        let at = |x: usize, y: usize| canvas.pixels()[y * 64 + x];
        assert_eq!((at(16, 16), at(16, 26)), (WHITE, 0));
        assert_eq!((at(48, 16), at(48, 9)), (0, WHITE));
        assert_eq!((at(30, 39), at(30, 44)), (WHITE, 0));
        assert_eq!((at(11, 51), at(20, 56), at(21, 56)), (WHITE, WHITE, 0));
    }
    #[test]
    fn polygon_halves_leave_no_seam() {
        let mut canvas = Canvas::new(32, 32).unwrap();
        let half = rgba(255, 255, 255, 128);
        canvas.paint(|d| d.polygon(&[(2.0, 2.0), (30.0, 2.0), (30.0, 30.0), (2.0, 30.0)], half));
        // Every inside pixel is drawn exactly once, the diagonal included.
        for y in 3..29 {
            for x in 3..29 {
                assert_eq!(canvas.pixels()[y * 32 + x], half, "{x},{y}");
            }
        }
    }
    #[test]
    fn an_unturned_sprite_is_a_sprite_and_a_turned_one_is_culled_by_its_bounds() {
        let bytes = [255u8; 4 * 4];
        let tex = Texture::new(2, 2, &bytes).unwrap();
        let draw = |turn: f32, dest: Rect| {
            let mut canvas = Canvas::new(16, 16).unwrap();
            let count = canvas.paint(|d| {
                d.sprite_rotated(
                    tex,
                    tex.bounds(),
                    dest,
                    turn,
                    (10.0, 1.0),
                    WHITE,
                    Flip::None,
                );
            });
            (count, canvas.pixels().to_vec())
        };
        let mut plain = Canvas::new(16, 16).unwrap();
        plain.paint(|d| d.image(tex, Rect::new(2, 3, 20, 2)));
        assert_eq!(draw(0.0, Rect::new(2, 3, 20, 2)).1, plain.pixels());
        assert_eq!(
            draw(core::f32::consts::TAU, Rect::new(2, 3, 20, 2)).1,
            plain.pixels()
        );
        // Below the canvas until it stands up about its middle.
        let below = Rect::new(-2, 20, 20, 2);
        assert_eq!(draw(0.0, below).0, 0);
        let (count, pixels) = draw(core::f32::consts::FRAC_PI_2, below);
        assert_eq!(count, 1);
        assert!(pixels.iter().any(|&p| p == WHITE));
    }
    #[test]
    fn deferred_canvas_rasterizes_to_the_immediate_picture() {
        let bytes = [255, 0, 0, 128, 0, 255, 0, 255];
        let tex = Texture::new(2, 1, &bytes).unwrap();
        let draw = |canvas: &mut Canvas| {
            canvas.clear(rgb(0x102030));
            canvas.paint(|d| {
                d.image(tex, Rect::new(1, 1, 7, 5));
                d.fill(0, 0, 4, 4, rgba(255, 255, 255, 90));
            });
            canvas.paint(|d| d.text(2, 2, 1, "A", WHITE));
        };
        let mut immediate = Canvas::scaled(16, 12, 2).unwrap();
        draw(&mut immediate);
        let mut deferred = Canvas::scaled(16, 12, 2).unwrap();
        deferred.set_deferred(true);
        draw(&mut deferred);
        draw(&mut deferred);
        // A host may repeat the request before a frame that draws nothing.
        deferred.set_deferred(true);
        assert_eq!(deferred.quads().map(<[Quad]>::len), Some(4));
        // Temporaries drawn inside paint are gone by the time it is read.
        deferred.paint(|_| {});
        {
            let temporary = alloc::vec![255u8; 4];
            deferred.paint(|d| {
                d.image(
                    Texture::new(1, 1, &temporary).unwrap(),
                    Rect::new(0, 0, 1, 1),
                )
            });
        }
        immediate.paint(|d| d.fill(0, 0, 1, 1, WHITE));
        deferred.rasterize();
        assert_eq!(deferred.pixels(), immediate.pixels());
    }
    #[test]
    fn unnamed_pixels_keep_their_name_until_they_change() {
        let mut canvas = Canvas::new(4, 4).unwrap();
        canvas.set_deferred(true);
        let mut bytes = [255u8; 400];
        let mut frame = |bytes: &[u8]| {
            canvas.clear(0);
            let tex = Texture::new(10, 10, bytes).unwrap();
            canvas.paint(|d| d.image(tex, Rect::new(0, 0, 4, 4)));
            let quad = canvas.quads().unwrap()[0];
            (quad.key, quad.revision)
        };
        let first = frame(&bytes);
        assert_ne!(first.0, 0);
        assert_eq!(frame(&bytes), first);
        // Any single byte counts, also in the last partial block.
        for at in [0, 399] {
            let before = frame(&bytes);
            bytes[at] ^= 1;
            let after = frame(&bytes);
            assert_eq!(after.0, before.0);
            assert_ne!(after.1, before.1);
        }
    }
    #[test]
    fn pixels_changed_between_paints_of_one_frame_keep_both_copies() {
        let draw = |canvas: &mut Canvas| {
            let mut bytes = [255u8, 0, 0, 255];
            canvas.clear(0);
            canvas.paint(|d| d.image(Texture::new(1, 1, &bytes).unwrap(), Rect::new(0, 0, 1, 1)));
            bytes = [0, 255, 0, 255];
            canvas.paint(|d| d.image(Texture::new(1, 1, &bytes).unwrap(), Rect::new(1, 0, 1, 1)));
        };
        let mut immediate = Canvas::new(2, 1).unwrap();
        draw(&mut immediate);
        let mut deferred = Canvas::new(2, 1).unwrap();
        deferred.set_deferred(true);
        for _ in 0..3 {
            draw(&mut deferred);
            deferred.rasterize();
            assert_eq!(deferred.pixels(), immediate.pixels());
        }
    }
    #[test]
    fn fixed_pixels_are_not_copied() {
        static PIXELS: [u8; 4] = [255; 4];
        let mut canvas = Canvas::new(1, 1).unwrap();
        canvas.set_deferred(true);
        let tex = Texture::fixed(1, 1, &PIXELS).unwrap();
        canvas.paint(|d| d.image(tex, Rect::new(0, 0, 1, 1)));
        let quad = canvas.quads().unwrap()[0];
        assert_eq!((quad.pixels, quad.key != 0), (PIXELS.as_ptr(), true));
    }
    #[test]
    fn mixed_script_metrics_match_canvas_bounds() {
        assert!(text_width("WWW", 2) > text_width("iii", 2));
        assert_eq!(fit_text("밤의 질주", 3, text_width("밤의", 3)), "밤의");
        assert_eq!(fit_text("가ABC", 1, 3), "");
        assert_eq!(text_width("달A\n안녕", 1), text_width("안녕", 1));
        let mut c = Canvas::new(35, 17).unwrap();
        c.paint(|d| d.text(0, 5, 1, "안녕", WHITE));
        assert!(c.pixels().iter().filter(|p| **p != 0).count() > 65);
    }
    #[test]
    fn density_scales_destinations_and_clips_but_preserves_source_texels() {
        assert!(Canvas::scaled(1, 1, 0).is_none());
        assert!(Canvas::scaled(1, 1, -1).is_none());
        assert!(Canvas::scaled(u32::MAX, 1, 2).is_none());
        let mut canvas = Canvas::scaled(3, 2, 2).unwrap();
        assert_eq!((canvas.width(), canvas.height()), (6, 4));
        let bytes = [255, 0, 0, 255, 0, 255, 0, 255];
        let tex = Texture::new(2, 1, &bytes).unwrap();
        canvas.paint(|d| {
            d.fill(0, 0, 3, 2, WHITE);
            d.clipped(Rect::new(1, 1, 1, 1), |d| {
                d.image(tex, Rect::new(0, 0, 2, 2));
            });
        });
        assert_eq!(&canvas.pixels()[..12], &[WHITE; 12]);
        for row in canvas.pixels()[12..].as_chunks::<6>().0 {
            assert_eq!(
                row,
                &[WHITE, WHITE, rgb(0x00ff00), rgb(0x00ff00), WHITE, WHITE]
            );
        }
    }
    #[test]
    fn blit_clip_flip_and_layer_order() {
        let mut canvas = Canvas::new(4, 2).unwrap();
        let bytes = [255, 0, 0, 255, 0, 255, 0, 255];
        let tex = Texture::new(2, 1, &bytes).unwrap();
        let calls = canvas.paint(|d| {
            d.layer(2);
            d.clipped(Rect::new(1, 0, 2, 1), |d| {
                assert!(d.sprite(tex, tex.bounds(), Rect::new(0, 0, 4, 2), WHITE, Flip::X));
                assert!(!d.sprite(
                    tex,
                    Rect::new(2, 0, 1, 1),
                    Rect::new(0, 0, 4, 2),
                    WHITE,
                    Flip::None
                ));
            });
            d.layer(1);
            d.fill(-1, 0, 7, 9, rgb(0x0000ff));
        });
        assert_eq!(calls, 2);
        assert_eq!(
            canvas.pixels()[0..4],
            [rgb(0x0000ff), rgb(0x00ff00), rgb(0xff0000), rgb(0x0000ff)]
        );
        assert!(canvas.pixels()[4..].iter().all(|&c| c == rgb(0x0000ff)));
    }
    #[test]
    fn additive_adds_light_in_draw_order() {
        let bytes = [200, 100, 0, 255];
        let tex = Texture::new(1, 1, &bytes).unwrap();
        let draw = |canvas: &mut Canvas| {
            canvas.clear(rgb(0x102030));
            canvas.paint(|d| {
                d.additive(|d| {
                    d.fill(0, 0, 4, 1, rgba(255, 255, 255, 51));
                    d.additive(|_| {});
                    d.image(tex, Rect::new(1, 0, 3, 1));
                });
                // Drawing over again afterwards covers the light.
                d.fill(2, 0, 1, 1, rgb(0x010203));
                d.additive(|d| d.fill(3, 0, 1, 1, WHITE));
            });
        };
        let mut immediate = Canvas::new(4, 1).unwrap();
        draw(&mut immediate);
        assert_eq!(
            immediate.pixels(),
            [rgb(0x435363), rgb(0xffb763), rgb(0x010203), WHITE]
        );
        let mut deferred = Canvas::new(4, 1).unwrap();
        deferred.set_deferred(true);
        draw(&mut deferred);
        deferred.rasterize();
        assert_eq!(deferred.pixels(), immediate.pixels());
    }
    #[test]
    fn masks_text_atlas_and_alpha() {
        let mut canvas = Canvas::new(10, 10).unwrap();
        let data = [255; 16];
        let atlas = Atlas::new(Texture::new(2, 2, &data).unwrap(), 1, 1).unwrap();
        assert_eq!(atlas.animation(0, 4, 6, 2), Some(Rect::new(1, 1, 1, 1)));
        canvas.paint(|d| {
            d.tiles(atlas, &[1, 2, 65535], 3, (0, 0));
            d.fill(0, 1, 1, 1, alpha(rgb(0x0000ff), 128));
            d.fill(0, 1, 1, 1, alpha(rgb(0xff0000), 128));
            d.text(2, 2, 1, "A", WHITE);
        });
        assert_eq!(&canvas.pixels()[..3], &[WHITE, WHITE, 0]);
        assert_eq!(canvas.pixels()[10], rgba(170, 0, 85, 192));
        assert!(canvas.pixels()[20..]
            .iter()
            .any(|p| (1..255).contains(&(p >> 24))));
    }
}

/// Fixed storage for formatting short UI labels during a frame. Writing a
/// string longer than the remaining capacity returns fmt::Error without a
/// partial UTF-8 sequence.
pub struct TextBuffer<const N: usize> {
    data: [u8; N],
    len: usize,
}
impl<const N: usize> Default for TextBuffer<N> {
    fn default() -> Self {
        Self {
            data: [0; N],
            len: 0,
        }
    }
}
impl<const N: usize> TextBuffer<N> {
    pub fn clear(&mut self) {
        self.len = 0;
    }
}
impl<const N: usize> core::fmt::Write for TextBuffer<N> {
    fn write_str(&mut self, value: &str) -> core::fmt::Result {
        if value.len() > N - self.len {
            return Err(core::fmt::Error);
        }
        self.data[self.len..self.len + value.len()].copy_from_slice(value.as_bytes());
        self.len += value.len();
        Ok(())
    }
}
impl<const N: usize> core::ops::Deref for TextBuffer<N> {
    type Target = str;
    fn deref(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len]).expect("only complete strings are written")
    }
}
#[cfg(test)]
mod text_buffer_tests {
    use super::*;
    use core::fmt::Write;
    #[test]
    fn utf8_and_overflow() {
        let mut text = TextBuffer::<6>::default();
        write!(text, "눈{0:03}", 2).unwrap();
        assert_eq!(&*text, "눈002");
        assert!(text.write_str("X").is_err());
        assert_eq!(&*text, "눈002");
        text.clear();
        assert!(text.write_str("한글").is_ok());
    }
}
