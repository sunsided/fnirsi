//! What the screen shows and what the keys do. Holds no connection.

use std::collections::VecDeque;

use fnirsi_psu::{ControlPolicy, ProtectionState};
use ratatui::crossterm::event::KeyCode;

use crate::hub::{Reach, Status};

/// Number of samples kept for the history graphs.
pub const HISTORY: usize = 240;

/// Longest setpoint the edit line accepts, in characters.
const EDIT_LIMIT: usize = 8;

/// What the operator asked for with a key press. Devices are named by their index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    /// Leave the UI.
    Quit,
    /// Switch every output off.
    AllOff,
    /// Set the voltage setpoint of a device in volts.
    SetVoltage(usize, f32),
    /// Set the current setpoint of a device in amperes.
    SetCurrent(usize, f32),
    /// Switch the output of a device on or off.
    Output(usize, bool),
    /// Load a preset slot, 1 to 6, into the setpoints of a device.
    Recall(usize, u8),
    /// Clear a latched protection trip of a device; its output stays off.
    Clear(usize),
}

/// Which setpoint an edit line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The voltage setpoint.
    Voltage,
    /// The current setpoint.
    Current,
}

impl Field {
    /// Returns the small and the large step of the arrow keys, in the field's unit.
    const fn steps(self) -> (f32, f32) {
        match self {
            Self::Voltage => (0.1, 1.0),
            Self::Current => (0.01, 0.1),
        }
    }

    /// Returns the number of decimals the device resolves.
    pub const fn decimals(self) -> usize {
        match self {
            Self::Voltage => 2,
            Self::Current => 3,
        }
    }
}

/// A setpoint that is being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// Which setpoint.
    pub field: Field,
    /// The value as text. Starts as the current setpoint.
    pub text: String,
    /// Whether the next typed character replaces the text instead of extending it.
    /// True for the initial value and after a step with the arrow keys.
    pub replace: bool,
}

impl Edit {
    /// Changes the value by `delta`, never below zero. Text that is no number counts as 0.
    fn nudge(&mut self, delta: f32) {
        let value = self.text.parse::<f32>().unwrap_or(0.0);
        self.text = format!("{:.*}", self.field.decimals(), (value + delta).max(0.0));
        self.replace = true;
    }

    /// Appends a typed character, replacing the text if it is still untouched.
    fn type_char(&mut self, c: char) {
        if self.replace {
            self.text.clear();
            self.replace = false;
        }

        if self.text.len() < EDIT_LIMIT {
            self.text.push(c);
        }
    }

    /// Removes the last character, or the whole text if it is still untouched.
    fn erase(&mut self) {
        if self.replace {
            self.text.clear();
            self.replace = false;
        } else {
            self.text.pop();
        }
    }
}

/// What the keyboard currently does. Every mode but `Idle` is a dialog of the selected
/// device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Keys are commands.
    Idle,
    /// Keys edit a setpoint.
    Editing(Edit),
    /// Waiting for a yes or no before switching the output on.
    ConfirmOn,
    /// A second yes or no before switching on, because the named protection tripped since
    /// the output was last on.
    ConfirmOnAfterTrip(ProtectionState),
    /// Choosing the preset to load. Holds the highlighted slot, 1 to 6.
    Recall(u8),
}

/// One device on the screen.
#[derive(Debug, Clone)]
pub struct Panel {
    /// Name of the device.
    pub name: String,
    /// USB serial number, if the device is pinned to one.
    pub serial: Option<String>,
    /// The operator's limits, shown next to the setpoints.
    pub policy: ControlPolicy,
    /// What the worker last published.
    pub status: Status,
    /// Measured voltage in millivolts, oldest first. At most [`HISTORY`] samples.
    pub voltage_history: VecDeque<u64>,
    /// Measured current in steps of [`Panel::current_step`], oldest first. At most
    /// [`HISTORY`] samples.
    pub current_history: VecDeque<u64>,
    /// The last protection seen tripped since the output was last seen on. `None` if the
    /// output has been on since, or nothing tripped while the UI watched.
    pub last_trip: Option<ProtectionState>,
}

