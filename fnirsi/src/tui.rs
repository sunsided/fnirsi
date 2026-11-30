//! Interactive terminal UI for one or several devices.
//!
//! Keys are turned into [`Request`]s by [`View::on_key`], which has no access to the
//! devices. [`Session::execute`] queues them to the device workers of the [`Hub`], so
//! the screen never waits on a device: a supply that stops answering does not freeze
//! the keyboard, the emergency stop least of all.
//!
//! When the selection takes every attached supply, a supply plugged in while the UI runs
//! gets its own tab. The ports are listed on a thread of their own, for the same reason.

mod digits;
mod draw;
mod view;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use fnirsi_psu::ControlPolicy;
use fnirsi_psu::serial::{self, PortInfo};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use self::view::{Panel, Request, View};
use crate::hub::{Device, Hub, Reply};
use crate::{Result, select};

/// How long to wait for a key before redrawing.
const TICK: Duration = Duration::from_millis(100);

/// How long a success message stays on screen. Errors stay until the next interaction.
const MESSAGE_TIME: Duration = Duration::from_secs(4);

/// Time between two samples of the history graphs.
const SAMPLE: Duration = Duration::from_millis(250);

/// How often the attached ports are listed to find new supplies.
const SCAN: Duration = Duration::from_secs(2);

/// Runs the UI until the operator quits or `stop` is set.
///
/// With `discover`, supplies attached later are added to the hub under the operator's
/// limits it holds. The terminal is restored on every way out, including a panic.
/// Leaving the UI does not switch any output.
///
/// # Errors
///
/// Fails if the terminal cannot be read from or drawn to.
pub fn run(
    hub: &Hub,
    endpoint: Option<String>,
    discover: Option<ControlPolicy>,
    stop: &AtomicBool,
) -> Result<()> {
    let panels = hub.devices().iter().map(|device| panel(device)).collect();
    let mut session = Session {
        hub,
        view: View::new(panels, endpoint),
        discover: discover.map(|limits| (scan(), limits)),
        pending: Vec::new(),
        sample_at: Instant::now(),
        success_until: Instant::now(),
    };
    let mut terminal = ratatui::init();
    let result = session.event_loop(&mut terminal, stop);
    ratatui::restore();

    result
}

/// Creates the panel of `device`.
fn panel(device: &Device) -> Panel {
    Panel::new(device.name.clone(), device.serial.clone(), device.policy)
}

