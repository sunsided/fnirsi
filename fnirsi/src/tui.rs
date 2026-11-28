//! Interactive terminal UI.
//!
//! The screen shows live measurements and lets the operator edit the setpoints and
//! switch the output. Keys are turned into [`Request`]s by [`View::on_key`], which has no
//! access to the device; [`run`] executes them through the same checked API as the
//! command line.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fnirsi_psu::{DeviceInfo, Mode, ProtectionState, Psu, Snapshot};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Sparkline};
use ratatui::{DefaultTerminal, Frame};

use crate::{Link, Result};

/// How long to wait for a key before refreshing the measurements.
const REFRESH: Duration = Duration::from_millis(250);

/// Number of samples kept for the history graphs.
const HISTORY: usize = 240;

/// Longest setpoint the edit line accepts, in characters.
const EDIT_LIMIT: usize = 8;

/// Runs the UI until the operator quits or `stop` is set.
///
/// The terminal is restored on every way out, including a panic.
///
/// # Errors
///
/// Fails if the device stops answering or the terminal cannot be drawn to.
pub fn run(mut psu: Psu<Link>, stop: &AtomicBool) -> Result<()> {
    let mut view = View::new(title(psu.info()), psu.state()?);
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut psu, &mut view, stop);
    ratatui::restore();

    result
}

/// Builds the title bar text from the device identity.
fn title(info: &DeviceInfo) -> String {
    format!(
        " {} · hardware {} · firmware {} ",
        info.model, info.hardware, info.firmware
    )
}

/// Draws, waits for a key or the refresh interval, and acts, until told to quit.
fn event_loop(
    terminal: &mut DefaultTerminal,
    psu: &mut Psu<Link>,
    view: &mut View,
    stop: &AtomicBool,
) -> Result<()> {
    while !stop.load(Ordering::Relaxed) {
        terminal.draw(|frame| draw(frame, view))?;

        if !event::poll(REFRESH)? {
            view.record(psu.state()?);
            continue;
        }

        let Event::Key(key) = event::read()? else {
            continue;
        };

        if key.kind != KeyEventKind::Press {
            continue;
        }

        if is_interrupt(key) {
            break;
        }

        match view.on_key(key.code) {
            Some(Request::Quit) => break,
            Some(request) => execute(psu, view, request)?,
            None => {}
        }
    }

    Ok(())
}

/// Tells whether a key is Ctrl-C. Raw mode delivers it as a key instead of a signal.
fn is_interrupt(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
}

/// Carries out a request on the device and shows the outcome in the message line.
///
/// A refused or failed request is not fatal; only a failing state read is.
fn execute(psu: &mut Psu<Link>, view: &mut View, request: Request) -> Result<()> {
    let outcome = match request {
        Request::Quit => Ok(()),
        Request::SetVoltage(volts) => psu.set_voltage(volts),
        Request::SetCurrent(amps) => psu.set_current(amps),
        Request::Output(on) => psu.set_output(on),
    };
    view.message = outcome.err().map(|error| error.to_string());
    view.record(psu.state()?);

    Ok(())
}

/// What the operator asked for with a key press.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Request {
    /// Leave the UI.
    Quit,
    /// Set the voltage setpoint in volts.
    SetVoltage(f32),
    /// Set the current setpoint in amperes.
    SetCurrent(f32),
    /// Switch the output on or off.
    Output(bool),
}

/// Which setpoint an edit line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The voltage setpoint.
    Voltage,
    /// The current setpoint.
    Current,
}

/// What the keyboard currently does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Input {
    /// Keys are commands.
    Idle,
    /// Keys edit a setpoint. Holds the target and the text typed so far.
    Editing(Target, String),
    /// Waiting for a yes or no before switching the output on.
    ConfirmOn,
}

/// Everything the screen shows. Holds no connection, so it can be tested and drawn alone.
#[derive(Debug, Clone)]
struct View {
    /// Device identity for the title bar.
    title: String,
    /// Latest device state.
    state: Snapshot,
    /// Measured voltage in millivolts, oldest first. At most [`HISTORY`] samples.
    voltage_history: VecDeque<u64>,
    /// Measured current in milliamperes, oldest first. At most [`HISTORY`] samples.
    current_history: VecDeque<u64>,
    /// Keyboard mode.
    input: Input,
    /// Error text of the last failed request. `None` after a success.
    message: Option<String>,
}

impl View {
    /// Creates the view from the first state read.
    fn new(title: String, state: Snapshot) -> Self {
        let mut view = Self {
            title,
            state,
            voltage_history: VecDeque::new(),
            current_history: VecDeque::new(),
            input: Input::Idle,
            message: None,
        };
        view.record(state);

        view
    }

    /// Takes over a fresh state and appends it to the history.
    fn record(&mut self, state: Snapshot) {
        self.state = state;
        push_sample(&mut self.voltage_history, state.measurements.voltage);
        push_sample(&mut self.current_history, state.measurements.current);
    }

