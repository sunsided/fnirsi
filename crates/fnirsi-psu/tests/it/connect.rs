//! Connecting, identifying, and surviving a messy byte stream.

use std::time::Duration;

use fnirsi_psu::protocol::Register;
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{ControlPolicy, Error, Event, Model, Psu};

use crate::{assert_close, connect, fast};

/// Identity and capabilities come from the device, capped by the product rating.
#[test]
fn identifies_device_and_caps_limits() {
    let mut simulator = Simulator::default();
    let psu = connect(&mut simulator);

    assert_eq!(psu.info().model, Model::Ips3608);
    assert_eq!(psu.info().hardware, "V1.1");
    assert_eq!(psu.info().firmware, "V1.3");
    assert_close(psu.capabilities().max_voltage, 36.0);
    // The simulator reports 8.2 A; the rating of 8 A wins.
    assert_close(psu.capabilities().max_current, 8.0);
    assert_eq!(psu.capabilities().max_power, Some(285.0));
    assert!(psu.capabilities().writable);
}

/// Dropping the connection closes the session, which unlocks the front panel.
#[test]
fn drop_closes_session() {
    let mut simulator = Simulator::default();
    let psu = connect(&mut simulator);
    drop(psu);

    assert!(!simulator.session_open());
}

/// An explicit close does the same and leaves the output alone.
#[test]
fn close_closes_session_and_keeps_output() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.set_output(true).expect("output switches on");
    psu.close().expect("close frame is written");
    drop(psu);

    assert!(!simulator.session_open());
    assert!(simulator.snapshot().output);
}

/// Telemetry that arrives in front of a reply does not confuse the request.
#[test]
fn matches_replies_behind_telemetry() {
    let mut simulator = Simulator::default();
    simulator.faults.telemetry_before_reply = true;
    let mut psu = connect(&mut simulator);
    let state = psu.state().expect("state is read");
    let events = psu.poll(Duration::ZERO).expect("poll succeeds");

    assert_close(state.set_voltage, 5.0);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Telemetry(_)))
    );
}

/// Replies delivered one byte per read are reassembled.
#[test]
fn reassembles_fragmented_replies() {
    let mut simulator = Simulator::default();
    simulator.faults.max_read = 1;
    let mut psu = Psu::connect(
        &mut simulator,
        crate::Config {
            timing: fnirsi_psu::Timing {
                response_timeout: Duration::from_secs(2),
                ..fast(ControlPolicy::UNRESTRICTED).timing
            },
            ..fast(ControlPolicy::UNRESTRICTED)
        },
    )
    .expect("simulator connects");

    assert_close(psu.state().expect("state is read").set_current, 1.0);
}

/// Line noise is reported as a warning and skipped.
#[test]
fn skips_line_noise() {
    let mut simulator = Simulator::default();
    simulator.inject(&[0x00, 0x55, 0xAA]);
    let mut psu = connect(&mut simulator);
    let events = psu.poll(Duration::ZERO).expect("poll succeeds");

    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Warning(_)))
    );
}

/// Pushed telemetry updates the cached state and is handed out as events.
#[test]
fn collects_pushed_telemetry() {
    let mut simulator = Simulator::default().with_telemetry(Duration::from_millis(5));
    let mut psu = connect(&mut simulator);
    let events = psu.poll(Duration::from_millis(40)).expect("poll succeeds");

    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Telemetry(_)))
    );
    assert_close(psu.cached().input_voltage, 40.0);
}

/// A silent device is a timeout on the first identity register.
#[test]
fn silent_device_times_out() {
    let mut simulator = Simulator::default();
    simulator.faults.silent = true;
    let result = Psu::connect(&mut simulator, fast(ControlPolicy::UNRESTRICTED)).map(drop);

    assert!(matches!(result, Err(Error::Timeout { register: 0xDE })));
    assert!(!simulator.session_open(), "session closed after failure");
}

/// An unknown model can be read and switched off, and nothing else.
#[test]
fn unknown_model_is_read_only() {
    let mut simulator = Simulator::new("IPS9999");
    let mut psu = connect(&mut simulator);

    assert_eq!(psu.info().model, Model::Unknown("IPS9999".to_owned()));
    assert!(!psu.capabilities().writable);
    assert!(matches!(psu.set_voltage(1.0), Err(Error::ReadOnly)));
    assert!(matches!(psu.set_output(true), Err(Error::ReadOnly)));
    psu.set_output(false).expect("off is always allowed");
    drop(psu);

    assert_eq!(simulator.writes().len(), 1);
}

/// Echoed host frames are not taken as replies, even for the register that was asked for.
#[test]
fn ignores_echoed_requests() {
    let mut simulator = Simulator::default();
    simulator.faults.echo_requests = true;
    let mut psu = connect(&mut simulator);

    assert_eq!(psu.info().model, Model::Ips3608);
    assert_close(psu.state().expect("state is read").set_voltage, 5.0);
}

/// A state read without a change in protection raises no protection event.
#[test]
fn unchanged_protection_raises_no_event() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.state().expect("state is read");
    let events = psu.poll(Duration::ZERO).expect("poll succeeds");

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Protection(_))),
        "{events:?}"
    );
}

/// Events queue up until they are polled; none is lost below the queue limit.
#[test]
fn keeps_every_event_until_polled() {
    let mut simulator = Simulator::default();
    simulator.faults.telemetry_before_reply = true;
    let mut psu = connect(&mut simulator);
    psu.state().expect("state is read");
    psu.state().expect("state is read");
    let telemetry = psu
        .poll(Duration::ZERO)
        .expect("poll succeeds")
        .into_iter()
        .filter(|event| matches!(event, Event::Telemetry(_)))
        .count();

    assert!(telemetry >= 2, "{telemetry} telemetry events");
}

/// A telemetry read returns the measurements the device reports.
#[test]
fn reads_telemetry() {
    let mut simulator = Simulator::default();
    let payload: Vec<u8> = [12.0f32, 0.5, 6.0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    simulator.poke(Register::Measurements, &payload);
    let measurements = connect(&mut simulator)
        .telemetry()
        .expect("telemetry is read");

    assert_close(measurements.voltage, 12.0);
    assert_close(measurements.current, 0.5);
    assert_close(measurements.power, 6.0);
}

/// After an explicit close the device answers nothing more.
#[test]
fn close_ends_the_session_at_once() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.close().expect("close frame is written");

    assert!(matches!(psu.state(), Err(Error::Timeout { .. })));
}
