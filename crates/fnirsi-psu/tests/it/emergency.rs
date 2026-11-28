//! Switching several outputs off at once.

use fnirsi_psu::emergency::all_off;
use fnirsi_psu::protocol::Register;
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{ControlPolicy, Error};

use crate::fast;

/// Returns a simulator whose output is on.
fn running() -> Simulator {
    let mut simulator = Simulator::default();
    simulator.poke(Register::Output, &[1]);

    simulator
}

/// Every device is switched off and its session closed again.
#[test]
fn switches_all_devices_off() {
    let mut devices = [running(), running(), Simulator::default()];
    let results = all_off(devices.iter_mut(), fast(ControlPolicy::default()).timing);

    assert!(results.iter().all(Result::is_ok));

    for device in &devices {
        assert!(!device.snapshot().output);
        assert!(!device.session_open());
    }
}

/// A device that does not answer is reported, and the others are still switched off.
#[test]
fn silent_device_does_not_block_the_others() {
    let mut silent = running();
    silent.faults.silent = true;
    let mut devices = [silent, running()];
    let results = all_off(devices.iter_mut(), fast(ControlPolicy::default()).timing);

    assert!(matches!(results[0], Err(Error::Timeout { .. })));
    assert!(results[1].is_ok());
    // The silent device still took the write; it only failed to confirm it.
    assert!(!devices[0].snapshot().output);
    assert!(!devices[1].snapshot().output);
}

/// A device that ignores the write is reported as still on.
#[test]
fn reports_device_that_stays_on() {
    let mut stuck = running();
    stuck.faults.drop_writes = true;
    let results = all_off([&mut stuck], fast(ControlPolicy::default()).timing);

    assert!(matches!(results[0], Err(Error::ReadbackMismatch { .. })));
}

/// An unknown model is switched off too: nothing is read before the write.
#[test]
fn switches_unknown_model_off() {
    let mut unknown = Simulator::new("IPS9999");
    unknown.poke(Register::Output, &[1]);
    let results = all_off([&mut unknown], fast(ControlPolicy::default()).timing);

    assert!(results[0].is_ok());
    assert!(!unknown.snapshot().output);
}
