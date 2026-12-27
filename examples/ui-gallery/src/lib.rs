//! Responsive postcard editor. The simulation owns the interactive layout,
//! so headless replays run exactly the same selection logic without drawing.
#![cfg_attr(target_os = "none", no_std)]
use engine::{
    audio::{AudioControl, AudioRenderer, Mixer, Profile},
    graphics::{alpha, rgb, Canvas, Flip, Rect, WHITE},
    host::{Action, Cursor, Direction, Flow, UiInput},
    runtime::{Game, Runtime, Tick},
    ui::{Node, Style, Ui},
    world::World,
};

mod postcard;

const CREAM: u32 = rgb(0xfff5df);
const GOLD: u32 = rgb(0xffc57b);
const BASE: u32 = rgb(0x101d2a);
const MUTED: u32 = rgb(0xa4b9c2);
const OPTIONS: [[&str; 2]; 4] = [
    ["노을", "밤하늘"],
    ["맑음", "구름"],
    ["초원", "숲"],
    ["잔잔함", "물결"],
];

pub struct Gallery {
    ui: Ui,
    deck: Node,
    buttons: [Node; 4],
    stamp: Node,
    title: Node,
    section: Node,
    footer: Node,
    viewport: Rect,
    preview: Option<Canvas>,
    dirty: bool,
    pub settings: [bool; 4],
}

impl Gallery {
    fn new() -> Self {
        let mut ui = Ui::new();
        let root = ui.root();
        let stamp = ui.label(root, "ALPINE   /   POSTCARD    01", Style::default());
        let title = ui.label(root, "고요한 호수", Style::default());
        let section = ui.label(root, "풍경 편집", Style::default());
        let deck = ui.panel(root, Style::row());
        let settings = [false, true, true, true];
        let buttons = core::array::from_fn(|i| {
            ui.button(
                deck,
                i as u32 + 1,
                OPTIONS[i][settings[i] as usize],
                Style::default(),
            )
        });
        let footer = ui.label(root, "", Style::default());
        let mut game = Self {
            ui,
            deck,
            buttons,
            stamp,
            title,
            section,
            footer,
            viewport: Rect::default(),
            preview: None,
            settings,
            dirty: true,
        };
        game.resize(640, 360);
        game.ui.focus(1);
        game
    }

    fn resize(&mut self, w: i32, h: i32) {
        let margin = (w / 20).clamp(10, 44);
        let available = (w - 2 * margin).max(1);
        let rows = if available < 496 { 2 } else { 1 };
        let gap = (w / 64).clamp(5, 12);
        let short = h < 300;
        let button_h = if short { 32 } else { 48 };
        let footer_h = if short { 24 } else { 36 };
        let deck_h = rows * button_h + (rows - 1) * gap;
        let y = h - footer_h - deck_h;
        let hero_h = (y - if short { 32 } else { 50 }).max(1);
        self.viewport = Rect::new(0, 0, w, hero_h);
        let size = if hero_h < 135 || w < 400 { 3 } else { 5 };
        let top = (hero_h / 2 - size * 5 - 12).max(0);
        self.ui.set_style(
            self.stamp,
            Style::default()
                .fixed(margin, top, available, 12)
                .font(1)
                .color(GOLD),
        );
        self.ui.set_style(
            self.title,
            Style::default()
                .fixed(margin - 2, top + 16, available, 11 * size)
                .font(size)
                .color(CREAM),
        );
        self.ui.set_style(
            self.section,
            Style::default()
                .fixed(margin, hero_h, available, y - hero_h)
                .font(2)
                .color(CREAM),
        );
        self.ui.set_style(
            self.deck,
            Style::row()
                .fixed(margin, y, available, deck_h)
                .gap(gap)
                .wrap(),
        );
        // Give all four controls an equal basis. A narrower viewport wraps to
        // two columns, and flex-grow distributes leftover logical pixels.
        let basis = ((available + gap) / (4 / rows) - gap).max(1);
        for button in self.buttons {
            self.ui.set_style(
                button,
                Style::default()
                    .size(basis, button_h)
                    .grow(1.)
                    .background(rgb(0x203445))
                    .hover(rgb(0x355268))
                    .pressed(rgb(0x576981))
                    .font(if basis < 106 { 1 } else { 2 })
                    .color(CREAM),
            );
        }
        let hints = if cfg!(target_os = "none") {
            "방향키    이동       A    변경       터치    선택"
        } else if available >= 420 {
            "방향키    이동          Enter    변경          클릭 또는 터치    선택          Esc    닫기"
        } else {
            "방향키    이동       Enter    변경       Esc    닫기"
        };
        self.ui.set_text(self.footer, hints);
        self.ui.set_style(
            self.footer,
            Style::default()
                .fixed(margin, h - footer_h, available, footer_h)
                .font(1)
                .color(MUTED),
        );
        self.ui.layout(w, h);
    }

    fn handle(&mut self, input: UiInput) {
        if let UiInput::Resize { width, height } = input {
            self.resize(width as i32, height as i32);
        } else if let Some(id) = self.ui.input(input) {
            let i = id as usize - 1;
            self.settings[i] = !self.settings[i];
            self.ui
                .set_text(self.buttons[i], OPTIONS[i][self.settings[i] as usize]);
            let root = self.ui.bounds(self.ui.root());
            self.ui.layout(root.w, root.h);
            self.dirty = true;
        }
    }
    pub fn focus(&self) -> Option<u32> {
        self.ui.focused()
    }
}

