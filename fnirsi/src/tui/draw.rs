//! Drawing the screen from a [`View`].
//!
//! The layout is in the spirit of a bench supply's front panel: large voltage, current
//! and power readouts with status badges, the setpoints beside them, and one tab per
//! device. It does not copy the screen of any particular model.
//!
//! ```text
//! tabs: one per device, MCP endpoint
//! ┌ readout: V / A / W ───────┐┌ setpoints, supply, limits ┐
//! └───────────────────────────┘└───────────────────────────┘
//! ┌ history ──────────────────┐┌ presets ──────────────────┐
//! └───────────────────────────┘└───────────────────────────┘
//! message
//! keys or prompt
//! ```

use std::collections::VecDeque;

use fnirsi_psu::{ControlPolicy, Mode, ProtectionState, Snapshot};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Sparkline};

use super::digits;
use super::view::{Edit, Field, Input, Panel, View};
use crate::hub::Reach;

/// Colour of everything that shows a voltage.
const VOLTAGE: Color = Color::Yellow;

/// Colour of everything that shows a current.
const CURRENT: Color = Color::Cyan;

/// Colour of the power readout.
const POWER: Color = Color::LightMagenta;

/// Colour of labels and other secondary text.
const DIM: Color = Color::DarkGray;

/// Width of the right-hand column in cells.
const SIDE_WIDTH: u16 = 30;

/// Smallest terminal the full layout fits in, as width and height.
const FULL_SIZE: (u16, u16) = (76, 22);

/// Draws the whole screen, or a plain list if the terminal is too small for it.
pub fn draw(frame: &mut Frame<'_>, view: &View) {
    let area = frame.area();

    if area.width < FULL_SIZE.0 || area.height < FULL_SIZE.1 {
        draw_compact(frame, area, view);
        return;
    }

    let [tabs, upper, lower, message, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(13),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let columns = [Constraint::Min(40), Constraint::Length(SIDE_WIDTH)];
    let [readout, side] = Layout::horizontal(columns).areas(upper);
    let [history, presets] = Layout::horizontal(columns).areas(lower);
    let panel = view.panel();

    draw_tabs(frame, tabs, view);
    draw_readout(frame, readout, panel);
    draw_side(frame, side, panel);
    draw_history(frame, history, panel);
    draw_presets(frame, presets, panel);
    frame.render_widget(Paragraph::new(message_line(view)), message);
    frame.render_widget(Paragraph::new(footer_line(view)), footer);
    draw_dialog(frame, area, view);
}

/// Width of a dialog in cells.
const DIALOG_WIDTH: u16 = 46;

/// Draws the dialog of the active input mode over the middle of the screen.
fn draw_dialog(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let panel = view.panel();
    let (title, lines) = match &view.input {
        Input::Idle => return,
        Input::Editing(edit) => (edit_title(edit), edit_lines(panel, edit)),
        Input::ConfirmOn => ("SWITCH OUTPUT ON?", confirm_lines(panel)),
        Input::ConfirmOnAfterTrip(trip) => ("PROTECTION TRIPPED", after_trip_lines(*trip)),
        Input::Recall(slot) => ("LOAD PRESET", recall_lines(panel, *slot)),
    };
    let width = DIALOG_WIDTH.min(area.width);
    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let block = Block::bordered()
        .title(format!(" {} · {title} ", panel.name))
        .border_style(Style::new().add_modifier(Modifier::BOLD));

    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// Returns the dialog title of an edit.
const fn edit_title(edit: &Edit) -> &'static str {
    match edit.field {
        Field::Voltage => "SET VOLTAGE",
        Field::Current => "SET CURRENT",
    }
}

/// Returns the highest value the device and the operator's limits allow for `field`.
fn ceiling(panel: &Panel, field: Field) -> Option<f32> {
    let (_, capabilities) = panel.status.identity.as_ref()?;

    Some(match field {
        Field::Voltage => capabilities.max_voltage.min(panel.policy.max_voltage),
        Field::Current => capabilities.max_current.min(panel.policy.max_current),
    })
}

/// Builds a dim line of key hints for a dialog.
fn hint(text: &'static str) -> Line<'static> {
    Line::from(Span::styled(text, Style::new().fg(DIM)))
}

/// Builds the body of the setpoint dialog: the value, its allowed range and the keys.
///
/// The value turns red while it is above the allowed range; the device library would
/// refuse it.
fn edit_lines(panel: &Panel, edit: &Edit) -> Vec<Line<'static>> {
    let (unit, colour) = match edit.field {
        Field::Voltage => ("V", VOLTAGE),
        Field::Current => ("A", CURRENT),
    };
    let ceiling = ceiling(panel, edit.field);
    let over = edit
        .text
        .parse::<f32>()
        .ok()
        .zip(ceiling)
        .is_some_and(|(value, max)| value > max);
    let mut style = Style::new()
        .fg(if over { Color::Red } else { colour })
        .add_modifier(Modifier::BOLD);

    if edit.replace {
        style = style.add_modifier(Modifier::REVERSED);
    }

    let range = ceiling.map_or_else(String::new, |max| {
        format!("   allowed 0 – {max:.*} {unit}", edit.field.decimals())
    });

    vec![
        Line::from(""),
        Line::from(vec![
            Span::raw("   "),
            Span::styled(edit.text.clone(), style),
            Span::raw(format!("▏{unit}")),
        ]),
        Line::from(Span::styled(
            range,
            Style::new().fg(if over { Color::Red } else { DIM }),
        )),
        Line::from(""),
        hint("   ↑↓ step · PgUp/PgDn big step"),
        hint("   type a value · Enter apply · Esc cancel"),
    ]
}

/// Returns the name of a tripped protection without the badge padding.
fn trip_name(trip: ProtectionState) -> &'static str {
    protection_label(trip).map_or("a protection", str::trim)
}

