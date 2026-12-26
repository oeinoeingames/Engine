use engine::{
    actions::{ActionId, ActionMapper, AxisDirection, Binding, BindingSource, ContextId, Control},
    host::{Action, GamepadAxis, GamepadButton, Key},
    menus::{RebindTarget, Text},
};

pub const PLAY: ContextId = ContextId(1);
pub const MENU: ContextId = ContextId(2);
pub const MOVE: ActionId = ActionId(1);
pub const STRAFE: ActionId = ActionId(2);
pub const TURN: ActionId = ActionId(3);
pub const LOOK: ActionId = ActionId(4);
pub const MOUSE_X: ActionId = ActionId(5);
pub const MOUSE_Y: ActionId = ActionId(6);
pub const INTERACT: ActionId = ActionId(7);
pub const PAUSE: ActionId = ActionId(8);
pub const BACK: ActionId = ActionId(9);
pub const SELECT: ActionId = ActionId(10);
pub const ADJUST: ActionId = ActionId(11);
pub const CONFIRM: ActionId = ActionId(12);

const fn key(key: Key) -> Control {
    Control::Keyboard(key as u16)
}

const fn pad(button: GamepadButton) -> Control {
    Control::GamepadButton(button as u8)
}

pub const REBIND_TARGETS: &[RebindTarget] = &[
    RebindTarget {
        label: Text::new("Walk forward", "앞으로 이동"),
        context: PLAY,
        action: MOVE,
        slot: 0,
        default: BindingSource::button(key(Key::W)),
    },
    RebindTarget {
        label: Text::new("Walk backward", "뒤로 이동"),
        context: PLAY,
        action: MOVE,
        slot: 1,
        default: BindingSource::negative_button(key(Key::S)),
    },
    RebindTarget {
        label: Text::new("Step right", "오른쪽 이동"),
        context: PLAY,
        action: STRAFE,
        slot: 0,
        default: BindingSource::button(key(Key::D)),
    },
    RebindTarget {
        label: Text::new("Step left", "왼쪽 이동"),
        context: PLAY,
        action: STRAFE,
        slot: 1,
        default: BindingSource::negative_button(key(Key::A)),
    },
    RebindTarget {
        label: Text::new("Turn right", "오른쪽 보기"),
        context: PLAY,
        action: TURN,
        slot: 0,
        default: BindingSource::button(key(Key::E)),
    },
    RebindTarget {
        label: Text::new("Turn left", "왼쪽 보기"),
        context: PLAY,
        action: TURN,
        slot: 1,
        default: BindingSource::negative_button(key(Key::Q)),
    },
    RebindTarget {
        label: Text::new("Align receiver", "수신기 정렬"),
        context: PLAY,
        action: INTERACT,
        slot: 0,
        default: BindingSource::button(key(Key::Space)),
    },
];

pub fn mapper() -> ActionMapper {
    use BindingSource as Source;
    use GamepadButton as Pad;

    let mut bindings = alloc::vec::Vec::new();
    for (context, action, sources) in [
        (
            PLAY,
            MOVE,
            &[
                Source::button(key(Key::W)),
                Source::negative_button(key(Key::S)),
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::LeftY as u8),
                    AxisDirection::Full,
                    5000,
                ),
                Source::button(Control::Legacy(Action::MoveUp as u32)),
                Source::negative_button(Control::Legacy(Action::MoveDown as u32)),
            ][..],
        ),
        (
            PLAY,
            STRAFE,
            &[
                Source::button(key(Key::D)),
                Source::negative_button(key(Key::A)),
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::LeftX as u8),
                    AxisDirection::Full,
                    5000,
                ),
                Source::button(Control::Legacy(Action::MoveRight as u32)),
                Source::negative_button(Control::Legacy(Action::MoveLeft as u32)),
            ],
        ),
        (
            PLAY,
            TURN,
            &[
                Source::button(key(Key::E)),
                Source::negative_button(key(Key::Q)),
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::RightX as u8),
                    AxisDirection::Full,
                    4800,
                ),
                Source::button(Control::Legacy(Action::TurnRight as u32)),
                Source::negative_button(Control::Legacy(Action::TurnLeft as u32)),
            ],
        ),
        (
            PLAY,
            LOOK,
            &[
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::RightY as u8),
                    AxisDirection::Full,
                    4800,
                ),
                Source::button(key(Key::ArrowUp)),
                Source::negative_button(key(Key::ArrowDown)),
            ],
        ),
        (
            PLAY,
            MOUSE_X,
            &[Source::axis(
                Control::MouseMotion(0),
                AxisDirection::Full,
                0,
            )],
        ),
        (
            PLAY,
            MOUSE_Y,
            &[Source::axis(
                Control::MouseMotion(1),
                AxisDirection::Full,
                0,
            )],
        ),
        (
            PLAY,
            INTERACT,
            &[
                Source::button(key(Key::Space)),
                Source::button(key(Key::Enter)),
                Source::button(pad(Pad::South)),
                Source::button(Control::Legacy(Action::Confirm as u32)),
            ],
        ),
        (
            PLAY,
            PAUSE,
            &[
                Source::button(key(Key::Escape)),
                Source::button(pad(Pad::Start)),
                Source::button(Control::Legacy(Action::Pause as u32)),
            ],
        ),
        (
            PLAY,
            BACK,
            &[
                Source::button(pad(Pad::East)),
                Source::button(Control::Legacy(Action::Back as u32)),
            ],
        ),
        (
            MENU,
            PAUSE,
            &[
                Source::button(key(Key::Escape)),
                Source::button(pad(Pad::Start)),
                Source::button(Control::Legacy(Action::Pause as u32)),
            ],
        ),
        (
            MENU,
            BACK,
            &[
                Source::button(pad(Pad::East)),
                Source::button(Control::Legacy(Action::Back as u32)),
            ],
        ),
        (
            MENU,
            CONFIRM,
            &[
                Source::button(key(Key::Enter)),
                Source::button(key(Key::Space)),
                Source::button(pad(Pad::South)),
                Source::button(Control::Legacy(Action::Confirm as u32)),
            ],
        ),
        (
            MENU,
            SELECT,
            &[
                Source::button(key(Key::ArrowDown)),
                Source::negative_button(key(Key::ArrowUp)),
                Source::button(pad(Pad::DpadDown)),
                Source::negative_button(pad(Pad::DpadUp)),
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::LeftY as u8),
                    AxisDirection::Inverted,
                    16000,
                ),
                Source::button(Control::Legacy(Action::MoveDown as u32)),
                Source::negative_button(Control::Legacy(Action::MoveUp as u32)),
            ],
        ),
        (
            MENU,
            ADJUST,
            &[
                Source::button(key(Key::ArrowRight)),
                Source::negative_button(key(Key::ArrowLeft)),
                Source::button(pad(Pad::DpadRight)),
                Source::negative_button(pad(Pad::DpadLeft)),
                Source::axis(
                    Control::GamepadAxis(GamepadAxis::LeftX as u8),
                    AxisDirection::Full,
                    16000,
                ),
                Source::button(Control::Legacy(Action::MoveRight as u32)),
                Source::negative_button(Control::Legacy(Action::MoveLeft as u32)),
            ],
        ),
    ] {
        bindings.extend(sources.iter().enumerate().map(|(slot, source)| Binding {
            context,
            action,
            slot: slot as u16,
            source: *source,
        }));
    }
    ActionMapper::new(bindings)
}
