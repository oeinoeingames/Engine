use super::*;
use engine::{
    host::{Application, Input},
    testing::{Trace, TraceEvent},
    time::{samples_to_ns, SAMPLES_PER_TICK},
};

fn keyboard(key: Key, down: bool) -> (u32, u32) {
    (0x0200_0000 | key as u32, u32::from(down))
}

fn pad(button: GamepadButton, down: bool) -> (u32, u32) {
    (0x0202_0200 | button as u32, u32::from(down))
}

fn stick(axis: GamepadAxis, value: i16) -> (u32, u32) {
    (0x0203_0200 | axis as u32, u32::from(value as u16))
}

fn input(sample: u64, (code, pressed): (u32, u32)) -> Input {
    Input {
        time_ns: samples_to_ns(sample),
        code,
        pressed,
    }
}

#[test]
fn both_devices_finish_the_authored_trail() {
    let trace: Trace = serde_json::from_str(include_str!("../replays/journey.json")).unwrap();
    for gamepad in [false, true] {
        let (mut app, _) = create(true, Storage::memory(STORAGE_BUDGET).unwrap()).unwrap();
        let events = trace
            .events
            .iter()
            .map(|event| {
                let TraceEvent::Mapped(event) = event else {
                    panic!("mapped fixture required")
                };
                let (code, pressed) = match (gamepad, ActionId(event.action)) {
                    (true, UP) => stick(GamepadAxis::LeftY, event.value),
                    (true, DOWN) => stick(GamepadAxis::LeftY, -event.value),
                    (true, LEFT) => stick(GamepadAxis::LeftX, -event.value),
                    (true, RIGHT) => stick(GamepadAxis::LeftX, event.value),
                    (true, CONFIRM) => pad(GamepadButton::South, event.value != 0),
                    (false, UP) => keyboard(Key::W, event.value != 0),
                    (false, DOWN) => keyboard(Key::S, event.value != 0),
                    (false, LEFT) => keyboard(Key::A, event.value != 0),
                    (false, RIGHT) => keyboard(Key::D, event.value != 0),
                    (false, CONFIRM) => keyboard(Key::Enter, event.value != 0),
                    _ => panic!("unexpected fixture action"),
                };
                input(event.sample, (code, pressed))
            })
            .collect::<Vec<_>>();
        let mut next = 0;
        for tick in 0..=u64::from(trace.ticks) {
            let sample = tick * SAMPLES_PER_TICK;
            let first = next;
            while events
                .get(next)
                .is_some_and(|event| event.time_ns <= samples_to_ns(sample))
            {
                next += 1;
            }
            assert_eq!(
                app.update(samples_to_ns(sample), &events[first..next]),
                Flow::Present
            );
            for check in trace.checks.iter().filter(|check| check.tick == tick) {
                let state = app.game.inspect();
                for (field, expected) in &check.expect {
                    assert_eq!(
                        state.get(field),
                        Some(expected),
                        "{tick}: {field}, gamepad={gamepad}"
                    );
                }
            }
        }
    }
}

#[test]
fn keyboard_rebind_survives_reload_and_gamepad_navigates_settings() {
    struct Runner {
        app: Runtime<LanternTrail>,
        tick: u64,
    }
    impl Runner {
        fn push(&mut self, event: (u32, u32)) {
            self.tick += 1;
            let s = self.tick * SAMPLES_PER_TICK;
            self.app.update(samples_to_ns(s), &[input(s, event)]);
        }
        fn tap(&mut self, button: GamepadButton) {
            for down in [true, false] {
                self.push(pad(button, down));
            }
        }
    }
    let storage = Storage::memory(STORAGE_BUDGET).unwrap();
    let (mut app, _) = create(true, storage).unwrap();
    app.update(0, &[]);
    let mut runner = Runner { app, tick: 0 };
    runner.tap(GamepadButton::DpadDown);
    runner.tap(GamepadButton::South);
    runner.tap(GamepadButton::DpadLeft);
    for _ in 0..4 {
        runner.tap(GamepadButton::DpadDown);
    }
    runner.tap(GamepadButton::South);
    for _ in 0..3 {
        runner.tap(GamepadButton::DpadDown);
    }
    runner.tap(GamepadButton::South);
    assert!(runner.app.game.menu.is_capturing());
    runner.push(keyboard(Key::P, true));
    runner.push(keyboard(Key::P, false));
    assert!(runner.app.game.menu.is_capturing());
    runner.push(keyboard(Key::L, true));
    runner.push(keyboard(Key::L, false));
    assert!(!runner.app.game.menu.is_capturing());
    let storage = runner.app.game.store;
    let settings = progress::load_settings(&storage);
    assert_eq!(settings.status, LoadStatus::Current);
    assert_eq!(settings.value.music_volume, 0.9);
    assert_eq!(settings.value.rebindings.len(), 1);
    let (mut app, _) = create(true, storage).unwrap();
    app.update(0, &[]);
    let mut runner = Runner { app, tick: 0 };
    runner.tap(GamepadButton::South);
    runner.push(keyboard(Key::D, true));
    runner.push(keyboard(Key::D, false));
    assert_eq!(runner.app.game.body.center.0, 40.);
    runner.push(keyboard(Key::L, true));
    assert_eq!(runner.app.game.body.center.0, 42.5);
}
