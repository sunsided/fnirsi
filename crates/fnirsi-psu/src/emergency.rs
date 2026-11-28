//! Switching off several outputs at once, without waiting on any single device.

use std::thread;

use fnirsi_protocol::{Register, Snapshot};

use crate::error::{Error, Parameter, ProtocolError};
use crate::session::{Session, Timing};
use crate::transport::Transport;

/// Switches off the output of every device behind `transports`.
///
/// The off frame goes to all devices before any of them is waited on, so a device that
/// does not answer cannot delay the others. Nothing is read first: the model is not
/// checked and no policy applies, because switching off is always allowed.
///
/// ```mermaid
/// flowchart LR
///     open[open all sessions, send off] --> settle[wait session settle]
///     settle --> off[send off to all again]
///     off --> wait[wait write settle]
///     wait --> verify[read back each, close sessions]
/// ```
///
/// The first off frame follows the session open directly and may be dropped by a device
/// that is still settling; the second one is the one that counts.
///
/// Returns one result per transport, in order. `Ok` means the device confirmed that its
/// output is off. The sessions are closed again, which unlocks the front panels.
pub fn all_off<T: Transport>(
    transports: impl IntoIterator<Item = T>,
    timing: Timing,
) -> Vec<Result<(), Error>> {
    let sessions: Vec<_> = transports
        .into_iter()
        .map(|transport| Session::begin(transport, timing).and_then(fire_off))
        .collect();
    thread::sleep(timing.session_settle);

    let sessions: Vec<_> = sessions
        .into_iter()
        .map(|session| session.and_then(fire_off))
        .collect();
    thread::sleep(timing.set_settle);

    sessions
        .into_iter()
        .map(|session| session.and_then(confirm_off))
        .collect()
}

/// Sends the output-off write on `session` and hands the session back.
fn fire_off<T: Transport>(mut session: Session<T>) -> Result<Session<T>, Error> {
    session.fire_u8(Register::Output.into(), 0)?;

    Ok(session)
}

/// Reads the snapshot and checks that the output is off. Closes the session on return.
fn confirm_off<T: Transport>(mut session: Session<T>) -> Result<(), Error> {
    let register = u8::from(Register::Snapshot);
    let payload = session.request(register)?;
    let snapshot =
        Snapshot::parse(&payload).map_err(|source| ProtocolError::Payload { register, source })?;

    if snapshot.output {
        return Err(Error::ReadbackMismatch {
            parameter: Parameter::Output,
            expected: 0.0,
            actual: 1.0,
        });
    }

    Ok(())
}
