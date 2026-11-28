//! The byte pipe between the host and a power supply.

use std::io;

/// A failure of the byte pipe itself, below the protocol.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    /// The device went away, for example because the USB cable was pulled.
    #[error("device disconnected")]
    Disconnected,
    /// Any other I/O failure, including a port that could not be opened.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A bidirectional byte pipe to one power supply.
///
/// The serial port implements it, and so do the fakes used in tests.
pub trait Transport {
    /// Writes all of `data`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] if the bytes could not be written.
    fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError>;

    /// Reads available bytes into `buf` and returns how many were read.
    ///
    /// Waits a short, implementation-defined time for data. Returns `Ok(0)` if none
    /// arrived; that is not an error.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] if the pipe failed.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError>;
}

impl<T: Transport + ?Sized> Transport for &mut T {
    fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError> {
        (**self).write_all(data)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        (**self).read(buf)
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError> {
        (**self).write_all(data)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        (**self).read(buf)
    }
}
