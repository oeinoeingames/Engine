use crate::{
    levels::{Kind, TILE},
    LanternTrail,
};
use alloc::{format, vec, vec::Vec};
use engine::{
    graphics::{alpha, rgb, text_width, Atlas, Canvas, DrawList, Flip, Rect, Texture, WHITE},
    menus::{Locale, MenuCopy, Screen, Text, Theme},
};
use scene::Vec2;

pub const WIDTH: u32 = 384;
pub const HEIGHT: u32 = 216;
const W: i32 = WIDTH as i32;
const H: i32 = HEIGHT as i32;
const INK: u32 = rgb(0x101c21);
const PAPER: u32 = rgb(0xffedc5);
const GOLD: u32 = rgb(0xf3c875);
const JADE: u32 = rgb(0x8de0b1);
const COOL: u32 = rgb(0xbed2be);

const COPY: MenuCopy = MenuCopy {
    title: Text::new("Lantern Trail", "등불길"),
    subtitle: Text::new(
        "Gather lost sparks. Relight the trail.",
        "잃어버린 불씨를 모아 길을 밝히세요.",
    ),
    results: Text::new("The trail shines again", "길이 다시 빛납니다"),
};
const THEME: Theme = Theme {
    background: alpha(INK, 130),
    panel: rgb(0x162a2e),
    surface: rgb(0x234047),
    accent: GOLD,
    text: PAPER,
    muted: COOL,
};

struct Image {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}
impl Image {
    fn new(width: i32, height: i32) -> Self {
        Self {
            width: width as usize,
            height: height as usize,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        for row in y..y + h {
            for col in x..x + w {
                let offset = (row as usize * self.width + col as usize) * 4;
                self.pixels[offset..offset + 4].copy_from_slice(&color.to_le_bytes());
            }
        }
    }

    fn texture(&self) -> Texture<'_> {
        Texture::new(self.width as u32, self.height as u32, &self.pixels)
            .expect("valid sprite image")
    }
}

pub struct Art {
    terrain: Image,
    courier: Image,
}

impl Art {
    pub fn new() -> Self {
        Self {
            terrain: tiles(),
            courier: courier(),
        }
    }

    pub fn draw(&self, game: &LanternTrail, fraction: f32, canvas: &mut Canvas) {
        let position = game.previous + (game.body.center - game.previous) * fraction;
        let camera = game.camera(position);
        let Vec2(ox, oy) = camera.world_to_screen(Vec2(0., 0.));
        let origin = (libm::roundf(ox) as i32, libm::roundf(oy) as i32);
        let room = game.map();
        let tick = game.tick;
        let atlas = Atlas::new(self.terrain.texture(), TILE, TILE).expect("valid tile atlas");
        let playing = game.menu.screen() == Screen::Playing;
        canvas.clear(rgb(0x183540));
        canvas.paint(|d| {
            d.tiles(atlas, &room.ground, room.columns, origin);
            d.layer(1);
            d.tiles(atlas, &room.decor, room.columns, origin);
            d.layer(2);
            // Drifting motes give the river margins a little movement.
            for i in 0..26 {
                let x = ((i * 91 + (tick / 4) as i32) % (room.columns as i32 * TILE)) + origin.0;
                let y = ((i * 29 + 9) % (room.rows as i32 * TILE)) + origin.1;
                d.fill(x, y, 2, 1, alpha(JADE, 45 + (i * 13 % 90) as u8));
            }

            let gate_open = game.progress.collected.len() == room.ember_count;
            let actor = (
                libm::roundf(position.0) as i32 + origin.0,
                libm::roundf(position.1) as i32 + origin.1,
            );
            // Draw foreground ruins and the character back-to-front.
            let mut actor_drawn = false;
            for &index in &room.draw_order {
                let feature = &room.features[index];
                let x = libm::roundf(feature.center.0) as i32 + origin.0;
                let y = libm::roundf(feature.center.1) as i32 + origin.1;
                if !actor_drawn && y > actor.1 {
                    self.actor(d, actor, game.moving && playing, game.facing_left, tick);
                    actor_drawn = true;
                }
                match feature.kind {
                    Kind::Ruin => ruin(d, x, y, feature.half.0 as i32, feature.half.1 as i32),
                    Kind::Ember if !game.progress.collected.contains(&feature.id) => {
                        ember(d, x, y, tick)
                    }
                    Kind::Ember => ground_socket(d, x, y, rgb(0x5b8069)),
                    Kind::Waystone => waystone(
                        d,
                        x,
                        y,
                        game.saved.as_ref().is_some_and(|s| {
                            s.at_waystone && s.scene == game.progress.scene && s.spawn == feature.id
                        }),
                    ),
                    Kind::Gate => gate(d, x, y, gate_open, tick),
                }
            }
            if !actor_drawn {
                self.actor(d, actor, game.moving && playing, game.facing_left, tick);
            }
            if game.reveal_until > tick {
                let opacity = ((game.reveal_until - tick) * 11).min(154) as u8;
                d.fill(0, 0, W, H, alpha(INK, opacity));
            }

            d.layer(3);
            if playing {
                hud(d, game);
            } else {
                let locale = game.menu.locale();
                let outcome = if locale == Locale::Korean {
                    format!(
                        "불씨 {}개 · 구역 {}곳",
                        game.progress.sparks(),
                        game.progress.completed
                    )
                } else {
                    format!(
                        "{} sparks restored across {} trails",
                        game.progress.sparks(),
                        game.progress.completed
                    )
                };
                game.menu
                    .draw(d, W, H, &THEME, &COPY, game.saved.is_some(), &outcome);
                if game.notice.is_some_and(|(notice, until)| {
                    until > tick
                        && matches!(notice, crate::Notice::Recovery | crate::Notice::SaveFailed)
                }) {
                    notice(d, game);
                }
            }
        });
    }

