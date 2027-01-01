//! Game-defined actions and fixed-tick input mapping.
//!
//! Assign explicit IDs and binding slots so updates can read existing settings
//! and replays. A slot identifies one default binding in one context.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use core::fmt;
use serde::{Deserialize, Serialize};

/// Full scale for both analog and digital actions.
pub const FULL_SCALE: i16 = i16::MAX;

/// `PhysicalInput::Wheel` units in one notch of a mouse wheel.
pub const WHEEL_NOTCH: i32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    /// USB HID keyboard usage.
    Keyboard(u16),
    MouseButton(u8),
    /// Relative motion in points. 0 is horizontal and 1 is vertical.
    MouseMotion(u8),
    GamepadButton(u8),
    GamepadAxis(u8),
    /// A legacy host action code, for older platforms and v1 replays.
    Legacy(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalInput {
    /// Signed analog sample, relative motion delta or digital state (0 or FULL_SCALE).
    Value {
        device: DeviceId,
        control: Control,
        value: i16,
    },
    /// Absolute mouse cursor position in the game's logical coordinates, origin
    /// top left. Sent while `physical_input()` is true and `pointer_captured()`
    /// is false, when the position changes. `ActionMapper` ignores it.
    Pointer {
        x: i32,
        y: i32,
    },
    /// The cursor left the game's picture (letterbox bars included).
    PointerLeft,
    /// Wheel or trackpad scrolling over the picture while the pointer is not
    /// captured, `WHEEL_NOTCH` per notch. Positive `y` scrolls down (towards
    /// later list items), positive `x` right. Trackpads send fractions of a notch.
    Wheel {
        x: i32,
        y: i32,
    },
    /// One finger or pen contact, in the same coordinates as `Pointer` and sent
    /// whether or not the pointer is captured. `id` is stable from Down to Up or
    /// Cancel. A contact starts inside the picture and is clamped to it after.
    /// `Reset` ends every contact without further events.
    Touch {
        id: u8,
        phase: crate::host::PointerPhase,
        x: i32,
        y: i32,
    },
    Connected(DeviceId),
    Disconnected(DeviceId),
    Reset,
}

impl PhysicalInput {
    pub const fn legacy(code: u32, down: bool) -> Self {
        Self::Value {
            device: DeviceId(u32::MAX),
            control: Control::Legacy(code),
            value: if down { FULL_SCALE } else { 0 },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisDirection {
    #[default]
    Full,
    Inverted,
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingSource {
    pub control: Control,
    #[serde(default)]
    pub direction: AxisDirection,
    /// Exclusive deadzone radius in input units. The remaining range is scaled to full amplitude.
    #[serde(default)]
    pub deadzone: u16,
}

impl BindingSource {
    pub const fn button(control: Control) -> Self {
        Self::axis(control, AxisDirection::Full, 0)
    }

    pub const fn negative_button(control: Control) -> Self {
        Self::axis(control, AxisDirection::Inverted, 0)
    }

    pub const fn axis(control: Control, direction: AxisDirection, deadzone: u16) -> Self {
        Self {
            control,
            direction,
            deadzone,
        }
    }

    pub const fn valid(self) -> bool {
        self.deadzone < FULL_SCALE as u16
    }

    fn sample(self, value: i16) -> i16 {
        let value = i32::from(value);
        let value = match self.direction {
            AxisDirection::Full => value,
            AxisDirection::Inverted => -value,
            AxisDirection::Positive => value.max(0),
            AxisDirection::Negative => value.min(0),
        };
        let deadzone = i32::from(self.deadzone);
        let full = i32::from(FULL_SCALE);
        let magnitude = (value.abs() - deadzone).max(0);
        if magnitude == 0 {
            return 0;
        }
        (value.signum() * magnitude * full / (full - deadzone)) as i16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub context: ContextId,
    pub action: ActionId,
    pub slot: u16,
    pub source: BindingSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingOverride {
    pub context: ContextId,
    pub action: ActionId,
    pub slot: u16,
    /// None explicitly unbinds this slot.
    pub source: Option<BindingSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    UnknownSlot,
    DuplicateSlot,
    InvalidDeadzone,
    ControlConflict,
}

impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownSlot => "binding override refers to an unknown slot",
            Self::DuplicateSlot => "binding override repeats a slot",
            Self::InvalidDeadzone => "binding deadzone must be less than 32767",
            Self::ControlConflict => "control is already assigned in this context",
        })
    }
}

impl core::error::Error for BindingError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionChange {
    pub action: ActionId,
    pub value: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimedActionChange {
    pub sample: u64,
    #[serde(flatten)]
    pub change: ActionChange,
}

type Slot = (ContextId, ActionId, u16);

fn control_is_assigned(
    bindings: &BTreeMap<Slot, BindingSource>,
    slot: Slot,
    control: Control,
) -> bool {
    bindings
        .iter()
        .any(|(&other, source)| other.0 == slot.0 && other != slot && source.control == control)
}

#[derive(Clone, Copy, Debug, Default)]
struct ActionState {
    value: i16,
    pressed: bool,
    released: bool,
}

/// Maintains physical and mapped state for one player's action set.
///
/// Changes are ordered and include same-tick taps. Multiple inputs in the same
/// direction keep the strongest value. Opposite directions offset each other.
/// Context changes retain physical state and are evaluated on the next tick.
pub struct ActionMapper {
    defaults: BTreeMap<Slot, BindingSource>,
    bindings: BTreeMap<Slot, BindingSource>,
    context: Option<ContextId>,
    controls: BTreeMap<(Control, DeviceId), i32>,
    states: BTreeMap<ActionId, ActionState>,
    mapped: BTreeMap<ActionId, (i16, i16)>,
    changes: Vec<ActionChange>,
}

impl ActionMapper {
    /// Set up the game's default bindings. Invalid or duplicate slots are a programmer error.
    pub fn new(bindings: impl IntoIterator<Item = Binding>) -> Self {
        let mut defaults = BTreeMap::new();
        for binding in bindings {
            assert!(binding.source.valid(), "invalid default binding deadzone");
            assert!(
                defaults
                    .insert(
                        (binding.context, binding.action, binding.slot),
                        binding.source,
                    )
                    .is_none(),
                "duplicate default binding slot"
            );
        }
        Self {
            bindings: defaults.clone(),
            defaults,
            context: None,
            controls: BTreeMap::new(),
            states: BTreeMap::new(),
            mapped: BTreeMap::new(),
            changes: Vec::new(),
        }
    }

    pub fn set_context(&mut self, context: Option<ContextId>) {
        self.context = context;
    }

    pub fn context(&self) -> Option<ContextId> {
        self.context
    }

    pub fn source(&self, context: ContextId, action: ActionId, slot: u16) -> Option<BindingSource> {
        self.bindings.get(&(context, action, slot)).copied()
    }

    /// Check the effective bindings in a context, including controls outside its
    /// rebind UI, while excluding the slot being edited.
    pub fn control_is_assigned(
        &self,
        context: ContextId,
        action: ActionId,
        slot: u16,
        control: Control,
    ) -> bool {
        control_is_assigned(&self.bindings, (context, action, slot), control)
    }

    /// Replace the complete set of overrides. An empty list restores defaults.
    /// Validation is atomic, so a rejected list leaves the previous map intact.
    pub fn apply_overrides(&mut self, overrides: &[BindingOverride]) -> Result<(), BindingError> {
        self.bindings = self.bindings_with_overrides(overrides)?;
        Ok(())
    }

    /// Replace overrides for a control editor that requires unique controls per
    /// context. Default bindings may intentionally share a control.
    pub fn apply_unique_overrides(
        &mut self,
        overrides: &[BindingOverride],
    ) -> Result<(), BindingError> {
        let bindings = self.bindings_with_overrides(overrides)?;
        for binding in overrides {
            let slot = (binding.context, binding.action, binding.slot);
            if let Some(source) = binding.source {
                if self.defaults.get(&slot) != Some(&source)
                    && control_is_assigned(&bindings, slot, source.control)
                {
                    return Err(BindingError::ControlConflict);
                }
            }
        }
        self.bindings = bindings;
        Ok(())
    }

    fn bindings_with_overrides(
        &self,
        overrides: &[BindingOverride],
    ) -> Result<BTreeMap<Slot, BindingSource>, BindingError> {
        let mut bindings = self.defaults.clone();
        let mut seen = BTreeSet::new();
        for binding in overrides {
            let slot = (binding.context, binding.action, binding.slot);
            if !self.defaults.contains_key(&slot) {
                return Err(BindingError::UnknownSlot);
            }
            if !seen.insert(slot) {
                return Err(BindingError::DuplicateSlot);
            }
            if let Some(source) = binding.source {
                if !source.valid() {
                    return Err(BindingError::InvalidDeadzone);
                }
                bindings.insert(slot, source);
            } else {
                bindings.remove(&slot);
            }
        }
        Ok(bindings)
    }

    /// Clear tick edges and relative motion, then apply context or binding changes.
    pub fn begin_tick(&mut self) {
        self.clear_edges();
        self.controls
            .retain(|&(control, _), _| !matches!(control, Control::MouseMotion(_)));
        self.refresh();
    }

    pub fn update_tick(&mut self, physical: &[PhysicalInput], replayed: Option<&[ActionChange]>) {
        if let Some(changes) = replayed {
            self.clear_edges();
            for &change in changes {
                self.set_value(change.action, change.value.max(-FULL_SCALE));
            }
        } else {
            self.begin_tick();
            for &event in physical {
                self.ingest(event);
            }
        }
    }

    pub fn ingest(&mut self, event: PhysicalInput) {
        match event {
            PhysicalInput::Value {
                device,
                control,
                value,
            } => {
                let key = (control, device);
                let value = if matches!(control, Control::MouseMotion(_)) {
                    let previous = self.controls.get(&key).copied().unwrap_or(0);
                    previous.saturating_add(i32::from(value))
                } else {
                    i32::from(value.max(-FULL_SCALE))
                };
                if value == 0 {
                    self.controls.remove(&key);
                } else {
                    self.controls.insert(key, value);
                }
            }
            PhysicalInput::Connected(device) | PhysicalInput::Disconnected(device) => {
                self.controls.retain(|&(_, id), _| id != device);
            }
            PhysicalInput::Reset => self.controls.clear(),
            PhysicalInput::Pointer { .. }
            | PhysicalInput::PointerLeft
            | PhysicalInput::Wheel { .. }
            | PhysicalInput::Touch { .. } => return,
        }
        self.refresh();
    }

    pub fn value(&self, action: ActionId) -> i16 {
        self.states.get(&action).map_or(0, |state| state.value)
    }

    pub fn held(&self, action: ActionId) -> bool {
        self.value(action) != 0
    }

    pub fn pressed(&self, action: ActionId) -> bool {
        self.states.get(&action).is_some_and(|state| state.pressed)
    }

    pub fn released(&self, action: ActionId) -> bool {
        self.states.get(&action).is_some_and(|state| state.released)
    }

    pub fn changes(&self) -> &[ActionChange] {
        &self.changes
    }

    fn clear_edges(&mut self) {
        self.changes.clear();
        self.states.retain(|_, state| {
            state.pressed = false;
            state.released = false;
            state.value != 0
        });
    }

    fn refresh(&mut self) {
        for value in self.mapped.values_mut() {
            *value = (0, 0);
        }
        if let Some(context) = self.context {
            for (&(_, action, _), &source) in self.bindings.range(
                (context, ActionId(u32::MIN), u16::MIN)..=(context, ActionId(u32::MAX), u16::MAX),
            ) {
                let (positive, negative) = self.mapped.entry(action).or_default();
                let devices =
                    (source.control, DeviceId(u32::MIN))..=(source.control, DeviceId(u32::MAX));
                for (_, &value) in self.controls.range(devices) {
                    let full = i32::from(FULL_SCALE);
                    let value = source.sample(value.clamp(-full, full) as i16);
                    *positive = (*positive).max(value);
                    *negative = (*negative).min(value);
                }
            }
        }
        // Store only active and recently changed actions. Preserve their stable
        // ordering even when the new context has a different set of action IDs.
        for &action in self.states.keys() {
            self.mapped.entry(action).or_default();
        }
        for (&action, &(positive, negative)) in &self.mapped {
            Self::apply(
                &mut self.states,
                &mut self.changes,
                action,
                positive + negative,
            );
        }
    }

    fn set_value(&mut self, action: ActionId, value: i16) {
        Self::apply(&mut self.states, &mut self.changes, action, value);
    }

    fn apply(
        states: &mut BTreeMap<ActionId, ActionState>,
        changes: &mut Vec<ActionChange>,
        action: ActionId,
        value: i16,
    ) {
        if value == 0 && !states.contains_key(&action) {
            return;
        }
        let state = states.entry(action).or_default();
        if state.value != value {
            state.pressed |= state.value == 0;
            state.released |= value == 0;
            state.value = value;
            changes.push(ActionChange { action, value });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: ContextId = ContextId(1);
    const GAME: ContextId = ContextId(2);
    const SELECT: ActionId = ActionId(1);
    const MOVE: ActionId = ActionId(2);
    const LOOK: ActionId = ActionId(3);
    const KEY: Control = Control::Keyboard(4);
    const PAD: Control = Control::GamepadButton(0);
    const STICK: Control = Control::GamepadAxis(0);
    const MOTION: Control = Control::MouseMotion(0);

    fn mapper() -> ActionMapper {
        ActionMapper::new([
            Binding {
                context: MENU,
                action: SELECT,
                slot: 0,
                source: BindingSource::button(KEY),
            },
            Binding {
                context: MENU,
                action: SELECT,
                slot: 1,
                source: BindingSource::button(PAD),
            },
            Binding {
                context: GAME,
                action: MOVE,
                slot: 0,
                source: BindingSource::negative_button(KEY),
            },
            Binding {
                context: GAME,
                action: MOVE,
                slot: 1,
                source: BindingSource::axis(STICK, AxisDirection::Full, 1000),
            },
            Binding {
                context: GAME,
                action: LOOK,
                slot: 0,
                source: BindingSource::axis(MOTION, AxisDirection::Full, 0),
            },
        ])
    }

    fn input(device: u32, control: Control, value: i16) -> PhysicalInput {
        PhysicalInput::Value {
            device: DeviceId(device),
            control,
            value,
        }
    }

    #[test]
    fn context_handoff_and_same_tick_taps_remain_ordered() {
        let mut mapper = mapper();
        mapper.set_context(Some(MENU));
        mapper.update_tick(&[input(0, KEY, FULL_SCALE), input(0, KEY, 0)], None);
        assert!(mapper.pressed(SELECT) && mapper.released(SELECT));
        assert!(!mapper.held(SELECT));
        mapper.update_tick(&[input(0, KEY, FULL_SCALE)], None);
        mapper.set_context(Some(GAME));
        mapper.begin_tick();
        assert_eq!(
            mapper.changes(),
            &[
                ActionChange {
                    action: SELECT,
                    value: 0
                },
                ActionChange {
                    action: MOVE,
                    value: -FULL_SCALE
                },
            ]
        );
    }

    #[test]
    fn hotplug_releases_only_the_affected_device_and_deadzone_is_rescaled() {
        let mut mapper = mapper();
        mapper.set_context(Some(GAME));
        mapper.update_tick(&[input(2, STICK, 1000)], None);
        assert_eq!(mapper.value(MOVE), 0);
        mapper.update_tick(&[input(2, STICK, 2000), input(3, STICK, 1500)], None);
        assert_eq!(mapper.value(MOVE), 1031);
        mapper.update_tick(&[PhysicalInput::Disconnected(DeviceId(2))], None);
        assert_eq!(mapper.value(MOVE), 515);
        mapper.update_tick(
            &[
                PhysicalInput::Connected(DeviceId(2)),
                input(2, STICK, i16::MIN),
            ],
            None,
        );
        assert_eq!(mapper.value(MOVE), -32252);
        mapper.update_tick(&[PhysicalInput::Reset], None);
        assert!(mapper.released(MOVE));
    }

    #[test]
    fn overrides_validate_atomically_and_defaults_can_be_restored() {
        let mut mapper = mapper();
        let replacement = BindingOverride {
            context: MENU,
            action: SELECT,
            slot: 0,
            source: Some(BindingSource::button(Control::Keyboard(5))),
        };
        assert_eq!(
            mapper.apply_overrides(&[replacement, replacement]),
            Err(BindingError::DuplicateSlot)
        );
        assert_eq!(
            mapper.source(MENU, SELECT, 0),
            Some(BindingSource::button(KEY))
        );
        mapper.apply_overrides(&[replacement]).unwrap();
        assert_eq!(mapper.source(MENU, SELECT, 0), replacement.source);
        mapper
            .apply_overrides(&[BindingOverride {
                source: None,
                ..replacement
            }])
            .unwrap();
        assert_eq!(mapper.source(MENU, SELECT, 0), None);
        mapper.apply_overrides(&[]).unwrap();
        assert_eq!(
            mapper.source(MENU, SELECT, 0),
            Some(BindingSource::button(KEY))
        );
    }

    #[test]
    fn relative_motion_and_its_next_tick_reset_replay_with_different_bindings() {
        let mut live = mapper();
        live.set_context(Some(GAME));
        let mut replay = ActionMapper::new([]);
        live.update_tick(&[input(1, MOTION, 21), input(1, MOTION, -10)], None);
        replay.update_tick(&[input(1, MOTION, 400)], Some(live.changes()));
        assert_eq!(replay.value(LOOK), 11);
        assert!(replay.pressed(LOOK));

        live.begin_tick();
        replay.update_tick(&[], Some(live.changes()));
        assert!(replay.released(LOOK));
        assert_eq!(replay.value(LOOK), 0);
    }
}
