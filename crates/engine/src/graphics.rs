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
    let mut pixels = alloc::vec![0u32; width as usize * height as usize];
    assert_eq!(bytes.len(), pixels.len() * 4);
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
        if cmd.tint >> 24 == 0 || !cmd.clip.intersection(cmd.dest).valid() {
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