/// Builds the body of the second output-on confirmation after a trip.
fn after_trip_lines(trip: ProtectionState) -> Vec<Line<'static>> {
    let warning = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);

    vec![
        Line::from(""),
        Line::from(Span::styled(
            format!(
                "   {} tripped since the output was last on.",
                trip_name(trip)
            ),
            warning,
        )),
        Line::from("   Check the load before switching on again."),
        Line::from(""),
        hint("   Enter or y switch ON anyway · any other key cancel"),
    ]
}

/// Builds the body of the output-on confirmation: what would be switched on.
fn confirm_lines(panel: &Panel) -> Vec<Line<'static>> {
    let setpoints = panel.status.state.map_or_else(String::new, |state| {
        format!(
            "   {:.2} V   {:.3} A   up to {:.2} W",
            state.set_voltage,
            state.set_current,
            state.set_voltage * state.set_current
        )
    });

    vec![
        Line::from(""),
        Line::from(Span::styled(
            setpoints,
            Style::new().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        hint("   Enter or y switch ON · any other key cancel"),
    ]
}

/// Builds the body of the preset dialog: the six presets with `slot` highlighted.
fn recall_lines(panel: &Panel, slot: u8) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = panel
        .status
        .state
        .iter()
        .flat_map(|state| state.presets.iter().enumerate())
        .map(|(index, preset)| {
            let text = format!(
                "   M{}  {:6.2} V  {:6.3} A   ",
                index + 1,
                preset.voltage,
                preset.current
            );
            let style = if index + 1 == usize::from(slot) {
                Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::new()
            };

            Line::from(Span::styled(text, style))
        })
        .collect();
    lines.push(Line::from(""));
    lines.push(hint("   ↑↓ or 1–6 choose · Enter load · Esc cancel"));

    lines
}

