//! A deterministic title, pause, settings and results flow for standalone games.
//! The game owns simulation, checkpoint policy and persistence. Feed navigation
//! before advancing gameplay and draw the menu above the game's own picture.

mod labels;
mod view;

use crate::{
    actions::{
        ActionId, ActionMapper, BindingOverride, BindingSource, ContextId, Control, PhysicalInput,
    },
    audio::{AudioControl, Bus},
    progress::{RenderResolution, Settings},
};
pub use labels::{Locale, StringId, Text};
pub use view::{MenuCopy, Theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Title,
    Playing,
    Paused,
    Settings,
    Rebind,
    Results,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuInput {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Pause,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub enum Command {
    #[default]
    None,
    Start,
    Continue,
    Retry,
    Title,
    SettingsChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RebindTarget {
    pub label: Text,
    pub context: ContextId,
    pub action: ActionId,
    pub slot: u16,
    pub default: BindingSource,
}

/// State changes happen only through input and [Menu::show_results].
pub struct Menu {
    pub settings: Settings,
    screen: Screen,
    settings_return: Screen,
    focus: usize,
    bindings: &'static [RebindTarget],
    render_resolution_enabled: bool,
    capturing: bool,
    conflict: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Start,
    Continue,
    Resume,
    Settings,
    Retry,
    Title,
    Music,
    Effects,
    TextSize,
    Language,
    Controls,
    RenderResolution,
    Binding(usize),
    Defaults,
    Back,
}

impl Menu {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            screen: Screen::Title,
            settings_return: Screen::Title,
            focus: 0,
            bindings: &[],
            render_resolution_enabled: false,
            capturing: false,
            conflict: false,
        }
    }

    /// Each row corresponds to a stable context, action and binding-slot tuple.
    /// The mapper also checks slots absent from this list during capture.
    pub fn with_bindings(mut self, bindings: &'static [RebindTarget]) -> Self {
        self.bindings = bindings;
        self
    }

    /// Show the resolution picker for games that apply this setting through the
    /// desktop host. Dedicated console targets retain their fixed render size.
    pub fn with_render_resolution(mut self) -> Self {
        self.render_resolution_enabled =
            cfg!(any(target_os = "macos", windows, target_family = "wasm"));
        self
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn locale(&self) -> Locale {
        Locale::from_code(&self.settings.locale)
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    pub fn show_results(&mut self) {
        self.enter(Screen::Results);
    }

    /// Apply persisted levels at launch and again after a settings change.
    /// Returns false if the audio command queue could not accept every update.
    pub fn apply_audio(&self, audio: &mut AudioControl) -> bool {
        let master = audio.set_volume(self.settings.master_volume);
        let music = audio.set_bus(Bus::Music, self.settings.music_volume, 0.);
        let effects = audio.set_bus(Bus::Effects, self.settings.effects_volume, 0.);
        let spatial = audio.set_bus(Bus::Spatial, self.settings.effects_volume, 0.);
        master && music && effects && spatial
    }

    fn enter(&mut self, screen: Screen) {
        self.screen = screen;
        self.focus = 0;
        self.capturing = false;
        self.conflict = false;
    }

    fn row_count(&self, can_continue: bool) -> usize {
        match self.screen {
            Screen::Title => 2 + usize::from(can_continue),
            Screen::Paused => 3,
            Screen::Settings => {
                5 + usize::from(!self.bindings.is_empty())
                    + usize::from(self.render_resolution_enabled)
            }
            Screen::Rebind => self.bindings.len() + 2,
            Screen::Results => 2,
            Screen::Playing => 0,
        }
    }

    fn row(&self, index: usize, can_continue: bool) -> Row {
        match self.screen {
            Screen::Title if can_continue => [Row::Start, Row::Continue, Row::Settings][index],
            Screen::Title => [Row::Start, Row::Settings][index],
            Screen::Paused => [Row::Resume, Row::Settings, Row::Title][index],
            Screen::Settings if index < 4 => {
                [Row::Music, Row::Effects, Row::TextSize, Row::Language][index]
            }
            Screen::Settings if index == 4 && !self.bindings.is_empty() => Row::Controls,
            Screen::Settings
                if self.render_resolution_enabled
                    && index == 4 + usize::from(!self.bindings.is_empty()) =>
            {
                Row::RenderResolution
            }
            Screen::Settings => Row::Back,
            Screen::Rebind if index < self.bindings.len() => Row::Binding(index),
            Screen::Rebind if index == self.bindings.len() => Row::Defaults,
            Screen::Rebind => Row::Back,
            Screen::Results => [Row::Retry, Row::Title][index],
            Screen::Playing => unreachable!("gameplay has no menu rows"),
        }
    }

    /// Capture a physical edge when [Menu::is_capturing] is true. The caller
    /// should consume captured edges before forwarding mapped navigation and
    /// apply accepted settings with [ActionMapper::apply_unique_overrides].
    pub fn capture(&mut self, input: PhysicalInput, mapper: &ActionMapper) -> Command {
        if !self.capturing {
            return Command::None;
        }
        let PhysicalInput::Value { control, value, .. } = input else {
            return Command::None;
        };
        if value <= 0 {
            return Command::None;
        }
        if labels::is_cancel_control(control) {
            self.capturing = false;
            self.conflict = false;
            return Command::None;
        }
        if !matches!(
            control,
            Control::Keyboard(_) | Control::GamepadButton(_) | Control::MouseButton(_)
        ) {
            return Command::None;
        }

        let target = self.bindings[self.focus];
        if self.control(target) == Some(control) {
            self.capturing = false;
            self.conflict = false;
            return Command::None;
        }
        if mapper.control_is_assigned(target.context, target.action, target.slot, control) {
            self.conflict = true;
            return Command::None;
        }

        self.settings
            .rebindings
            .retain(|binding| !matches_target(binding, target));
        if control != target.default.control {
            self.settings.rebindings.push(BindingOverride {
                context: target.context,
                action: target.action,
                slot: target.slot,
                source: Some(BindingSource {
                    control,
                    ..target.default
                }),
            });
        }
        self.capturing = false;
        self.conflict = false;
        Command::SettingsChanged
    }

    pub fn handle(&mut self, input: MenuInput, can_continue: bool) -> Command {
        if self.capturing {
            if input == MenuInput::Back {
                self.capturing = false;
                self.conflict = false;
            }
            return Command::None;
        }
        if matches!(input, MenuInput::Back | MenuInput::Pause) {
            return self.back();
        }
        let count = self.row_count(can_continue);
        if count == 0 {
            return Command::None;
        }
        self.focus = self.focus.min(count - 1);
        match input {
            MenuInput::Up => self.focus = (self.focus + count - 1) % count,
            MenuInput::Down => self.focus = (self.focus + 1) % count,
            MenuInput::Left => return self.adjust(self.row(self.focus, can_continue), -1, false),
            MenuInput::Right => return self.adjust(self.row(self.focus, can_continue), 1, false),
            MenuInput::Confirm => return self.activate(self.row(self.focus, can_continue)),
            MenuInput::Back | MenuInput::Pause => unreachable!("handled before row navigation"),
        }
        Command::None
    }

    fn back(&mut self) -> Command {
        match self.screen {
            Screen::Playing => self.enter(Screen::Paused),
            Screen::Paused => self.enter(Screen::Playing),
            Screen::Settings => {
                self.enter(self.settings_return);
            }
            Screen::Rebind => {
                self.enter(Screen::Settings);
                self.focus = 4;
            }
            Screen::Results => return self.activate(Row::Title),
            Screen::Title => {}
        }
        Command::None
    }

    fn activate(&mut self, row: Row) -> Command {
        match row {
            Row::Start | Row::Continue | Row::Retry => {
                self.enter(Screen::Playing);
                match row {
                    Row::Start => Command::Start,
                    Row::Continue => Command::Continue,
                    _ => Command::Retry,
                }
            }
            Row::Resume => {
                self.enter(Screen::Playing);
                Command::None
            }
            Row::Title => {
                self.enter(Screen::Title);
                Command::Title
            }
            Row::Settings => {
                self.settings_return = self.screen;
                self.enter(Screen::Settings);
                Command::None
            }
            Row::Controls => {
                self.enter(Screen::Rebind);
                Command::None
            }
            Row::Binding(_) => {
                self.capturing = true;
                self.conflict = false;
                Command::None
            }
            Row::Defaults => {
                if self.settings.rebindings.is_empty() {
                    Command::None
                } else {
                    self.settings.rebindings.clear();
                    Command::SettingsChanged
                }
            }
            Row::Back => self.back(),
            Row::Music | Row::Effects | Row::TextSize | Row::Language | Row::RenderResolution => {
                self.adjust(row, 1, true)
            }
        }
    }

    fn adjust(&mut self, row: Row, direction: i32, wrap: bool) -> Command {
        let changed = match row {
            Row::Music => step_value(&mut self.settings.music_volume, 0, 10, direction, wrap),
            Row::Effects => step_value(&mut self.settings.effects_volume, 0, 10, direction, wrap),
            Row::TextSize => step_value(&mut self.settings.text_scale, 10, 20, direction * 5, wrap),
            Row::Language => {
                self.settings.locale = self.locale().other().code().into();
                true
            }
            Row::RenderResolution => {
                let presets = RenderResolution::PRESETS;
                let previous = self.settings.render_resolution;
                let index = presets
                    .iter()
                    .position(|&preset| preset == previous)
                    .unwrap() as i32;
                let last = presets.len() as i32 - 1;
                let next = if wrap && index == last {
                    0
                } else {
                    (index + direction).clamp(0, last)
                };
                self.settings.render_resolution = presets[next as usize];
                previous != self.settings.render_resolution
            }
            _ => false,
        };
        if changed {
            Command::SettingsChanged
        } else {
            Command::None
        }
    }

    fn control(&self, target: RebindTarget) -> Option<Control> {
        self.settings
            .rebindings
            .iter()
            .find(|binding| matches_target(binding, target))
            .map_or(Some(target.default.control), |binding| {
                binding.source.map(|source| source.control)
            })
    }
}

fn matches_target(binding: &BindingOverride, target: RebindTarget) -> bool {
    binding.context == target.context
        && binding.action == target.action
        && binding.slot == target.slot
}

fn step_value(value: &mut f32, min: i32, max: i32, by: i32, wrap: bool) -> bool {
    let current = (*value * 10. + 0.5) as i32;
    let candidate = if wrap && current == max {
        min
    } else {
        current + by
    };
    let next = candidate.clamp(min, max) as f32 / 10.;
    let changed = next != *value;
    *value = next;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        actions::{Binding, BindingError, DeviceId, FULL_SCALE},
        graphics::Canvas,
        host::Key,
    };

    const PLAY: ContextId = ContextId(1);
    const MOVE: ActionId = ActionId(1);
    const KEY_A: Control = Control::Keyboard(Key::A as u16);
    const KEY_D: Control = Control::Keyboard(Key::D as u16);
    const KEY_F: Control = Control::Keyboard(Key::F as u16);

    const TARGETS: &[RebindTarget] = &[
        RebindTarget {
            label: Text::new("Left", "왼쪽"),
            context: PLAY,
            action: MOVE,
            slot: 0,
            default: BindingSource::negative_button(KEY_A),
        },
        RebindTarget {
            label: Text::new("Right", "오른쪽"),
            context: PLAY,
            action: MOVE,
            slot: 1,
            default: BindingSource::button(KEY_D),
        },
    ];

    fn press_key(control: Control) -> PhysicalInput {
        PhysicalInput::Value {
            device: DeviceId(0),
            control,
            value: FULL_SCALE,
        }
    }

    #[test]
    fn navigation_keeps_settings_with_the_screen_that_opened_them() {
        let mut menu = Menu::new(Settings::default());

        assert_eq!(menu.handle(MenuInput::Down, true), Command::None);
        assert_eq!(menu.handle(MenuInput::Confirm, true), Command::Continue);
        assert_eq!(menu.screen(), Screen::Playing);
        assert_eq!(menu.handle(MenuInput::Pause, true), Command::None);
        assert_eq!(menu.screen(), Screen::Paused);
        assert_eq!(menu.handle(MenuInput::Down, true), Command::None);
        assert_eq!(menu.handle(MenuInput::Confirm, true), Command::None);
        assert_eq!(menu.screen(), Screen::Settings);
        assert_eq!(menu.handle(MenuInput::Left, true), Command::SettingsChanged);
        assert_eq!(menu.settings.music_volume, 0.9);
        assert_eq!(menu.handle(MenuInput::Back, true), Command::None);
        assert_eq!(menu.screen(), Screen::Paused);
        assert_eq!(menu.handle(MenuInput::Back, true), Command::None);
        assert_eq!(menu.screen(), Screen::Playing);
        menu.show_results();
        assert_eq!(menu.handle(MenuInput::Confirm, true), Command::Retry);
        assert_eq!(menu.screen(), Screen::Playing);
    }

    #[test]
    fn rebind_rejects_conflicts_and_preserves_signed_movement() {
        const PAUSE: ActionId = ActionId(2);
        const KEY_P: Control = Control::Keyboard(Key::P as u16);
        const ARROW_LEFT: Control = Control::Keyboard(Key::ArrowLeft as u16);
        let defaults = TARGETS.iter().map(|target| Binding {
            context: target.context,
            action: target.action,
            slot: target.slot,
            source: target.default,
        });
        let mut mapper = ActionMapper::new(defaults.chain([
            Binding {
                context: PLAY,
                action: PAUSE,
                slot: 0,
                source: BindingSource::button(KEY_P),
            },
            Binding {
                context: PLAY,
                action: MOVE,
                slot: 2,
                source: BindingSource::negative_button(ARROW_LEFT),
            },
            Binding {
                context: ContextId(2),
                action: MOVE,
                slot: 0,
                source: BindingSource::button(KEY_F),
            },
        ]));
        let mut menu = Menu::new(Settings::default()).with_bindings(TARGETS);
        menu.enter(Screen::Rebind);
        assert_eq!(menu.handle(MenuInput::Confirm, false), Command::None);
        for conflict in [KEY_D, KEY_P, ARROW_LEFT] {
            assert_eq!(menu.capture(press_key(conflict), &mapper), Command::None);
            assert!(menu.is_capturing());
            assert!(menu.conflict);
            assert!(menu.settings.rebindings.is_empty());
        }
        assert_eq!(
            menu.capture(press_key(KEY_F), &mapper),
            Command::SettingsChanged
        );
        assert!(!menu.is_capturing());
        mapper
            .apply_unique_overrides(&menu.settings.rebindings)
            .unwrap();

        let invalid = BindingOverride {
            source: Some(BindingSource::negative_button(KEY_P)),
            ..menu.settings.rebindings[0]
        };
        assert_eq!(
            mapper.apply_unique_overrides(&[invalid]),
            Err(BindingError::ControlConflict)
        );
        assert_eq!(
            mapper.source(PLAY, MOVE, 0),
            Some(BindingSource::negative_button(KEY_F))
        );

        mapper.set_context(Some(PLAY));
        mapper.begin_tick();
        mapper.ingest(press_key(KEY_F));
        assert_eq!(mapper.value(MOVE), -FULL_SCALE);

        assert_eq!(menu.handle(MenuInput::Down, false), Command::None);
        assert_eq!(menu.handle(MenuInput::Down, false), Command::None);
        assert_eq!(
            menu.handle(MenuInput::Confirm, false),
            Command::SettingsChanged
        );
        assert!(menu.settings.rebindings.is_empty());
    }

    #[test]
    fn render_presets_preserve_existing_rows_and_stay_within_the_supported_range() {
        let mut menu = Menu::new(Settings::default()).with_bindings(TARGETS);
        menu.enter(Screen::Settings);
        assert_eq!(menu.row_count(false), 6);
        assert_eq!(menu.row(4, false), Row::Controls);

        menu = menu.with_render_resolution();
        assert_eq!(
            menu.render_resolution_enabled,
            cfg!(any(target_os = "macos", windows, target_family = "wasm"))
        );
        // Exercise the picker logic on every test host.
        menu.render_resolution_enabled = true;
        assert_eq!(menu.row_count(false), 7);
        assert_eq!(menu.row(4, false), Row::Controls);
        assert_eq!(menu.handle(MenuInput::Up, false), Command::None);
        assert_eq!(menu.row(menu.focus, false), Row::Back);
        assert_eq!(menu.handle(MenuInput::Up, false), Command::None);
        assert_eq!(menu.row(menu.focus, false), Row::RenderResolution);
        assert_eq!(menu.settings.render_resolution.dimensions(), (1280, 720));
        for expected in [(1920, 1080), (2560, 1440), (3840, 2160)] {
            assert_eq!(
                menu.handle(MenuInput::Right, false),
                Command::SettingsChanged
            );
            assert_eq!(menu.settings.render_resolution.dimensions(), expected);
        }
        assert_eq!(menu.handle(MenuInput::Right, false), Command::None);
        assert_eq!(
            menu.handle(MenuInput::Confirm, false),
            Command::SettingsChanged
        );
        assert_eq!(menu.settings.render_resolution.dimensions(), (960, 540));
        assert_eq!(menu.handle(MenuInput::Left, false), Command::None);
    }

    #[test]
    fn korean_large_text_still_renders_focus_at_small_canvas_size() {
        let mut menu = Menu::new(Settings {
            text_scale: 2.,
            locale: "ko".into(),
            ..Settings::default()
        })
        .with_bindings(TARGETS);
        menu.enter(Screen::Settings);
        assert_eq!(menu.handle(MenuInput::Up, false), Command::None);
        let mut canvas = Canvas::new(240, 135).unwrap();
        let theme = Theme::default();
        let copy = MenuCopy {
            title: Text::new("Title", "제목"),
            subtitle: Text::new("Description", "설명"),
            results: Text::new("Result", "결과"),
        };
        let commands = canvas.paint(|draw| menu.draw(draw, 240, 135, &theme, &copy, false, ""));
        assert!(commands > 20);
        assert!(canvas.pixels().contains(&theme.panel));
        assert!(canvas.pixels().contains(&theme.accent));
    }
}