impl Panel {
    /// Creates the panel of a device that has not reported yet.
    #[must_use]
    pub fn new(name: String, serial: Option<String>, policy: ControlPolicy) -> Self {
        Self {
            name,
            serial,
            policy,
            status: Status::default(),
            voltage_history: VecDeque::new(),
            current_history: VecDeque::new(),
            last_trip: None,
        }
    }

    /// Takes over what the worker published and remembers a trip until the output is on.
    ///
    /// Only an output that is on with a voltage setpoint above zero counts as switched on.
    /// Clearing a trip pulses the output at 0 V, and a poll during that pulse must not
    /// count as the operator having switched on.
    pub fn update(&mut self, status: Status) {
        if let Some(state) = status.state {
            if state.protection_state != ProtectionState::Normal {
                self.last_trip = Some(state.protection_state);
            } else if state.output && state.set_voltage > 0.0 {
                self.last_trip = None;
            }
        }

        self.status = status;
    }

    /// Tells whether the device answers and has reported its state.
    #[must_use]
    pub fn is_online(&self) -> bool {
        self.status.reach == Reach::Online && self.status.state.is_some()
    }

    /// Tells whether the output is known to be on.
    #[must_use]
    pub fn output_on(&self) -> bool {
        self.status.state.is_some_and(|state| state.output)
    }

    /// Returns the smallest step of the measured current in amperes: 1 µA on a model that
    /// measures microamperes, 1 mA otherwise and while the model is not known yet.
    #[must_use]
    pub fn current_step(&self) -> f32 {
        self.status
            .identity
            .as_ref()
            .map_or(1e-3, |(info, _)| info.model.current_resolution())
    }

    /// Appends the current measurements to the history. Does nothing while offline or
    /// while the model is unknown, so the current history never mixes two resolutions.
    ///
    /// The worker publishes the identity together with the first online status, so the
    /// second condition only guards that order.
    pub fn sample(&mut self) {
        if !self.is_online() || self.status.identity.is_none() {
            return;
        }

        if let Some(state) = self.status.state {
            let current_scale = (1.0 / self.current_step()).round();
            push_sample(
                &mut self.voltage_history,
                state.measurements.voltage,
                1000.0,
            );
            push_sample(
                &mut self.current_history,
                state.measurements.current,
                current_scale,
            );
        }
    }
}

/// Appends a measurement to a history in steps of `1 / scale`, dropping the oldest when
/// full.
fn push_sample(history: &mut VecDeque<u64>, value: f32, scale: f32) {
    if history.len() == HISTORY {
        history.pop_front();
    }

    // Float to integer `as` saturates, and negative noise around zero clamps to zero.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to be non-negative and the cast saturates"
    )]
    history.push_back((value.max(0.0) * scale).round() as u64);
}

/// Everything the screen shows.
#[derive(Debug, Clone)]
pub struct View {
    /// The devices, in selection order. Never empty.
    pub panels: Vec<Panel>,
    /// Index of the device the keys act on. Always valid.
    pub selected: usize,
    /// Keyboard mode.
    pub input: Input,
    /// Outcome of the last request: the text and whether it is an error.
    pub message: Option<(String, bool)>,
    /// URL of the MCP endpoint served next to the UI, if any.
    pub endpoint: Option<String>,
}

impl View {
    /// Creates the view for `panels`, which must not be empty.
    #[must_use]
    pub const fn new(panels: Vec<Panel>, endpoint: Option<String>) -> Self {
        Self {
            panels,
            selected: 0,
            input: Input::Idle,
            message: None,
            endpoint,
        }
    }

    /// Returns the selected device.
    #[must_use]
    pub fn panel(&self) -> &Panel {
        &self.panels[self.selected]
    }