    fn actor<'tex>(
        &'tex self,
        d: &mut DrawList<'_, 'tex>,
        (x, y): (i32, i32),
        moving: bool,
        left: bool,
        tick: u64,
    ) {
        d.fill(x - 7, y + 2, 14, 4, alpha(INK, 150));
        let frame = if moving { (tick as i32 / 5) % 4 } else { 0 };
        let flip = if left { Flip::X } else { Flip::None };
        let lantern = if left { x - 7 } else { x + 7 };
        halo(d, lantern, y - 5, GOLD, 8, 24);
        d.sprite(
            self.courier.texture(),
            Rect::new(frame * 20, 0, 20, 24),
            Rect::new(x - 10, y - 17, 20, 24),
            WHITE,
            flip,
        );
    }
}

fn tiles() -> Image {
    let mut image = Image::new(TILE * 8, TILE);
    for (cell, base, low, raised) in [
        (0, 0x214957, 0x2b5c63, 0x447478),
        (1, 0x34544b, 0x3b6151, 0x436957),
        (2, 0x3d6052, 0x456b56, 0x51765b),
        (3, 0x827758, 0x746b53, 0x938369),
        (4, 0x767365, 0x625f52, 0x898673),
    ] {
        let at = cell * TILE;
        image.fill(at, 0, TILE, TILE, rgb(base));
        for i in 0..9 {
            let x = (i * 11 + cell * 4) % 15;
            let y = (i * 7 + cell * 3) % 15;
            image.fill(
                at + x,
                y,
                1 + i % 2,
                1,
                rgb(if i % 4 == 0 { raised } else { low }),
            );
        }
        if cell == 0 {
            image.fill(at + 3, 8, 6, 1, rgb(low));
            image.fill(at + 9, 12, 4, 1, rgb(low));
        } else if cell == 4 {
            image.fill(at + 2, 3, 9, 1, rgb(raised));
            image.fill(at + 6, 11, 9, 1, rgb(low));
        }
    }

    // Transparent foreground cells share the terrain and decoration atlas.
    let at = 5 * TILE;
    image.fill(at + 8, 7, 1, 6, rgb(0x85a479));
    image.fill(at + 6, 10, 5, 1, rgb(0x85a479));
    image.fill(at + 7, 5, 3, 3, rgb(0xdd9079));
    image.fill(at + 8, 6, 1, 1, GOLD);
    image.fill(at + 3, 12, 1, 2, rgb(0xd79384));
    let at = 6 * TILE;
    image.fill(at + 6, 4, 1, 9, rgb(0x83a87e));
    image.fill(at + 3, 8, 1, 5, rgb(0x779971));
    image.fill(at + 9, 7, 1, 6, rgb(0x597f69));
    image.fill(at + 2, 2, 6, 2, rgb(0x85745b));
    let at = 7 * TILE;
    image.fill(at + 4, 8, 7, 4, rgb(0x445a58));
    image.fill(at + 5, 7, 5, 2, rgb(0x6a7868));
    image.fill(at + 11, 11, 2, 2, rgb(0x6e8069));
    image
}

