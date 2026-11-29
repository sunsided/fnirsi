//! Interactive terminal UI for one or several devices.
//!
//! Keys are turned into [`Request`]s by [`View::on_key`], which has no access to the
//! devices. [`Session::execute`] queues them to the device workers of the [`Hub`], so
//! the screen never waits on a device: a supply that stops answering does not freeze
//! the keyboard, the emergency stop least of all.

mod digits;
mod draw;
mod view;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use self::view::{Panel, Request, View};
use crate::Result;
use crate::hub::{Device, Hub, Reply};

/// How long to wait for a key before redrawing.
const TICK: Duration = Duration::from_millis(100);

/// How long a success message stays on screen. Errors stay until the next interaction.
const MESSAGE_TIME: Duration = Duration::from_secs(4);

/// Time between two samples of the history graphs.
const SAMPLE: Duration = Duration::from_millis(250);

/// Runs the UI until the operator quits or `stop` is set.
///
/// The terminal is restored on every way out, including a panic. Leaving the UI does
/// not switch any output.
///
/// # Errors
///
/// Fails if the terminal cannot be read from or drawn to.
pub fn run(hub: &Hub, endpoint: Option<String>, stop: &AtomicBool) -> Result<()> {
    let panels = hub
        .devices()
        .iter()
        .map(|device| Panel::new(device.name.clone(), device.serial.clone(), device.policy))
        .collect();
    let mut session = Session {
        hub,
        view: View::new(panels, endpoint),
        pending: Vec::new(),
        sample_at: Instant::now(),
        success_until: Instant::now(),
    };
    let mut terminal = ratatui::init();
    let result = session.event_loop(&mut terminal, stop);
    ratatui::restore();

    result
}

/// Tells whether a key is Ctrl-C. Raw mode delivers it as a key instead of a signal.
fn is_interrupt(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
}

/// A running UI: the view, the devices behind it and the requests still under way.
struct Session<'a> {
    /// The devices and their workers.
    hub: &'a Hub,
    /// What the screen shows.
    view: View,
    /// Requests the workers have not answered yet, each with the text to show on success.
    pending: Vec<(String, Reply<()>)>,
    /// When the history graphs take their next sample.
    sample_at: Instant,
    /// When a success message is taken off the screen.
    success_until: Instant,
}

impl Session<'_> {
    /// Draws, waits for a key or the tick, and acts, until told to quit.
    fn event_loop(&mut self, terminal: &mut DefaultTerminal, stop: &AtomicBool) -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            self.refresh();
            terminal.draw(|frame| draw::draw(frame, &self.view))?;

            if !event::poll(TICK)? {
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

            match self.view.on_key(key.code) {
                Some(Request::Quit) => break,
                Some(request) => self.execute(request),
                None => {}
            }
        }

        Ok(())
    }

    /// Takes over what the workers published and the replies that have arrived.
    fn refresh(&mut self) {
        let sample = Instant::now() >= self.sample_at;

        if sample {
            self.sample_at = Instant::now() + SAMPLE;
        }

        for (panel, device) in self.view.panels.iter_mut().zip(self.hub.devices()) {
            panel.update(device.status());

            if sample {
                panel.sample();
            }
        }

        self.collect_replies();
    }

    /// Moves answered requests from the pending list to the message line.
    ///
    /// Failures win over successes, so that an error is not hidden by a later success.
    fn collect_replies(&mut self) {
        let mut done = None;
        let mut failures = Vec::new();

        self.pending
            .retain(|(label, reply)| match reply.try_recv() {
                Ok(Ok(())) => {
                    done = Some(label.clone());
                    false
                }
                Ok(Err(error)) => {
                    failures.push(error.to_string());
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => {
                    failures.push(format!("{label}: device worker has stopped"));
                    false
                }
            });

        if !failures.is_empty() {
            self.view.message = Some((failures.join(" · "), true));
        } else if let Some(label) = done {
            self.show(label);
        } else if matches!(self.view.message, Some((_, false)))
            && Instant::now() >= self.success_until
        {
            self.view.message = None;
        }
    }

    /// Shows a success message for [`MESSAGE_TIME`].
    fn show(&mut self, text: String) {
        self.view.message = Some((text, false));
        self.success_until = Instant::now() + MESSAGE_TIME;
    }

    /// Queues a request to the worker of its device, or to all workers.
    fn execute(&mut self, request: Request) {
        match request {
            Request::Quit => {}
            Request::AllOff => {
                for device in self.hub.devices() {
                    self.pending
                        .push((format!("{}: output off", device.name), device.off()));
                }

                self.show("ALL OFF sent to every device".to_owned());
            }
            Request::SetVoltage(index, volts) => {
                self.queue(index, &format!("voltage set to {volts} V"), move |psu| {
                    psu.set_voltage(volts)
                });
            }
            Request::SetCurrent(index, amps) => {
                self.queue(index, &format!("current set to {amps} A"), move |psu| {
                    psu.set_current(amps)
                });
            }
            Request::Output(index, true) => {
                self.queue(index, "output ON", |psu| psu.set_output(true));
            }
            // Off goes the emergency way, which is tried even while the device is offline.
            Request::Output(index, false) => {
                let device = &self.hub.devices()[index];
                self.pending
                    .push((format!("{}: output off", device.name), device.off()));
            }
            Request::Clear(index) => {
                self.queue(
                    index,
                    "protection cleared, output off",
                    fnirsi_psu::Psu::clear_protection,
                );
            }
            Request::Recall(index, slot) => {
                self.queue(index, &format!("preset M{slot} loaded"), move |psu| {
                    let preset = psu.state()?.presets[usize::from(slot - 1)];
                    psu.set_setpoints(Some(preset.voltage), Some(preset.current))
                });
            }
        }
    }

    /// Queues `operation` to the device at `index` under the operator's policy.
    fn queue(
        &mut self,
        index: usize,
        what: &str,
        operation: impl FnOnce(
            &mut fnirsi_psu::Psu<crate::Link>,
        ) -> std::result::Result<(), fnirsi_psu::Error>
        + Send
        + 'static,
    ) {
        let device: &Device = &self.hub.devices()[index];
        let reply = device.request(device.policy, operation);
        self.pending
            .push((format!("{}: {what}", device.name), reply));
    }
}
