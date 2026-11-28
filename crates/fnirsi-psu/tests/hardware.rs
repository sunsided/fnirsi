//! Opt-in test against a real power supply.
//!
//! It is ignored by default, so that no test run switches or reprograms attached
//! hardware by accident. Run it with nothing connected to the output terminals:
//!
//! ```text
//! FNIRSI_PORT=/dev/ttyACM0 cargo test -p fnirsi-psu --test hardware -- --ignored
//! ```
//!
//! The test never switches the output on, and writes the original setpoints back.

use fnirsi_psu::serial::SerialTransport;
use fnirsi_psu::{Config, ControlPolicy, Error, Psu};

/// Voltage setpoint written during the test, in volts.
const TEST_VOLTAGE: f32 = 3.3;

/// Current setpoint written during the test, in amperes.
const TEST_CURRENT: f32 = 0.05;

/// Connects to the port named by `FNIRSI_PORT`. The policy forbids switching on.
fn connect() -> Psu<SerialTransport> {
    let port = std::env::var("FNIRSI_PORT").expect("set FNIRSI_PORT to the serial port");
    let transport = SerialTransport::open(&port).expect("port opens");
    let config = Config {
        policy: ControlPolicy {
            allow_output_on: false,
            ..ControlPolicy::UNRESTRICTED
        },
        ..Config::default()
    };

    Psu::connect(transport, config).expect("device answers")
}

/// Writes small setpoints and returns what the device reports afterwards.
fn write_test_setpoints(psu: &mut Psu<SerialTransport>) -> Result<(f32, f32), Error> {
    psu.set_setpoints(Some(TEST_VOLTAGE), Some(TEST_CURRENT))?;
    let state = psu.state()?;

    Ok((state.set_voltage, state.set_current))
}

/// The device identifies itself, takes setpoints over, and gets its old ones back.
#[test]
#[ignore = "requires a power supply on FNIRSI_PORT"]
fn identifies_and_round_trips_setpoints() {
    let mut psu = connect();
    let before = psu.state().expect("state is read");
    println!("{:?}\n{:?}\n{before:?}", psu.info(), psu.capabilities());

    assert!(psu.capabilities().writable, "model is recognised");
    assert!(psu.capabilities().max_voltage > 0.0);

    if before.output {
        println!("output is on; leaving the setpoints alone");
        return;
    }

    let written = write_test_setpoints(&mut psu);
    // Restore before asserting, so that a failure does not leave the test values behind.
    psu.set_setpoints(Some(before.set_voltage), Some(before.set_current))
        .expect("original setpoints are restored");
    let (voltage, current) = written.expect("setpoints are accepted");

    assert!((voltage - TEST_VOLTAGE).abs() < 0.011);
    assert!((current - TEST_CURRENT).abs() < 0.0011);
    assert!(matches!(
        psu.set_output(true),
        Err(Error::OutputOnForbidden)
    ));
}
