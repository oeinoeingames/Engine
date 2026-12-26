use crate::{
    actions::Control,
    host::{GamepadButton, Key},
};
use alloc::{format, string::String};

/// Supported menu locales. Unknown locale codes fall back to English.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    English,
    Korean,
}

impl Locale {
    pub fn from_code(code: &str) -> Self {
        match code.split(['-', '_']).next() {
            Some(language) if language.eq_ignore_ascii_case("ko") => Self::Korean,
            _ => Self::English,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Korean => "ko",
        }
    }

    pub(crate) const fn other(self) -> Self {
        match self {
            Self::English => Self::Korean,
            Self::Korean => Self::English,
        }
    }

    pub const fn text(self, id: StringId) -> &'static str {
        id.text().in_locale(self)
    }
}

/// Inline translation of an application string. Empty translations fall back
/// to the other language. DrawList uses bundled Nanum Gothic for Latin and
/// Hangul, with a question-mark glyph for unsupported characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    english: &'static str,
    korean: &'static str,
}

impl Text {
    pub const fn new(english: &'static str, korean: &'static str) -> Self {
        Self { english, korean }
    }

    pub const fn in_locale(self, locale: Locale) -> &'static str {
        match locale {
            Locale::English if !self.english.is_empty() => self.english,
            Locale::Korean if !self.korean.is_empty() => self.korean,
            Locale::English => self.korean,
            Locale::Korean => self.english,
        }
    }
}

/// Stable identifiers for shared menu copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringId {
    Start,
    Continue,
    Resume,
    Paused,
    Settings,
    Retry,
    Title,
    Music,
    Effects,
    TextSize,
    Language,
    Controls,
    RenderResolution,
    Defaults,
    Back,
    Navigate,
    Adjust,
    Capture,
    Conflict,
    Unassigned,
    Keyboard,
    Gamepad,
    Mouse,
    MouseMotion,
    PadAxis,
}

impl StringId {
    pub const fn text(self) -> Text {
        match self {
            Self::Start => Text::new("New game", "새 게임"),
            Self::Continue => Text::new("Continue", "계속하기"),
            Self::Resume => Text::new("Resume", "이어하기"),
            Self::Paused => Text::new("Paused", "일시 정지"),
            Self::Settings => Text::new("Settings", "설정"),
            Self::Retry => Text::new("Play again", "다시 하기"),
            Self::Title => Text::new("Main menu", "타이틀로"),
            Self::Music => Text::new("Music", "음악"),
            Self::Effects => Text::new("Sound effects", "효과음"),
            Self::TextSize => Text::new("Text size", "글자 크기"),
            Self::Language => Text::new("Language", "언어"),
            Self::Controls => Text::new("Controls", "조작 설정"),
            Self::RenderResolution => Text::new("Render resolution", "렌더링 해상도"),
            Self::Defaults => Text::new("Restore defaults", "기본값 복원"),
            Self::Back => Text::new("Back", "뒤로"),
            Self::Navigate => Text::new("Up / Down to move", "위 / 아래로 이동"),
            Self::Adjust => Text::new("Left / Right to adjust", "왼쪽 / 오른쪽으로 조절"),
            Self::Capture => Text::new(
                "Press a key or button. Back cancels.",
                "키나 버튼을 누르세요. 뒤로 취소.",
            ),
            Self::Conflict => Text::new(
                "Already assigned. Try another key or button.",
                "이미 사용 중입니다. 다른 키나 버튼을 누르세요.",
            ),
            Self::Unassigned => Text::new("Unassigned", "미지정"),
            Self::Keyboard => Text::new("Key", "키"),
            Self::Gamepad => Text::new("Pad", "패드"),
            Self::Mouse => Text::new("Mouse", "마우스"),
            Self::MouseMotion => Text::new("Mouse motion", "마우스 움직임"),
            Self::PadAxis => Text::new("Pad axis", "패드 축"),
        }
    }
}

pub(super) fn is_cancel_control(control: Control) -> bool {
    control == Control::Keyboard(Key::Escape as u16)
        || control == Control::GamepadButton(GamepadButton::East as u8)
        || control == Control::GamepadButton(GamepadButton::Start as u8)
}

pub(super) fn control_name(control: Option<Control>, locale: Locale) -> String {
    let Some(control) = control else {
        return locale.text(StringId::Unassigned).into();
    };
    match control {
        Control::Keyboard(code) => keyboard_name(code, locale),
        Control::GamepadButton(button) => gamepad_name(button, locale),
        Control::MouseButton(button) => {
            format!("{} {}", locale.text(StringId::Mouse), u16::from(button) + 1)
        }
        Control::MouseMotion(axis) => {
            format!(
                "{} {}",
                locale.text(StringId::MouseMotion),
                u16::from(axis) + 1
            )
        }
        Control::GamepadAxis(axis) => {
            format!("{} {}", locale.text(StringId::PadAxis), u16::from(axis) + 1)
        }
        Control::Legacy(code) => format!("{} {code}", locale.text(StringId::Keyboard)),
    }
}

fn keyboard_name(code: u16, locale: Locale) -> String {
    match code {
        0x04..=0x1d => char::from(b'A' + (code - 0x04) as u8).into(),
        0x1e..=0x26 => char::from(b'1' + (code - 0x1e) as u8).into(),
        0x27 => "0".into(),
        0x28 => Text::new("Enter", "엔터").in_locale(locale).into(),
        0x29 => "Esc".into(),
        0x2b => "Tab".into(),
        0x2c => Text::new("Space", "스페이스").in_locale(locale).into(),
        0x3a..=0x45 => format!("F{}", code - 0x39),
        0x4f => Text::new("Right", "오른쪽").in_locale(locale).into(),
        0x50 => Text::new("Left", "왼쪽").in_locale(locale).into(),
        0x51 => Text::new("Down", "아래").in_locale(locale).into(),
        0x52 => Text::new("Up", "위").in_locale(locale).into(),
        _ => format!("{} {code:#04x}", locale.text(StringId::Keyboard)),
    }
}

fn gamepad_name(button: u8, locale: Locale) -> String {
    let label = match button {
        0 => Text::new("South", "아래 버튼"),
        1 => Text::new("East", "오른쪽 버튼"),
        2 => Text::new("West", "왼쪽 버튼"),
        3 => Text::new("North", "위 버튼"),
        4 => Text::new("L shoulder", "왼쪽 범퍼"),
        5 => Text::new("R shoulder", "오른쪽 범퍼"),
        6 => Text::new("Select", "선택 버튼"),
        7 => Text::new("Start", "시작 버튼"),
        8 => Text::new("L stick", "왼쪽 스틱"),
        9 => Text::new("R stick", "오른쪽 스틱"),
        10 => Text::new("D-pad up", "십자키 위"),
        11 => Text::new("D-pad down", "십자키 아래"),
        12 => Text::new("D-pad left", "십자키 왼쪽"),
        13 => Text::new("D-pad right", "십자키 오른쪽"),
        _ => {
            return format!(
                "{} {}",
                locale.text(StringId::Gamepad),
                u16::from(button) + 1
            )
        }
    };
    label.in_locale(locale).into()
}
