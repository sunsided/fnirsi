//! Device API for FNIRSI IPS3608 and DPS-150 programmable power supplies.
//!
//! The crate turns the register protocol of [`fnirsi_protocol`] into power supply
//! operations. [`Psu`] connects over any [`Transport`], reads identity and state, and
//! performs writes that are checked against a [`ControlPolicy`] first and confirmed by
//! read-back afterwards.
//!
//! ```mermaid
//! flowchart BT
//!     protocol[fnirsi-protocol: frames, registers] --> session[session: timing, reply matching]
//!     session --> psu[Psu: operations, read-back]
//!     policy[policy: validate] --> psu
//!     transport[Transport: serial port or simulator] --> session
//! ```
//!
//! # Examples
//!
//! ```
//! use fnirsi_psu::sim::Simulator;
//! use fnirsi_psu::{Config, Psu};
//!
//! let mut psu = Psu::connect(Simulator::default(), Config::default())?;
//! assert_eq!(psu.info().model.name(), "IPS3608");
//!
//! psu.set_setpoints(Some(3.3), Some(0.2))?;
//! psu.set_output(true)?;
//! assert!(psu.state()?.output);
//!
//! psu.set_output(false)?;
//! # Ok::<(), fnirsi_psu::Error>(())
//! ```
//!
//! With real hardware, pass [`serial::SerialTransport::open`]'s result instead of the
//! simulator.
//!
//! # Safety model
//!
//! - There is no raw register write.
//! - Switching the output off is never refused. [`emergency::all_off`] does it for several
//!   devices without waiting on any one of them.
//! - An unrecognised model is read only.
//! - Connecting and disconnecting never change the output state.
#![forbid(unsafe_code)]

pub mod capabilities;
pub mod emergency;
pub mod error;
pub mod model;
pub mod policy;
pub mod psu;
#[cfg(feature = "serial")]
pub mod serial;
mod session;
pub mod sim;
pub mod state;
pub mod transport;

pub use capabilities::Capabilities;
pub use error::{Error, Parameter, ProtocolError};
pub use fnirsi_protocol as protocol;
pub use fnirsi_protocol::{
    Measurements, Mode, Preset, ProtectionLimits, ProtectionState, Snapshot,
};
pub use model::Model;
pub use policy::{Action, ControlPolicy};
pub use psu::{Config, ProtectionUpdate, Psu};
pub use session::Timing;
pub use state::{DeviceInfo, Event};
pub use transport::{Transport, TransportError};

/// Compiles the examples of the crate's README as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