    /// Advances the keyboard mode and returns the request the key completes, if any.
    fn on_key(&mut self, key: KeyCode) -> Option<Request> {
        match std::mem::replace(&mut self.input, Input::Idle) {
            Input::Idle => self.on_command_key(key),
            Input::Editing(target, text) => self.on_edit_key(target, text, key),
            Input::ConfirmOn => {
                matches!(key, KeyCode::Char('y' | 'Y')).then_some(Request::Output(true))
            }
        }
    }

    /// Handles a key while no edit or confirmation is active.
    fn on_command_key(&mut self, key: KeyCode) -> Option<Request> {
        match key {
            KeyCode::Char('q') | KeyCode::Esc => return Some(Request::Quit),
            KeyCode::Char('v') => self.input = Input::Editing(Target::Voltage, String::new()),
            KeyCode::Char('c') => self.input = Input::Editing(Target::Current, String::new()),
            // Switching off needs no confirmation; switching on does.
            KeyCode::Char('o') if self.state.output => return Some(Request::Output(false)),
            KeyCode::Char('o') => self.input = Input::ConfirmOn,
            _ => {}
        }

        None
    }

    /// Handles a key while a setpoint is being typed.
    fn on_edit_key(&mut self, target: Target, mut text: String, key: KeyCode) -> Option<Request> {
        match key {
            KeyCode::Enter => return self.finish_edit(target, &text),
            KeyCode::Esc => return None,
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if (c.is_ascii_digit() || c == '.') && text.len() < EDIT_LIMIT => {
                text.push(c);
            }
            _ => {}
        }

        self.input = Input::Editing(target, text);

        None
    }

    /// Turns the typed text into a request, or into a message if it is not a number.
    fn finish_edit(&mut self, target: Target, text: &str) -> Option<Request> {
        let Ok(value) = text.parse::<f32>() else {
            self.message = Some(format!("\"{text}\" is not a number"));
            return None;
        };

        Some(match target {
            Target::Voltage => Request::SetVoltage(value),
            Target::Current => Request::SetCurrent(value),
        })
    }
}

/// Appends a measurement to a history in thousandths, dropping the oldest when full.
fn push_sample(history: &mut VecDeque<u64>, value: f32) {
    if history.len() == HISTORY {
        history.pop_front();
    }

    // Float to integer `as` saturates, and negative noise around zero clamps to zero.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to be non-negative and the cast saturates"
    )]
    history.push_back((value.max(0.0) * 1000.0).round() as u64);
}

/// Draws the whole screen.
fn draw(frame: &mut Frame<'_>, view: &View) {
    let [readout, details, voltage, current, footer] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Length(5),
        Constraint::Min(3),
        Constraint::Min(3),
        Constraint::Length(3),
    ])
    .areas(frame.area());

    draw_readout(frame, readout, view);
    draw_details(frame, details, view);
    draw_history(
        frame,
        voltage,
        " voltage ",
        &view.voltage_history,
        Color::Yellow,
    );
    draw_history(
        frame,
        current,
        " current ",
        &view.current_history,
        Color::Cyan,
    );
    draw_footer(frame, footer, view);
}

/// Draws the measured values and the output state.
fn draw_readout(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let measured = view.state.measurements;
    let output = if view.state.output {
        Span::styled(
            " OUTPUT ON ",
            Style::new().bg(Color::Red).fg(Color::White).bold(),
        )
    } else {
        Span::styled(" output off ", Style::new().fg(Color::DarkGray))
    };
    let mode = match view.state.mode {
        Mode::ConstantVoltage => "CV",
        Mode::ConstantCurrent => "CC",
        Mode::Unknown(_) => "??",
    };
    let lines = vec![
        Line::from(vec![output, Span::raw(format!("  {mode}"))]),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                format!("{:7.2} V", measured.voltage),
                Style::new().fg(Color::Yellow).bold(),
            ),
            Span::styled(
                format!("   {:6.3} A", measured.current),
                Style::new().fg(Color::Cyan).bold(),
            ),
            Span::styled(format!("   {:7.2} W", measured.power), Style::new().bold()),
        ]),
    ];
    let block = Block::bordered().title(view.title.as_str());

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Draws setpoints, supply data and the protection state.
fn draw_details(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let state = &view.state;
    let protection = match state.protection_state {
        ProtectionState::Normal => Span::raw("normal"),
        tripped => Span::styled(format!("{tripped:?}"), Style::new().fg(Color::Red).bold()),
    };
    let lines = vec![
        Line::from(format!(
            "Setpoint    {:.2} V   {:.3} A",
            state.set_voltage, state.set_current
        )),
        Line::from(format!(
            "Input       {:.2} V   {:.1} °C",
            state.input_voltage, state.temperature
        )),
        Line::from(vec![Span::raw("Protection  "), protection]),
    ];

    frame.render_widget(Paragraph::new(lines).block(Block::bordered()), area);
}