fn courier() -> Image {
    let mut image = Image::new(80, 24);
    for frame in 0..4 {
        let x = frame * 20;
        let bob = i32::from(frame % 2 != 0);
        let cloak = rgb(0xd06959);
        let wool = rgb(0xf49768);
        let skin = rgb(0xffc688);
        image.fill(x + 5, 17 - bob, 4, 5 + bob, INK);
        image.fill(x + 11, 18 - (1 - bob), 4, 4 + (1 - bob), INK);
        image.fill(x + 4, 11 - bob, 11, 8, INK);
        image.fill(x + 5, 11 - bob, 9, 7, cloak);
        image.fill(x + 5, 15 - bob, 8, 2, wool);
        image.fill(x + 4, 5 - bob, 10, 7, cloak);
        image.fill(x + 5, 4 - bob, 8, 2, wool);
        image.fill(x + 7, 7 - bob, 8, 4, skin);
        image.fill(x + 12, 7 - bob, 1, 2, INK);
        image.fill(x + 13, 12 - bob, 3, 2, skin);
        image.fill(x + 15, 11 - bob, 4, 6, INK);
        image.fill(x + 16, 12 - bob, 2, 4, GOLD);
        image.fill(x + 16, 13 - bob, 2, 2, PAPER);
    }
    image
}

fn halo(d: &mut DrawList<'_, '_>, x: i32, y: i32, color: u32, radius: i32, opacity: u8) {
    for row in -radius..=radius {
        let half = radius - row.abs();
        d.fill(x - half, y + row, half * 2 + 1, 1, alpha(color, opacity));
    }
    for row in -radius / 2..=radius / 2 {
        let half = radius / 2 - row.abs();
        d.fill(
            x - half,
            y + row,
            half * 2 + 1,
            1,
            alpha(color, opacity.saturating_add(20)),
        );
    }
}

fn ground_socket(d: &mut DrawList<'_, '_>, x: i32, y: i32, tint: u32) {
    d.fill(x - 9, y + 4, 18, 4, alpha(INK, 120));
    d.fill(x - 7, y + 2, 14, 4, tint);
    d.fill(x - 4, y + 2, 8, 2, rgb(0x8d9a76));
}

fn ember(d: &mut DrawList<'_, '_>, x: i32, y: i32, tick: u64) {
    ground_socket(d, x, y, rgb(0x926f50));
    let y = y - 6 - ((tick / 11) % 4).abs_diff(2) as i32;
    halo(d, x, y, GOLD, 13, 35);
    for row in -5i32..=5 {
        let half = (6 - row.abs()) / 2;
        d.fill(x - half, y + row, half * 2 + 1, 1, GOLD);
    }
    d.fill(x - 1, y - 2, 3, 5, PAPER);
}

fn waystone(d: &mut DrawList<'_, '_>, x: i32, y: i32, active: bool) {
    ground_socket(d, x, y, rgb(0x668473));
    d.fill(x - 7, y - 17, 14, 20, rgb(0x4c665f));
    d.fill(x - 5, y - 20, 10, 3, rgb(0xa5ad86));
    d.fill(x - 7, y - 17, 4, 17, rgb(0x81917d));
    d.fill(x - 3, y - 14, 6, 10, INK);
    let tint = if active { JADE } else { rgb(0x84bba1) };
    d.fill(x - 1, y - 13, 2, 7, tint);
    d.fill(x - 2, y - 11, 4, 2, tint);
    if active {
        halo(d, x, y - 10, JADE, 19, 27);
    }
}