/// Draws one line per device. Used when the terminal is too small for the full layout.
fn draw_compact(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let mut lines: Vec<Line<'_>> = view
        .panels
        .iter()
        .enumerate()
        .map(|(index, panel)| {
            let marker = if index == view.selected { ">" } else { " " };
            let text = match panel.status.state {
                Some(state) if panel.is_online() => format!(
                    "{:.2} V {:.3} A {}",
                    state.measurements.voltage,
                    state.measurements.current,
                    if state.output { "ON" } else { "off" }
                ),
                _ => "offline".to_owned(),
            };

            Line::from(format!("{marker}{} {text}", panel.name))
        })
        .collect();
    lines.push(footer_line(view));

    frame.render_widget(Paragraph::new(lines), area);
}

/// Draws the device tabs and, at the right, the MCP endpoint.
fn draw_tabs(frame: &mut Frame<'_>, area: Rect, view: &View) {
    let mut spans = vec![Span::styled(
        " FNIRSI ",
        Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED),
    )];

    for (index, panel) in view.panels.iter().enumerate() {
        let (mark, colour) = match &panel.status.reach {
            Reach::Online if panel.output_on() => ("●", Color::Red),
            Reach::Online => ("○", Color::Green),
            Reach::Connecting => ("…", DIM),
            Reach::Offline(_) => ("✕", Color::Red),
        };
        let mut style = Style::new();

        if index == view.selected {
            style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        } else {
            style = style.fg(DIM);
        }

        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" {} {} ", index + 1, panel.name),
            style,
        ));
        spans.push(Span::styled(mark, Style::new().fg(colour)));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);

    if let Some(endpoint) = &view.endpoint {
        let text = Line::from(Span::styled(
            format!("MCP {endpoint} "),
            Style::new().fg(DIM),
        ));
        frame.render_widget(Paragraph::new(text.right_aligned()), area);
    }
}

/// Builds the block title of the readout from the device identity.
///
/// Name, device address and model stand out from the frame; the rest is dimmed.
fn identity(panel: &Panel) -> Line<'static> {
    let strong = Style::new().fg(Color::Reset).add_modifier(Modifier::BOLD);
    let dim = Style::new().fg(DIM);
    let mut spans = vec![Span::styled(format!(" {}", panel.name), strong)];

    if let Some(state) = &panel.status.state {
        spans.push(Span::styled(format!(" #{}", state.address), strong));
    }

    if let Some((info, _)) = &panel.status.identity {
        spans.push(Span::styled(" · ", dim));
        spans.push(Span::styled(info.model.to_string(), strong));
        spans.push(Span::styled(
            format!(" · HW {} · FW {}", info.hardware, info.firmware),
            dim,
        ));
    }

    if let Some(serial) = &panel.serial {
        spans.push(Span::styled(format!(" · SN {serial}"), dim));
    }

    spans.push(Span::raw(" "));

    Line::from(spans)
}

/// Draws the large voltage, current and power readouts with their status badges.
fn draw_readout(frame: &mut Frame<'_>, area: Rect, panel: &Panel) {
    let border = if panel.output_on() { Color::Red } else { DIM };
    let block = Block::bordered()
        .title(identity(panel))
        .border_style(Style::new().fg(border));

    let Some(state) = panel.status.state.filter(|_| panel.is_online()) else {
        let reason = match &panel.status.reach {
            Reach::Offline(reason) => format!("OFFLINE: {reason}"),
            Reach::Connecting | Reach::Online => "connecting…".to_owned(),
        };
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(reason, Style::new().fg(Color::Red))),
            Line::from(Span::styled(
                "retrying; SPACE still sends ALL OFF",
                Style::new().fg(DIM),
            )),
        ];
        frame.render_widget(Paragraph::new(lines).centered().block(block), area);
        return;
    };

    let measured = state.measurements;
    let mut lines = big(
        &format!("{:6.2}", measured.voltage),
        "V",
        VOLTAGE,
        &mode_badge(&state),
    );
    lines.push(Line::from(""));
    let (current, unit) = current_text(measured.current, panel.current_step());
    lines.extend(big(&current, unit, CURRENT, &output_badge(&state)));
    lines.push(Line::from(""));
    lines.extend(big(
        &format!("{:6.2}", measured.power),
        "W",
        POWER,
        &protection_badge(&state),
    ));

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Formats a measured current to the resolution `step` of the device, in amperes.
///
/// At 1 mA resolution the value is shown in amperes. A finer resolution ranges down to
/// milliamperes below 1 A and to microamperes below 1 mA.
fn current_text(amps: f32, step: f32) -> (String, &'static str) {
    if step >= 1e-3 || amps.abs() >= 1.0 {
        (format!("{amps:6.3}"), "A")
    } else if amps.abs() >= 1e-3 {
        (format!("{:7.3}", amps * 1e3), "mA")
    } else {
        (format!("{:6.0}", amps * 1e6), "µA")
    }
}