    /// Advances the keyboard mode and returns the request the key completes, if any.
    ///
    /// The emergency stop and the device switch work in every mode and cancel a pending
    /// edit or confirmation, so that what was typed is never applied to another device.
    pub fn on_key(&mut self, key: KeyCode) -> Option<Request> {
        let input = std::mem::replace(&mut self.input, Input::Idle);

        match key {
            KeyCode::Char(' ' | 'x' | 'X') => return Some(Request::AllOff),
            KeyCode::Tab | KeyCode::Right => self.select((self.selected + 1) % self.panels.len()),
            KeyCode::BackTab | KeyCode::Left => {
                self.select((self.selected + self.panels.len() - 1) % self.panels.len());
            }
            _ => {
                return match input {
                    Input::Idle => self.on_command_key(key),
                    Input::Editing(edit) => self.on_edit_key(edit, key),
                    Input::ConfirmOn if is_yes(key) => self.after_first_confirmation(),
                    Input::ConfirmOnAfterTrip(_) if is_yes(key) => {
                        Some(Request::Output(self.selected, true))
                    }
                    Input::ConfirmOn | Input::ConfirmOnAfterTrip(_) => None,
                    Input::Recall(slot) => self.on_recall_key(slot, key),
                };
            }
        }

        None
    }

    /// Switches on after the first confirmation, or asks again if a protection tripped
    /// since the output was last on.
    fn after_first_confirmation(&mut self) -> Option<Request> {
        match self.panel().last_trip {
            Some(trip) => {
                self.input = Input::ConfirmOnAfterTrip(trip);
                None
            }
            None => Some(Request::Output(self.selected, true)),
        }
    }

    /// Selects the device at `index`, if there is one.
    fn select(&mut self, index: usize) {
        if index < self.panels.len() {
            self.selected = index;
        }
    }

    /// Handles a key while no edit or confirmation is active.
    fn on_command_key(&mut self, key: KeyCode) -> Option<Request> {
        if matches!(key, KeyCode::Char('v' | 'c' | 'o' | 'm' | 'r')) {
            // A new interaction starts; the outcome of the last one is no longer of interest.
            self.message = None;
        }

        match key {
            KeyCode::Char('q' | 'Q') => return Some(Request::Quit),
            KeyCode::Char(c @ '1'..='9') => self.select(c as usize - '1' as usize),
            KeyCode::Char('v') => self.begin_edit(Field::Voltage),
            KeyCode::Char('c') => self.begin_edit(Field::Current),
            KeyCode::Char('m') => self.input = Input::Recall(1),
            // Clearing keeps the output off, so it needs no confirmation.
            KeyCode::Char('r') => return Some(Request::Clear(self.selected)),
            // Switching off needs no confirmation; switching on does.
            KeyCode::Char('o') if self.panel().output_on() => {
                return Some(Request::Output(self.selected, false));
            }
            KeyCode::Char('o') => self.input = Input::ConfirmOn,
            _ => {}
        }

        None
    }

    /// Opens the edit dialog for `field`, starting from the current setpoint.
    fn begin_edit(&mut self, field: Field) {
        let text = self.panel().status.state.map_or_else(String::new, |state| {
            let value = match field {
                Field::Voltage => state.set_voltage,
                Field::Current => state.set_current,
            };

            format!("{value:.*}", field.decimals())
        });
        self.input = Input::Editing(Edit {
            field,
            text,
            replace: true,
        });
    }

    /// Handles a key while a setpoint is being edited. Unknown keys change nothing.
    fn on_edit_key(&mut self, mut edit: Edit, key: KeyCode) -> Option<Request> {
        let (step, page) = edit.field.steps();

        match key {
            KeyCode::Enter => return self.finish_edit(edit.field, &edit.text),
            KeyCode::Esc => return None,
            KeyCode::Backspace => edit.erase(),
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' => edit.type_char(c),
            KeyCode::Up => edit.nudge(step),
            KeyCode::Down => edit.nudge(-step),
            KeyCode::PageUp => edit.nudge(page),
            KeyCode::PageDown => edit.nudge(-page),
            _ => {}
        }

        self.input = Input::Editing(edit);

        None
    }

    /// Turns the typed text into a request, or into a message if it is not a number.
    fn finish_edit(&mut self, field: Field, text: &str) -> Option<Request> {
        let Ok(value) = text.parse::<f32>() else {
            self.message = Some((format!("\"{text}\" is not a number"), true));
            return None;
        };

        Some(match field {
            Field::Voltage => Request::SetVoltage(self.selected, value),
            Field::Current => Request::SetCurrent(self.selected, value),
        })
    }