/// Lists the attached ports every [`SCAN`] on a thread of its own.
///
/// The thread is not joined: it ends at its first send after the receiver is gone, and
/// the process may exit before that.
fn scan() -> Receiver<Vec<PortInfo>> {
    let (found, ports) = mpsc::channel();
    thread::spawn(move || {
        loop {
            // A failed listing is tried again at the next scan.
            if let Ok(list) = serial::list_ports()
                && found.send(list).is_err()
            {
                return;
            }

            thread::sleep(SCAN);
        }
    });

    ports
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
    /// Listings of the attached ports, and the operator's limits for a supply found in
    /// them. `None` if the selection is fixed.
    discover: Option<(Receiver<Vec<PortInfo>>, ControlPolicy)>,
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

        self.attach_new();
        self.add_panels();

        for (panel, device) in self.view.panels.iter_mut().zip(self.hub.devices()) {
            panel.update(device.status());

            if sample {
                panel.sample();
            }
        }

        self.collect_replies();
    }

    /// Adds the supplies of the latest port listing that the hub does not have yet.
    fn attach_new(&mut self) {
        let Some((listings, limits)) = &self.discover else {
            return;
        };
        let Some(ports) = listings.try_iter().last() else {
            return;
        };
        let devices = self.hub.devices();
        let known: Vec<&str> = devices
            .iter()
            .filter_map(|device| device.serial.as_deref())
            .collect();
        let mut added = Vec::new();

        for target in select::new_ports(&ports, &known) {
            let policy = target.policy(*limits);
            added.push(target.name.clone());
            self.hub.attach(target, policy);
        }

        if !added.is_empty() {
            self.show(format!("attached {}", added.join(", ")));
        }
    }

    /// Adds a panel for every device of the hub that has none yet. Devices are only ever
    /// appended, so panel and device positions stay aligned.
    fn add_panels(&mut self) {
        for device in &self.hub.devices()[self.view.panels.len()..] {
            self.view.panels.push(panel(device));
        }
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
        let device = &self.hub.devices()[index];
        let reply = device.request(device.policy, operation);
        self.pending
            .push((format!("{}: {what}", device.name), reply));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use fnirsi_psu::{ControlPolicy, Psu};

    use super::*;
    use crate::hub::{self, tests::hub};
    use crate::tui::view::tests::view;

    /// Builds a UI session over `hub` without a terminal.
    fn session(hub: &Hub) -> Session<'_> {
        Session {
            hub,
            view: view(hub.devices().len()),
            discover: None,
            pending: Vec::new(),
            sample_at: Instant::now(),
            success_until: Instant::now(),
        }
    }

    /// Waits until every queued request has answered and its outcome is shown.
    fn settle(session: &mut Session<'_>) {
        let deadline = Instant::now() + Duration::from_secs(10);

        while !session.pending.is_empty() {
            assert!(Instant::now() < deadline, "requests answer in time");
            std::thread::sleep(Duration::from_millis(10));
            session.collect_replies();
        }
    }

    /// Only Ctrl-C counts as an interrupt.
    #[test]
    fn only_ctrl_c_interrupts() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);

        assert!(is_interrupt(key(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert!(!is_interrupt(key(KeyCode::Char('c'), KeyModifiers::NONE)));
        assert!(!is_interrupt(key(
            KeyCode::Char('d'),
            KeyModifiers::CONTROL
        )));
    }

    /// Switching one output off goes out and reports success with the device name.
    #[test]
    fn output_off_is_queued_and_reported() {
        let hub = hub();
        let mut session = session(&hub);
        session.execute(Request::Output(0, false));

        assert_eq!(session.pending.len(), 1);
        settle(&mut session);
        assert_eq!(
            session.view.message,
            Some(("a: output off".to_owned(), false))
        );
    }

    /// Recalling preset M1 loads the voltage and current of preset 1.
    #[test]
    fn recall_loads_the_chosen_preset() {
        let hub = hub();
        let mut session = session(&hub);
        session.execute(Request::Recall(0, 1));
        settle(&mut session);
        let state = hub::wait(&hub.devices()[0].request(ControlPolicy::default(), Psu::state))
            .expect("state is read");

        assert!(
            (state.set_voltage - 3.3).abs() < 0.01,
            "{}",
            state.set_voltage
        );
        assert!(
            (state.set_current - 1.0).abs() < 0.001,
            "{}",
            state.set_current
        );
    }

    /// A failed request shows its error and wins over a success; a stopped worker counts
    /// as a failure.
    #[test]
    fn failures_win_over_successes() {
        let hub = hub();
        let mut session = session(&hub);
        let (failed, failure) = mpsc::channel();
        let (succeeded, success) = mpsc::channel();
        let (_, stopped) = mpsc::channel::<Result<()>>();
        failed
            .send(Err("a: refused".into()))
            .expect("receiver alive");
        succeeded.send(Ok(())).expect("receiver alive");
        session.pending = vec![
            ("a: x".to_owned(), failure),
            ("a: y".to_owned(), success),
            ("b: z".to_owned(), stopped),
        ];
        session.collect_replies();

        let (text, error) = session.view.message.clone().expect("a message shows");
        assert!(error);
        assert!(text.contains("a: refused"), "{text}");
        assert!(text.contains("b: z: device worker has stopped"), "{text}");
    }

    /// A success message stays until [`MESSAGE_TIME`] has passed, and then goes away.
    #[test]
    fn success_message_stays_for_its_time_only() {
        let hub = hub();
        let mut session = session(&hub);
        let shown = Instant::now();
        session.show("done".to_owned());
        session.collect_replies();

        assert_eq!(session.view.message, Some(("done".to_owned(), false)));
        assert!(session.success_until >= shown + MESSAGE_TIME);

        session.success_until = Instant::now();
        session.collect_replies();
        assert_eq!(session.view.message, None);
    }

    /// The history takes one sample per [`SAMPLE`] period, however often the screen
    /// refreshes.
    #[test]
    fn history_samples_once_per_period() {
        let hub = hub();
        let mut session = session(&hub);
        session.refresh();
        session.refresh();

        assert_eq!(session.view.panels[0].voltage_history.len(), 1);
    }

    /// A device attached to the hub while the UI runs gets a panel at the next refresh.
    #[test]
    fn refresh_adds_a_panel_for_an_attached_device() {
        let hub = hub();
        let mut session = session(&hub);
        let bench = crate::bench::Bench::parse("devices:\n  - name: c\n    serial: \"sim:c\"\n")
            .expect("valid bench");
        let target = select::from_bench(&bench, None, &[])
            .expect("resolves")
            .remove(0);
        hub.attach(target, ControlPolicy::default());
        session.refresh();

        assert_eq!(session.view.panels.len(), 3);
        assert_eq!(session.view.panels[2].name, "c");
    }

    /// A refresh takes over what the workers published.
    #[test]
    fn refresh_takes_over_the_published_status() {
        let hub = hub();
        let mut session = session(&hub);
        session.view.panels[0].status = crate::hub::Status::default();
        session.refresh();

        assert!(session.view.panels[0].is_online());
    }
}