/// Builds the three lines of one large readout: digits, unit and a badge on the middle row.
fn big(
    value: &str,
    unit: &'static str,
    colour: Color,
    badge: &Span<'static>,
) -> Vec<Line<'static>> {
    let style = Style::new().fg(colour).add_modifier(Modifier::BOLD);

    digits::render(value)
        .into_iter()
        .enumerate()
        .map(|(row, digits)| {
            let mut spans = vec![Span::raw("  "), Span::styled(digits, style)];

            if row == 1 {
                spans.push(Span::styled(format!(" {unit}   "), style));
                spans.push(badge.clone());
            }

            Line::from(spans)
        })
        .collect()
}

/// Builds a badge: a short label on a coloured background.
fn badge(label: &'static str, background: Color) -> Span<'static> {
    Span::styled(
        label,
        Style::new()
            .bg(background)
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD),
    )
}

/// Builds the badge that tells constant voltage from constant current.
fn mode_badge(state: &Snapshot) -> Span<'static> {
    match state.mode {
        _ if !state.output => Span::styled(" CV ", Style::new().fg(DIM)),
        Mode::ConstantVoltage => badge(" CV ", Color::Green),
        Mode::ConstantCurrent => badge(" CC ", Color::Yellow),
        Mode::Unknown(_) => badge(" ?? ", Color::Gray),
    }
}

/// Builds the badge that shows whether the output is on.
fn output_badge(state: &Snapshot) -> Span<'static> {
    if state.output {
        Span::styled(
            " OUTPUT ON ",
            Style::new()
                .bg(Color::Red)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" OUTPUT OFF ", Style::new().fg(DIM))
    }
}

/// Returns the front-panel abbreviation of a protection state. `None` means no trip.
const fn protection_label(state: ProtectionState) -> Option<&'static str> {
    match state {
        ProtectionState::Normal => None,
        ProtectionState::OverVoltage => Some(" OVP "),
        ProtectionState::OverCurrent => Some(" OCP "),
        ProtectionState::OverPower => Some(" OPP "),
        ProtectionState::OverTemperature => Some(" OTP "),
        ProtectionState::UnderVoltage => Some(" LVP "),
        ProtectionState::ReverseConnection => Some(" REV "),
        ProtectionState::Unknown(_) => Some(" PROT? "),
    }
}

/// Builds the badge that shows a tripped protection.
fn protection_badge(state: &Snapshot) -> Span<'static> {
    protection_label(state.protection_state).map_or_else(
        || Span::styled(" PROT OK ", Style::new().fg(DIM)),
        |label| {
            Span::styled(
                label,
                Style::new()
                    .bg(Color::Red)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD | Modifier::SLOW_BLINK),
            )
        },
    )
}

/// Builds a line of the side column: a dim label and a value.
fn field(label: &str, value: String, colour: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {label:<8}"), Style::new().fg(DIM)),
        Span::styled(value, Style::new().fg(colour).add_modifier(Modifier::BOLD)),
    ])
}