    /// Handles a key in the preset dialog: move the highlight, load, or cancel.
    fn on_recall_key(&mut self, slot: u8, key: KeyCode) -> Option<Request> {
        let slot = match key {
            KeyCode::Enter => return Some(Request::Recall(self.selected, slot)),
            KeyCode::Esc => return None,
            KeyCode::Up => slot.saturating_sub(1).max(1),
            KeyCode::Down => (slot + 1).min(6),
            KeyCode::Char(c @ '1'..='6') => c as u8 - b'0',
            _ => slot,
        };
        self.input = Input::Recall(slot);

        None
    }
}

/// Tells whether a key answers a confirmation with yes.
const fn is_yes(key: KeyCode) -> bool {
    matches!(key, KeyCode::Char('y' | 'Y') | KeyCode::Enter)
}

#[cfg(test)]
pub mod tests {
    use fnirsi_psu::sim::Simulator;
    use fnirsi_psu::{Capabilities, DeviceInfo, Model, Snapshot};

    use super::*;

    /// Builds a view of `count` online devices named `psu1`, `psu2`, and so on.
    pub fn view(count: usize) -> View {
        let panels = (1..=count)
            .map(|index| {
                let mut panel = Panel::new(format!("psu{index}"), None, ControlPolicy::default());
                let state = Simulator::default().snapshot();
                let info = DeviceInfo {
                    model: Model::Ips3608,
                    hardware: "V1.1".to_owned(),
                    firmware: "V1.3".to_owned(),
                };
                panel.status.reach = Reach::Online;
                panel.status.identity = Some((info, Capabilities::new(&Model::Ips3608, &state)));
                panel.status.state = Some(state);
                panel
            })
            .collect();

        View::new(panels, None)
    }

    /// Feeds the characters of `keys` to the view and returns the last result.
    fn press(view: &mut View, keys: &str) -> Option<Request> {
        keys.chars()
            .fold(None, |_, c| view.on_key(KeyCode::Char(c)))
    }

    /// Marks the output of the selected device as on.
    fn switch_on(view: &mut View) {
        let state: &mut Snapshot = view.panels[view.selected]
            .status
            .state
            .as_mut()
            .expect("online");
        state.output = true;
    }

    /// Typing a voltage produces a request for the selected device.
    #[test]
    fn edits_the_selected_device() {
        let mut view = view(2);
        press(&mut view, "2v3.3");

        assert_eq!(
            view.on_key(KeyCode::Enter),
            Some(Request::SetVoltage(1, 3.3))
        );
        assert_eq!(view.input, Input::Idle);
    }

    /// The emergency stop works in every mode and cancels what was pending.
    #[test]
    fn all_off_pre_empts_every_mode() {
        for keys in ["", "v12", "o", "m3"] {
            let mut view = view(2);
            press(&mut view, keys);

            assert_eq!(
                view.on_key(KeyCode::Char(' ')),
                Some(Request::AllOff),
                "{keys}"
            );
            assert_eq!(view.input, Input::Idle, "{keys}");
        }
    }

    /// Switching the device cancels an edit and a pending confirmation.
    #[test]
    fn switching_devices_cancels_pending_input() {
        let mut view = view(2);
        press(&mut view, "o");
        view.on_key(KeyCode::Tab);

        assert_eq!(view.selected, 1);
        assert_eq!(press(&mut view, "y"), None);

        press(&mut view, "v9");
        view.on_key(KeyCode::BackTab);

        assert_eq!(view.selected, 0);
        assert_eq!(view.on_key(KeyCode::Enter), None);
    }

    /// Switching on needs a confirmation; switching off does not.
    #[test]
    fn output_on_needs_confirmation() {
        let mut view = view(1);

        assert_eq!(press(&mut view, "o"), None);
        assert_eq!(press(&mut view, "n"), None);
        assert_eq!(press(&mut view, "oy"), Some(Request::Output(0, true)));

        switch_on(&mut view);
        assert_eq!(press(&mut view, "o"), Some(Request::Output(0, false)));
    }