fn ruin(d: &mut DrawList<'_, '_>, x: i32, y: i32, hx: i32, hy: i32) {
    let x = x - hx;
    let y = y - hy;
    let w = hx * 2;
    let h = hy * 2;
    d.fill(x + 4, y + 6, w + 4, h, alpha(INK, 140));
    d.fill(x, y, w, h, rgb(0x354a4d));
    d.fill(x, y, w, (h - 7).max(1), rgb(0x586966));
    d.fill(x, y, w, 2, rgb(0x89937b));
    for col in (6..w - 4).step_by(12) {
        d.fill(x + col, y + 3, 1, (h - 13).max(1), rgb(0x435a57));
        d.fill(x + col - 3, y + h - 7, 1, 5, rgb(0x283f42));
        d.fill(x + col - 4, y + 1, 4, 3, rgb(0x73805e));
    }
}

fn gate(d: &mut DrawList<'_, '_>, x: i32, y: i32, open: bool, tick: u64) {
    d.fill(x - 19, y + 5, 38, 9, alpha(INK, 150));
    let edge = if open { GOLD } else { rgb(0x96aba0) };
    d.fill(x - 16, y - 17, 32, 28, rgb(0x647b75));
    d.fill(x - 12, y - 22, 24, 5, rgb(0xa2a98f));
    d.fill(x - 8, y - 14, 16, 24, INK);
    d.fill(x - 5, y - 17, 10, 4, INK);
    d.fill(x - 16, y - 16, 3, 25, rgb(0x98a68b));
    d.fill(x + 13, y - 16, 3, 25, rgb(0x415c5a));
    d.fill(x - 11, y - 19, 22, 2, edge);
    d.fill(x - 20, y + 8, 40, 4, rgb(0x475d58));
    if open {
        halo(d, x, y - 8, GOLD, 24, 34);
        for i in 0..5 {
            let dy = ((tick / 3) as i32 + i * 7) % 21;
            d.fill(
                x - 5 + i * 2,
                y - dy + 5,
                2,
                2,
                if i % 2 == 0 { GOLD } else { PAPER },
            );
        }
    } else {
        for i in 0..3 {
            d.fill(x - 6 + i * 5, y - 12, 2, 21, rgb(0x789186));
        }
    }
}

fn hud(d: &mut DrawList<'_, '_>, game: &LanternTrail) {
    let locale = game.menu.locale();
    let scale = game.menu.settings.text_scale;
    let size = (scale + 0.5) as i32;
    let line = size * 9;
    let label = match locale {
        Locale::Korean => &game.map().label_ko,
        Locale::English => &game.map().label,
    };
    let count = Text::new("SPARKS", "불씨").in_locale(locale);
    let sparks = format!(
        "{count}   {} / {}",
        game.progress.collected.len(),
        game.map().ember_count
    );
    let left = text_width(label, size) + 20;
    let right = text_width(&sparks, size) + 33;
    d.fill(10, 10, left, line + 10, alpha(INK, 225));
    d.fill(10, 10, left, 1, JADE);
    d.text(20, 15, size, label, PAPER);
    d.fill(W - right - 10, 10, right, line + 10, alpha(INK, 225));
    d.fill(W - right - 10, 10, right, 1, GOLD);
    let x = W - right;
    d.fill(x + 2, 15 + line / 2, 5, 5, GOLD);
    d.text(x + 13, 15, size, &sparks, PAPER);
    notice(d, game);
}

fn notice(d: &mut DrawList<'_, '_>, game: &LanternTrail) {
    if let Some((message, until)) = game.notice.filter(|(_, until)| *until > game.tick) {
        let text = message.text().in_locale(game.menu.locale());
        let size = (game.menu.settings.text_scale + 0.5) as i32;
        let line = size * 9;
        let width = text_width(text, size) + 24;
        let x = (W - width) / 2;
        let y = H - line - 20;
        let opacity = ((until - game.tick) * 18).min(240) as u8;
        d.fill(x, y, width, line + 10, alpha(INK, opacity));
        d.fill(x, y, 2, line + 10, alpha(GOLD, opacity));
        d.text(x + 12, y + 5, size, text, alpha(PAPER, opacity));
    }
}
