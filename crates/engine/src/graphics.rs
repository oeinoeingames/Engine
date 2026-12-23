//! A CPU sprite batch. RGBA pixels use straight alpha and nearest filtering.
//! A transparent target may also be presented on top of the GPU's 3D pass.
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

fn advance(ch: char, size: i32) -> i32 {
    if hangul::supported(ch) {
        (7 * size).max(hangul::SIDE) + size
    } else {
        6 * size
    }
}
/// Width of the widest line in canvas pixels, excluding trailing spacing.
pub fn text_width(text: &str, size: i32) -> i32 {
    if !(1..=2048).contains(&size) {
        return 0;
    }
    text.split('\n')
        .map(|line| {
            line.chars()
                .fold(0i32, |w, ch| w.saturating_add(advance(ch, size)))
                .saturating_sub(size)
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
    let mut w = 0i32;
    for (index, ch) in text.char_indices() {
        w = w.saturating_add(advance(ch, size));
        if ch == '\n' || w.saturating_sub(size) > width {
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
    fn valid(self) -> bool {
        self.w > 0 && self.h > 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub(crate) width: u32,
    height: u32,
    bytes: &'a [u8],
}
impl<'a> Texture<'a> {
    pub fn new(width: u32, height: u32, bytes: &'a [u8]) -> Option<Self> {
        (pixel_count(width, height)?.checked_mul(4)? == bytes.len()).then_some(Self {
            width,
            height,
            bytes,
        })
    }
    pub fn bounds(self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }
    pub fn bytes(self) -> &'a [u8] {
        self.bytes
    }
}
fn pixel_count(w: u32, h: u32) -> Option<usize> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    (w as usize).checked_mul(h as usize)
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Command {
    pixels: *const u8,
    pitch: u32,
    tint: u32,
    source: Rect,
    dest: Rect,
    clip: Rect,
    flags: u32,
    order: u32,
}
unsafe extern "C" {
    fn engine_draw(dst: *mut u32, width: u32, height: u32, cmds: *const Command, count: usize);
}

pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    scratch: Vec<Command>,
}
impl Canvas {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let n = pixel_count(width, height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(n).ok()?;
        pixels.resize(n, 0);
        Some(Self {
            width,
            height,
            pixels,
            scratch: Vec::new(),
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn clear(&mut self, color: u32) {
        self.pixels.fill(color);
    }
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }
    pub fn pixels_mut(&mut self) -> &mut [u32] {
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
        }
    }
    pub fn resident_bytes(&self) -> usize {
        self.pixels.capacity() * 4 + self.scratch.capacity() * core::mem::size_of::<Command>()
    }
    /// Texture borrows outlive the closure, including the final synchronous flush.
    pub fn paint<'tex>(&mut self, f: impl FnOnce(&mut DrawList<'_, 'tex>)) -> usize {
        self.scratch.clear();
        let mut list = DrawList {
            commands: &mut self.scratch,
            clip: Rect::new(0, 0, self.width as i32, self.height as i32),
            layer: 0,
            unsorted: false,
            _textures: PhantomData,
        };
        f(&mut list);
        if list.unsorted {
            list.commands.sort_unstable_by_key(|c| c.order);
        }
        let count = list.commands.len();
        // SAFETY: command texture slices and destination are valid for this synchronous draw.
        // source rectangles are checked by sprite(), destination writes are clipped in Zig.
        unsafe {
            engine_draw(
                self.pixels.as_mut_ptr(),
                self.width,
                self.height,
                list.commands.as_ptr(),
                count,
            )
        };
        self.scratch.clear();
        count
    }
}
pub struct DrawList<'a, 'tex> {
    commands: &'a mut Vec<Command>,
    clip: Rect,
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
    pub fn clipped(&mut self, clip: Rect, f: impl FnOnce(&mut Self)) {
        let old = self.clip;
        self.clip = old.intersection(clip);
        if self.clip.valid() {
            f(self);
        }
        self.clip = old;
    }
    fn add(&mut self, mut cmd: Command) {
        if cmd.tint >> 24 == 0 || !self.clip.intersection(cmd.dest).valid() {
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
        self.add(Command {
            pixels: ptr::null(),
            pitch: 0,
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
        self.add(Command {
            pixels: texture.bytes.as_ptr(),
            pitch: texture.width,
            tint,
            source,
            dest,
            clip: self.clip,
            flags: flip as u32,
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
    /// Original 5×7 Latin and composed 17×17 Korean pixel lettering.
    /// Hangul stays at least 17 pixels high. Unknown characters use '?'.
    pub fn text(&mut self, x: i32, y: i32, size: i32, text: &str, color: u32) {
        if !(1..=2048).contains(&size) {
            return;
        }
        let (mut px, mut py) = (x, y);
        let spacing = if text.chars().any(hangul::supported) {
            (9 * size).max(19)
        } else {
            9 * size
        };
        for ch in text.chars() {
            if ch == '\n' {
                px = x;
                py = py.saturating_add(spacing);
                continue;
            }
            if hangul::supported(ch) {
                let side = (7 * size).max(hangul::SIDE);
                let top = py.saturating_add((7 * size - side) / 2);
                let scale = |v: i32| (v * side + 8) / hangul::SIDE;
                for (i, bits) in hangul::rows(ch).into_iter().enumerate() {
                    let i = i as i32;
                    let mut col = 0;
                    while col < hangul::SIDE {
                        if bits & (1 << col) == 0 {
                            col += 1;
                            continue;
                        }
                        let start = col;
                        while col < hangul::SIDE && bits & (1 << col) != 0 {
                            col += 1;
                        }
                        self.fill(
                            px.saturating_add(scale(start)),
                            top.saturating_add(scale(i)),
                            scale(col) - scale(start),
                            scale(i + 1) - scale(i),
                            color,
                        );
                    }
                }
                px = px.saturating_add(side + size);
                continue;
            }
            let glyph = font::rows(ch.to_ascii_uppercase());
            for (i, bits) in glyph.iter().enumerate() {
                let mut j = 0;
                while j < 5 {
                    if bits & (16 >> j) == 0 {
                        j += 1;
                        continue;
                    }
                    let first = j;
                    while j < 5 && bits & (16 >> j) != 0 {
                        j += 1
                    }
                    self.fill(
                        px.saturating_add(first * size),
                        py.saturating_add(i as i32 * size),
                        (j - first) * size,
                        size,
                        color,
                    );
                }
            }
            px = px.saturating_add(6 * size);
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
#[path = "hangul.rs"]
mod hangul;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_script_metrics_match_canvas_bounds() {
        assert_eq!(text_width("AB", 2), 22);
        assert_eq!(fit_text("밤의 질주", 3, 45), "밤의");
        assert_eq!(fit_text("가ABC", 1, 16), "");
        assert_eq!(text_width("달A\n안녕", 1), 35);
        let mut c = Canvas::new(35, 17).unwrap();
        c.paint(|d| d.text(0, 5, 1, "안녕", WHITE));
        assert!(c.pixels().iter().filter(|p| **p != 0).count() > 65);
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
        assert_eq!(canvas.pixels()[23], WHITE);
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