    /// Clearing a trip needs no confirmation.
    #[test]
    fn clears_a_trip_at_once() {
        let mut view = view(2);
        view.on_key(KeyCode::Tab);

        assert_eq!(press(&mut view, "r"), Some(Request::Clear(1)));
    }

    /// After a trip, switching on asks twice; once the output was on, once is enough again.
    #[test]
    fn switching_on_after_a_trip_asks_twice() {
        let mut view = view(1);
        let mut status = view.panels[0].status.clone();
        let state = status.state.as_mut().expect("online");
        state.protection_state = ProtectionState::OverVoltage;
        view.panels[0].update(status.clone());

        let state = status.state.as_mut().expect("online");
        state.protection_state = ProtectionState::Normal;
        view.panels[0].update(status.clone());

        assert_eq!(press(&mut view, "oy"), None);
        assert_eq!(
            view.input,
            Input::ConfirmOnAfterTrip(ProtectionState::OverVoltage)
        );
        assert_eq!(press(&mut view, "y"), Some(Request::Output(0, true)));

        assert_eq!(
            press(&mut view, "oyn"),
            None,
            "the second dialog can be declined"
        );

        let pulse = status.state.as_mut().expect("online");
        pulse.output = true;
        pulse.set_voltage = 0.0;
        view.panels[0].update(status.clone());
        assert_eq!(
            press(&mut view, "oy"),
            None,
            "a 0 V clear pulse is not switching on"
        );
        view.input = Input::Idle;

        status.state.as_mut().expect("online").set_voltage = 5.0;
        view.panels[0].update(status.clone());
        status.state.as_mut().expect("online").output = false;
        view.panels[0].update(status);

        assert_eq!(press(&mut view, "oy"), Some(Request::Output(0, true)));
    }

    /// A preset is highlighted by digit or arrow and loaded with Enter.
    #[test]
    fn recalls_presets() {
        let mut view = view(3);
        press(&mut view, "m4");

        assert_eq!(view.on_key(KeyCode::Enter), Some(Request::Recall(0, 4)));

        press(&mut view, "m9");
        view.on_key(KeyCode::Up);
        view.on_key(KeyCode::Down);
        view.on_key(KeyCode::Down);
        assert_eq!(view.on_key(KeyCode::Enter), Some(Request::Recall(0, 3)));

        press(&mut view, "m5");
        assert_eq!(view.on_key(KeyCode::Esc), None);
        assert_eq!(press(&mut view, "3"), None);
        assert_eq!(view.selected, 2);
    }

    /// An edit starts from the current setpoint; arrows step it, typing replaces it.
    #[test]
    fn edit_starts_from_the_setpoint() {
        let mut view = view(1);
        press(&mut view, "v");
        assert_eq!(
            view.on_key(KeyCode::Enter),
            Some(Request::SetVoltage(0, 5.0))
        );

        press(&mut view, "v");
        view.on_key(KeyCode::Up);
        view.on_key(KeyCode::PageDown);
        assert_eq!(
            view.on_key(KeyCode::Enter),
            Some(Request::SetVoltage(0, 4.1))
        );

        press(&mut view, "c");
        for _ in 0..200 {
            view.on_key(KeyCode::PageDown);
        }
        view.on_key(KeyCode::Up);
        assert_eq!(
            view.on_key(KeyCode::Enter),
            Some(Request::SetCurrent(0, 0.01))
        );

        press(&mut view, "v");
        view.on_key(KeyCode::Up);
        press(&mut view, "12");
        view.on_key(KeyCode::Backspace);
        assert_eq!(
            view.on_key(KeyCode::Enter),
            Some(Request::SetVoltage(0, 1.0))
        );
    }

    /// Text that is not a number becomes a message, not a request.
    #[test]
    fn rejects_non_numbers() {
        let mut view = view(1);
        press(&mut view, "v1.2.3");

        assert_eq!(view.on_key(KeyCode::Enter), None);
        assert!(view.message.as_ref().is_some_and(|(_, error)| *error));
    }