/// Draws one history graph.
fn draw_history(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    history: &VecDeque<u64>,
    color: Color,
) {
    let width = usize::from(area.width.saturating_sub(2));
    let recent: Vec<u64> = history
        .iter()
        .skip(history.len().saturating_sub(width))
        .copied()
        .collect();
    let sparkline = Sparkline::default()
        .block(Block::bordered().title(title))
        .data(&recent)
        .style(Style::new().fg(color));

    frame.render_widget(sparkline, area);
}

/// Draws the prompt, the last error or the key help.
fn draw_footer(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let line = match (&view.input, &view.message) {
        (Input::Editing(Target::Voltage, text), _) => Line::from(format!("Voltage [V]: {text}_")),
        (Input::Editing(Target::Current, text), _) => Line::from(format!("Current [A]: {text}_")),
        (Input::ConfirmOn, _) => Line::from(format!(
            "Switch output ON at {:.2} V / {:.3} A? (y/n)",
            view.state.set_voltage, view.state.set_current
        ))
        .style(Style::new().fg(Color::Red).bold()),
        (Input::Idle, Some(message)) => {
            Line::from(message.as_str()).style(Style::new().fg(Color::Red))
        }
        (Input::Idle, None) => Line::from("v voltage   c current   o output   q quit"),
    };

    frame.render_widget(Paragraph::new(line).block(Block::bordered()), area);
}

#[cfg(test)]
mod tests {
    use fnirsi_psu::sim::Simulator;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    /// Builds a view of the simulator's initial state.
    fn view() -> View {
        View::new(" IPS3608 ".to_owned(), Simulator::default().snapshot())
    }

    /// Feeds the characters of `keys` to the view and returns the last request.
    fn type_keys(view: &mut View, keys: &str) -> Option<Request> {
        keys.chars()
            .map(|c| view.on_key(KeyCode::Char(c)))
            .last()
            .flatten()
    }

    /// Renders the view to text on an 80 by 24 screen.
    fn render(view: &View) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test backend works");
        terminal.draw(|frame| draw(frame, view)).expect("draws");

        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }

    /// Typing a number and Enter yields a setpoint request.
    #[test]
    fn edits_voltage() {
        let mut view = view();

        assert_eq!(type_keys(&mut view, "v3.3x"), None);
        assert_eq!(
            view.input,
            Input::Editing(Target::Voltage, "3.3".to_owned())
        );
        assert_eq!(view.on_key(KeyCode::Enter), Some(Request::SetVoltage(3.3)));
        assert_eq!(view.input, Input::Idle);
    }

    /// Escape abandons an edit and Backspace removes a character.
    #[test]
    fn cancels_and_corrects_edits() {
        let mut view = view();
        type_keys(&mut view, "c12");
        view.on_key(KeyCode::Backspace);

        assert_eq!(view.input, Input::Editing(Target::Current, "1".to_owned()));
        assert_eq!(view.on_key(KeyCode::Esc), None);
        assert_eq!(view.input, Input::Idle);
    }

    /// Text that is not a number becomes a message, not a request.
    #[test]
    fn rejects_malformed_number() {
        let mut view = view();
        type_keys(&mut view, "v1.2.3");

        assert_eq!(view.on_key(KeyCode::Enter), None);
        assert!(view.message.is_some());
    }

    /// Switching on asks first; anything but yes cancels.
    #[test]
    fn output_on_needs_confirmation() {
        let mut view = view();

        assert_eq!(type_keys(&mut view, "o"), None);
        assert_eq!(view.input, Input::ConfirmOn);
        assert_eq!(type_keys(&mut view, "n"), None);
        assert_eq!(type_keys(&mut view, "oy"), Some(Request::Output(true)));
    }

    /// Switching off is immediate.
    #[test]
    fn output_off_is_immediate() {
        let mut view = view();
        view.state.output = true;

        assert_eq!(type_keys(&mut view, "o"), Some(Request::Output(false)));
    }

    /// The screen shows identity, setpoints and the key help.
    #[test]
    fn renders_state() {
        let screen = render(&view());

        assert!(screen.contains("IPS3608"));
        assert!(screen.contains("output off"));
        assert!(screen.contains("Setpoint    5.00 V   1.000 A"));
        assert!(screen.contains("q quit"));
    }

    /// The confirmation prompt names the setpoints about to be applied.
    #[test]
    fn renders_confirmation_prompt() {
        let mut view = view();
        type_keys(&mut view, "o");

        assert!(render(&view).contains("Switch output ON at 5.00 V / 1.000 A? (y/n)"));
    }

    /// The history keeps at most its limit of samples.
    #[test]
    fn history_is_bounded() {
        let mut view = view();

        for _ in 0..HISTORY * 2 {
            view.record(view.state);
        }

        assert_eq!(view.voltage_history.len(), HISTORY);
    }
}
