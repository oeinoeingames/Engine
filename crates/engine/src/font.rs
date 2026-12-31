//! Rasterize outlines at presentation density. Boxed masks stay at stable addresses
//! until the synchronous batch completes, including across tree rebalancing.
use super::{alpha, Rect, WHITE};
use ab_glyph::{Font, FontRef, ScaleFont};
use alloc::{boxed::Box, collections::BTreeMap, vec};

pub fn face() -> FontRef<'static> {
    FontRef::try_from_slice(include_bytes!("../fonts/NanumGothic-Bold.ttf"))
        .expect("bundled Nanum Gothic")
}
fn glyph(font: &FontRef<'_>, ch: char) -> ab_glyph::GlyphId {
    let id = font.glyph_id(ch);
    if id.0 == 0 {
        font.glyph_id('?')
    } else {
        id
    }
}
fn scale(font: &FontRef<'_>, size: i32) -> f32 {
    size as f32 * 9.0 * font.height_unscaled() / font.units_per_em().unwrap()
}
pub fn advance(font: &FontRef<'_>, ch: char, size: i32) -> i32 {
    (font.as_scaled(scale(font, size)).h_advance(glyph(font, ch)) + 0.5) as i32
}
pub struct Mask {
    pub pixels: Box<[u32]>,
    pub key: u64,
    pub bounds: Rect,
}
#[derive(Default)]
pub struct Cache {
    masks: BTreeMap<(char, i32), Option<Mask>>,
    pub bytes: usize,
}
impl Cache {
    pub fn begin(&mut self) {
        if self.bytes > 2 * 1024 * 1024 || self.masks.len() > 2048 {
            *self = Self::default();
        }
    }
    pub fn get(&mut self, font: &FontRef<'_>, ch: char, size: i32) -> Option<&Mask> {
        self.masks
            .entry((ch, size))
            .or_insert_with(|| {
                let outline = font.outline_glyph(glyph(font, ch).with_scale(scale(font, size)))?;
                let b = outline.px_bounds();
                let bounds = Rect::new(
                    b.min.x as i32,
                    b.min.y as i32,
                    b.width() as i32,
                    b.height() as i32,
                );
                let mut pixels = vec![0; (bounds.w * bounds.h) as usize].into_boxed_slice();
                outline.draw(|x, y, a| {
                    pixels[y as usize * bounds.w as usize + x as usize] =
                        alpha(WHITE, (a * 255. + 0.5) as u8)
                });
                self.bytes += pixels.len() * 4;
                Some(Mask {
                    pixels,
                    bounds,
                    key: super::texture_key(),
                })
            })
            .as_ref()
    }
}