/// Formats an operator limit for display next to a setpoint. Empty if there is none.
fn limit(value: f32) -> String {
    if value.is_finite() {
        format!("  ≤{value:.2}")
    } else {
        String::new()
    }
}

/// Builds the lines of the side column from the device state and the operator's limits.
fn side_lines(state: &Snapshot, policy: ControlPolicy) -> Vec<Line<'static>> {
    let protection = state.protection;
    vec![
        field(
            "V-SET",
            format!("{:6.2} V{}", state.set_voltage, limit(policy.max_voltage)),
            VOLTAGE,
        ),
        field(
            "I-SET",
            format!("{:6.3} A{}", state.set_current, limit(policy.max_current)),
            CURRENT,
        ),
        Line::from(""),
        field(
            "INPUT",
            format!("{:6.2} V", state.input_voltage),
            Color::Reset,
        ),
        field(
            "TEMP",
            format!("{:6.1} °C", state.temperature),
            Color::Reset,
        ),
        field(
            "CHARGE",
            format!("{:6.3} Ah", state.capacity_ah),
            Color::Reset,
        ),
        field(
            "ENERGY",
            format!("{:6.3} Wh", state.energy_wh),
            Color::Reset,
        ),
        Line::from(""),
        field(
            "OVP/OCP",
            format!(
                "{:.1} V  {:.2} A",
                protection.over_voltage, protection.over_current
            ),
            DIM,
        ),
        field(
            "OPP/OTP",
            format!(
                "{:.1} W  {:.0} °C",
                protection.over_power, protection.over_temperature
            ),
            DIM,
        ),
        field("LVP", format!("{:.1} V", protection.under_voltage), DIM),
    ]
}

/// Draws setpoints, supply data and protection thresholds.
fn draw_side(frame: &mut Frame<'_>, area: Rect, panel: &Panel) {
    let block = Block::bordered()
        .title(" SET · SUPPLY · LIMITS ")
        .border_style(Style::new().fg(DIM));

    let Some(state) = panel.status.state else {
        frame.render_widget(block, area);
        return;
    };

    let lines = side_lines(&state, panel.policy);

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Draws the voltage and current history graphs.
fn draw_history(frame: &mut Frame<'_>, area: Rect, panel: &Panel) {
    let block = Block::bordered()
        .title(" HISTORY ")
        .border_style(Style::new().fg(DIM));
    let inner = block.inner(area);
    let [voltage, current] =
        Layout::vertical([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(inner);

    frame.render_widget(block, area);
    let step = panel.current_step();
    draw_graph(frame, voltage, &panel.voltage_history, VOLTAGE, |peak| {
        format!(" V  peak {}.{:03}", peak / 1000, peak % 1000)
    });
    draw_graph(frame, current, &panel.current_history, CURRENT, |peak| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "exact up to 2^24 steps, far above any rated current"
        )]
        let (value, unit) = current_text(peak as f32 * step, step);
        format!(" A  peak {} {unit}", value.trim_start())
    });
}

/// Draws one history graph with a label line that `peak_label` builds from its peak.
fn draw_graph(
    frame: &mut Frame<'_>,
    area: Rect,
    history: &VecDeque<u64>,
    colour: Color,
    peak_label: impl Fn(u64) -> String,
) {
    if area.height < 2 {
        return;
    }

    let [label, graph] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    let visible: Vec<u64> = history
        .iter()
        .skip(history.len().saturating_sub(usize::from(graph.width)))
        .copied()
        .collect();
    let peak = visible.iter().max().copied().unwrap_or(0);
    let text = peak_label(peak);

    frame.render_widget(
        Paragraph::new(Span::styled(text, Style::new().fg(DIM))),
        label,
    );
    frame.render_widget(
        Sparkline::default()
            .data(&visible)
            .style(Style::new().fg(colour)),
        graph,
    );
}