impl Game for Gallery {
    fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
        if t.buttons.pressed(Action::Back) {
            return Flow::Stop;
        }
        for &input in t.ui {
            self.handle(input);
        }
        for (key, direction) in [
            (Action::Lane0, Direction::Left),
            (Action::Lane1, Direction::Up),
            (Action::Lane2, Direction::Down),
            (Action::Lane3, Direction::Right),
        ] {
            if t.buttons.pressed(key) {
                self.handle(UiInput::Navigate(direction));
            }
        }
        if t.buttons.pressed(Action::Confirm) {
            self.handle(UiInput::Activate);
        }
        Flow::Present
    }

    fn cursor(&self) -> Cursor {
        if self.ui.hovered().is_some() {
            Cursor::Hand
        } else {
            Cursor::Arrow
        }
    }

    fn prepare_render(&mut self, _: &World, _: f32) {
        if self.dirty {
            self.preview = Some(postcard::paint(self.settings));
            self.dirty = false;
        }
    }
    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        canvas.clear(BASE);
        canvas.paint(|d| {
            if let Some(preview) = &self.preview {
                // Cover the hero without stretching the sun on portrait displays.
                let image = preview.texture();
                let source = image.bounds();
                let hero = self.viewport;
                let w = (hero.w * source.h / hero.h).clamp(1, source.w);
                let h = (hero.h * source.w / hero.w.max(1)).clamp(1, source.h);
                let crop = Rect::new((source.w - w) * 7 / 10, (source.h - h) / 2, w, h);
                d.sprite(image, crop, hero, WHITE, Flip::None);
                if w < source.w / 2 {
                    d.rect(hero, alpha(BASE, 94));
                }
            }
            self.ui.draw(d);
            for (i, button) in self.buttons.iter().enumerate() {
                let r = self.ui.bounds(*button);
                let current = self.focus() == Some(i as u32 + 1);
                let tint = if current { GOLD } else { MUTED };
                if current {
                    d.fill(r.x, r.y, r.w, 2, tint);
                    d.fill(r.x, r.y + r.h - 2, r.w, 2, tint);
                    d.fill(r.x, r.y, 2, r.h, tint);
                    d.fill(r.x + r.w - 2, r.y, 2, r.h, tint);
                }
                if r.w >= 106 {
                    let y = r.y + r.h / 2 - 4;
                    d.fill(r.x + 10, y, 15, 8, BASE);
                    d.fill(
                        r.x + 11 + 7 * i32::from(self.settings[i]),
                        y + 1,
                        6,
                        6,
                        tint,
                    );
                }
            }
        });
    }
    fn profile(&self, d: &mut engine::diagnostics::Detail) {
        if let Some(c) = &self.preview {
            d.view_bytes += c.resident_bytes() as u64;
        }
    }
}

pub fn create(headless: bool) -> (Runtime<Gallery>, AudioRenderer) {
    let (mut app, audio) = Runtime::new(
        Gallery::new(),
        World::default(),
        Mixer::new(Profile::Basic),
        (!headless).then(|| Canvas::scaled(640, 360, 2).unwrap()),
    );
    app.enable_ui(2);
    (app, audio)
}

#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> Result<(), i32> {
    let (mut app, mut audio) = create(false);
    engine::host::run(
        &mut app,
        &mut audio,
        engine::host::Options {
            title: c"UI Gallery",
            ui: true,
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);

#[cfg(test)]
mod tests {
    use super::*;
    use engine::host::PointerPhase;

    #[test]
    fn wraps_and_accepts_simultaneous_contacts_after_resize() {
        let mut app = Gallery::new();
        let wide = app.buttons.map(|n| app.ui.bounds(n));
        assert!(wide.iter().all(|r| r.y == wide[0].y));
        app.handle(UiInput::Resize {
            width: 320,
            height: 240,
        });
        let small = app.buttons.map(|n| app.ui.bounds(n));
        assert_eq!(small[0].x, small[2].x);
        assert!(small[2].y >= small[0].y + small[0].h);
        assert!(small[3].x + small[3].w <= 320 && small[3].y + small[3].h <= 240);
        app.handle(UiInput::Navigate(Direction::Down));
        assert_eq!(app.focus(), Some(3));
        let pointer = |id, phase, r: Rect| UiInput::Pointer {
            id,
            phase,
            x: (((r.x + r.w / 2) * 65536) / 320) as u16,
            y: (((r.y + r.h / 2) * 65536) / 240) as u16,
        };
        app.handle(pointer(0, PointerPhase::Move, small[0]));
        assert_eq!(app.cursor(), Cursor::Hand);
        app.handle(pointer(0, PointerPhase::Cancel, small[0]));
        assert_eq!(app.cursor(), Cursor::Arrow);
        app.handle(pointer(0, PointerPhase::Down, small[0]));
        app.handle(pointer(1, PointerPhase::Down, small[3]));
        app.handle(pointer(0, PointerPhase::Up, small[0]));
        app.handle(pointer(1, PointerPhase::Up, small[3]));
        assert_eq!(app.settings, [true, true, true, false]);
    }
}