    /// The history is capped and only grows while the device is online.
    #[test]
    fn history_is_capped() {
        let mut view = view(1);

        for _ in 0..HISTORY + 10 {
            view.panels[0].sample();
        }

        assert_eq!(view.panels[0].voltage_history.len(), HISTORY);

        view.panels[0].status.reach = Reach::Offline("gone".to_owned());
        view.panels[0].voltage_history.clear();
        view.panels[0].sample();
        assert!(view.panels[0].voltage_history.is_empty());
    }

    /// A 0 V clear pulse does not count as the output having been on, so the trip is
    /// still remembered. Only an output on above 0 V forgets it.
    #[test]
    fn zero_volt_pulse_keeps_the_trip() {
        let mut view = view(1);
        let mut status = view.panels[0].status.clone();
        let state = status.state.as_mut().expect("online");
        state.protection_state = ProtectionState::OverVoltage;
        view.panels[0].update(status.clone());

        let state = status.state.as_mut().expect("online");
        state.protection_state = ProtectionState::Normal;
        state.output = true;
        state.set_voltage = 0.0;
        view.panels[0].update(status.clone());
        assert_eq!(view.panels[0].last_trip, Some(ProtectionState::OverVoltage));

        status.state.as_mut().expect("online").set_voltage = 0.01;
        view.panels[0].update(status);
        assert_eq!(view.panels[0].last_trip, None);
    }

    /// The edit line takes at most [`EDIT_LIMIT`] characters and only digits and a point.
    #[test]
    fn edit_line_takes_a_bounded_number() {
        let mut view = view(1);
        press(&mut view, "v123456789a");
        let Input::Editing(edit) = &view.input else {
            panic!("the edit stays open: {:?}", view.input);
        };

        assert_eq!(edit.text, "12345678");

        view.on_key(KeyCode::Esc);
        press(&mut view, "v1a.5");
        let Input::Editing(edit) = &view.input else {
            panic!("the edit stays open: {:?}", view.input);
        };
        assert_eq!(edit.text, "1.5");
    }

    /// Down and the page keys step the value; the steps never go below zero.
    #[test]
    fn arrow_and_page_keys_step_the_value() {
        let mut view = view(1);
        let mut edited = |keys: &[KeyCode]| {
            press(&mut view, "v5");

            for &key in keys {
                view.on_key(key);
            }

            view.on_key(KeyCode::Enter)
        };

        assert_eq!(edited(&[KeyCode::Down]), Some(Request::SetVoltage(0, 4.9)));
        assert_eq!(
            edited(&[KeyCode::PageUp]),
            Some(Request::SetVoltage(0, 6.0))
        );
        assert_eq!(
            edited(&[KeyCode::PageDown]),
            Some(Request::SetVoltage(0, 4.0))
        );
    }

    /// Up and Down move the preset highlight, within 1 to 6.
    #[test]
    fn up_and_down_move_the_preset_highlight() {
        let mut view = view(1);
        press(&mut view, "m");

        for key in [KeyCode::Down, KeyCode::Down, KeyCode::Up] {
            view.on_key(key);
        }

        assert_eq!(view.on_key(KeyCode::Enter), Some(Request::Recall(0, 2)));
    }

    /// Left wraps from the first device to the last; a number past the last does nothing.
    #[test]
    fn device_selection_wraps_and_ignores_missing_numbers() {
        let mut view = view(3);
        view.on_key(KeyCode::Left);
        assert_eq!(view.selected, 2);

        press(&mut view, "4");
        assert_eq!(view.selected, 2);
    }

    /// `q` quits.
    #[test]
    fn q_quits() {
        assert_eq!(press(&mut view(1), "q"), Some(Request::Quit));
    }

    /// Without an identity the current resolution is unknown, so nothing is sampled.
    #[test]
    fn history_waits_for_the_identity() {
        let mut view = view(1);
        view.panels[0].status.identity = None;
        view.panels[0].sample();

        assert!(view.panels[0].current_history.is_empty());
    }

    /// History samples are kept in steps of `1 / scale`.
    #[test]
    fn history_keeps_scaled_steps() {
        let mut history = VecDeque::new();
        push_sample(&mut history, 1.234, 1000.0);
        push_sample(&mut history, 0.000_457, 1e6);

        assert_eq!(history, [1234, 457]);
    }
}