/// Draws the six presets stored in the device.
fn draw_presets(frame: &mut Frame<'_>, area: Rect, panel: &Panel) {
    let block = Block::bordered()
        .title(" PRESETS · m then 1–6 ")
        .border_style(Style::new().fg(DIM));
    let lines: Vec<Line<'_>> = panel
        .status
        .state
        .iter()
        .flat_map(|state| state.presets.iter().enumerate())
        .map(|(index, preset)| {
            Line::from(vec![
                Span::styled(format!(" M{} ", index + 1), Style::new().fg(DIM)),
                Span::styled(
                    format!("{:6.2} V", preset.voltage),
                    Style::new().fg(VOLTAGE),
                ),
                Span::styled(
                    format!("  {:6.3} A", preset.current),
                    Style::new().fg(CURRENT),
                ),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Builds the line that shows the outcome of the last request.
fn message_line(view: &View) -> Line<'_> {
    match &view.message {
        Some((text, true)) => Line::from(Span::styled(
            format!(" {text}"),
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        )),
        Some((text, false)) => Line::from(Span::styled(
            format!(" {text}"),
            Style::new().fg(Color::Green),
        )),
        None => Line::from(""),
    }
}

/// Builds the bottom line: the keys, or the prompt of the active input mode.
///
/// A prompt always names the device it is about.
fn footer_line(view: &View) -> Line<'_> {
    let name = &view.panel().name;
    let prompt = Style::new().add_modifier(Modifier::BOLD);

    match &view.input {
        Input::Idle => Line::from(vec![
            Span::raw(" v volts  c amps  o output  m preset  r clear  Tab dev  "),
            Span::styled(
                " SPACE ALL OFF ",
                Style::new()
                    .bg(Color::Red)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  q quit"),
        ]),
        Input::Editing(edit) => {
            let what = match edit.field {
                Field::Voltage => "voltage [V]",
                Field::Current => "current [A]",
            };

            Line::from(Span::styled(
                format!(
                    " {name}: {what} > {}_   ↑↓ step · Enter apply · Esc cancel",
                    edit.text
                ),
                prompt,
            ))
        }
        Input::ConfirmOn => {
            let setpoints = view.panel().status.state.map_or_else(String::new, |state| {
                format!(
                    " at {:.2} V / {:.3} A",
                    state.set_voltage, state.set_current
                )
            });

            Line::from(Span::styled(
                format!(
                    " Switch output of \"{name}\" ON{setpoints}?  Enter/y yes · any other key no"
                ),
                prompt.fg(Color::Red),
            ))
        }
        Input::ConfirmOnAfterTrip(trip) => Line::from(Span::styled(
            format!(
                " {} tripped on \"{name}\": switch ON anyway?  Enter/y yes · other key no",
                trip_name(*trip)
            ),
            prompt.fg(Color::Red),
        )),
        Input::Recall(slot) => Line::from(Span::styled(
            format!(" {name}: load preset M{slot}?  ↑↓ or 1–6 choose · Enter load · Esc cancel"),
            prompt,
        )),
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;

    use super::*;
    use crate::tui::view::tests::view;

    /// Renders `view` at the given size and returns the screen as text.
    fn screen(view: &View, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(|frame| draw(frame, view)).expect("draws");
        let buffer = terminal.backend().buffer();

        buffer
            .content()
            .chunks(usize::from(width))
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The full layout shows every device tab, the setpoints, presets and the stop key.
    #[test]
    fn full_layout_shows_the_essentials() {
        let mut view = view(2);
        view.endpoint = Some("http://127.0.0.1:8808/mcp".to_owned());
        let text = screen(&view, 80, 24);

        for expected in [
            "1 psu1",
            "2 psu2",
            "V-SET",
            "I-SET",
            "OUTPUT OFF",
            "M6",
            "SPACE ALL OFF",
            "8808/mcp",
        ] {
            assert!(text.contains(expected), "missing {expected} in\n{text}");
        }
    }

    /// A current is ranged down to mA and µA only on a device that resolves microamperes.
    #[test]
    fn current_ranges_by_resolution() {
        let text = |amps, step| {
            let (value, unit) = current_text(amps, step);
            format!("{} {unit}", value.trim())
        };

        assert_eq!(text(0.000_457_2, 1e-3), "0.000 A");
        assert_eq!(text(1.5, 1e-6), "1.500 A");
        assert_eq!(text(0.123_456, 1e-6), "123.456 mA");
        assert_eq!(text(0.000_457_2, 1e-6), "457 µA");
        assert_eq!(text(0.0, 1e-6), "0 µA");
    }

    /// The confirmation names the device it would switch on.
    #[test]
    fn confirmation_names_the_device() {
        let mut view = view(2);
        view.on_key(KeyCode::Tab);
        view.on_key(KeyCode::Char('o'));

        assert!(screen(&view, 100, 30).contains("Switch output of \"psu2\" ON"));
    }

    /// Each interaction opens a dialog that names the device and shows what it will do.
    #[test]
    fn dialogs_show_what_they_do() {
        let mut view = view(1);
        view.on_key(KeyCode::Char('v'));
        let edit = screen(&view, 80, 24);
        view.on_key(KeyCode::Esc);
        view.on_key(KeyCode::Char('m'));
        view.on_key(KeyCode::Char('2'));
        let recall = screen(&view, 80, 24);
        view.on_key(KeyCode::Esc);
        view.on_key(KeyCode::Char('o'));
        let confirm = screen(&view, 80, 24);

        assert!(
            edit.contains("psu1 · SET VOLTAGE") && edit.contains("5.00▏V"),
            "{edit}"
        );
        assert!(edit.contains("allowed 0 – 36.00 V"), "{edit}");
        assert!(
            recall.contains("psu1 · LOAD PRESET") && recall.contains("load preset M2?"),
            "{recall}"
        );
        assert!(
            confirm.contains("SWITCH OUTPUT ON?") && confirm.contains("up to 5.00 W"),
            "{confirm}"
        );
    }

    /// The second confirmation after a trip names the protection and the device.
    #[test]
    fn second_confirmation_names_the_trip() {
        let mut view = view(1);
        view.panels[0].last_trip = Some(ProtectionState::OverVoltage);
        view.on_key(KeyCode::Char('o'));
        view.on_key(KeyCode::Enter);
        let text = screen(&view, 80, 24);

        assert!(text.contains("PROTECTION TRIPPED"), "{text}");
        assert!(
            text.contains("OVP tripped since the output was last on"),
            "{text}"
        );
        assert!(
            text.contains("OVP tripped on \"psu1\": switch ON anyway?"),
            "{text}"
        );
        assert!(
            text.contains("other key no"),
            "the cancel hint fits 80 columns: {text}"
        );
    }

    /// The key hints fit an 80-column terminal, the stop key included.
    #[test]
    fn key_hints_fit_80_columns() {
        let text = screen(&view(1), 80, 24);

        assert!(
            text.contains("r clear") && text.contains("q quit"),
            "{text}"
        );
    }

    /// An offline device shows why, and the screen still draws.
    #[test]
    fn offline_device_shows_the_reason() {
        let mut view = view(1);
        view.panels[0].status.reach = Reach::Offline("serial ABC is not attached".to_owned());

        assert!(screen(&view, 80, 24).contains("OFFLINE: serial ABC is not attached"));
    }

    /// Tiny and odd terminal sizes draw without panicking.
    #[test]
    fn small_terminals_do_not_panic() {
        let view = view(3);

        let mut editing = view.clone();
        editing.on_key(KeyCode::Char('m'));

        for (width, height) in [(1, 1), (20, 5), (75, 24), (80, 21), (76, 22), (200, 60)] {
            assert_eq!(
                screen(&editing, width, height).lines().count(),
                usize::from(height)
            );
            let text = screen(&view, width, height);
            assert_eq!(text.lines().count(), usize::from(height));
        }

        assert!(screen(&view, 40, 8).contains("psu3"));
    }
}
