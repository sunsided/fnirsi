//! Integration tests of the device API against the simulated power supply.

mod connect;
mod emergency;
mod fixtures;
mod policy;
mod policy_properties;
mod write_properties;
mod writes;

use std::time::Duration;

use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Config, ControlPolicy, Psu, Timing};

/// Returns a configuration without settle delays and with a short reply timeout.
fn fast(policy: ControlPolicy) -> Config {
    Config {
        policy,
        timing: Timing {
            session_settle: Duration::ZERO,
            set_settle: Duration::ZERO,
            response_timeout: Duration::from_millis(50),
            release_wait: Duration::ZERO,
        },
    }
}

/// Connects to `simulator` without restrictions and without delays.
fn connect(simulator: &mut Simulator) -> Psu<&mut Simulator> {
    Psu::connect(simulator, fast(ControlPolicy::UNRESTRICTED)).expect("simulator connects")
}

/// Asserts that two floats are equal within the device's display resolution.
#[track_caller]
fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.001,
        "expected {expected}, got {actual}"
    );
}
