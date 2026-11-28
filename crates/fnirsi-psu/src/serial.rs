//! Serial port transport and discovery of candidate ports.

use std::io::{self, Read, Write};
use std::time::Duration;

use serialport::{SerialPort, SerialPortType};

use crate::transport::{Transport, TransportError};

/// USB vendor id of the Artery AT32 virtual COM port these supplies enumerate as.
pub const USB_VID: u16 = 0x2E3C;

/// USB product id of the Artery AT32 virtual COM port.
pub const USB_PID: u16 = 0x5740;

/// Baud rate the devices are documented with. A CDC-ACM device most likely ignores it.
const BAUD: u32 = 115_200;

/// How long one [`Transport::read`] waits for data.
const READ_TIMEOUT: Duration = Duration::from_millis(50);

/// A serial port that looks like a supported power supply.
///
/// The USB ids belong to the microcontroller's generic CDC stack, so a match is a
/// candidate only. The model register tells what the device really is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortInfo {
    /// System name of the port, for example `/dev/ttyACM0` or `COM3`.
    pub name: String,
    /// USB serial number, if the device reports one.
    pub serial_number: Option<String>,
}

/// Lists the serial ports whose USB ids match the supported power supplies.
///
/// # Errors
///
/// Returns [`TransportError`] if the system's ports cannot be enumerated.
pub fn list_ports() -> Result<Vec<PortInfo>, TransportError> {
    let ports = serialport::available_ports().map_err(io::Error::from)?;

    Ok(ports
        .into_iter()
        .filter_map(|port| match port.port_type {
            SerialPortType::UsbPort(usb) if usb.vid == USB_VID && usb.pid == USB_PID => {
                Some(PortInfo {
                    name: port.port_name,
                    serial_number: usb.serial_number,
                })
            }
            _ => None,
        })
        .collect())
}

/// A [`Transport`] over a serial port.
pub struct SerialTransport {
    /// The open port.
    port: Box<dyn SerialPort>,
}

impl SerialTransport {
    /// Opens `path` at 115200 baud, 8N1, without flow control, and asserts DTR and RTS.
    ///
    /// Opening the port sends nothing to the device.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] if the port cannot be opened or configured, for example
    /// because it does not exist, is in use, or the user lacks permission.
    pub fn open(path: &str) -> Result<Self, TransportError> {
        let mut port = serialport::new(path, BAUD)
            .timeout(READ_TIMEOUT)
            .open()
            .map_err(io::Error::from)?;
        port.write_data_terminal_ready(true)
            .map_err(io::Error::from)?;
        port.write_request_to_send(true).map_err(io::Error::from)?;

        Ok(Self { port })
    }
}

impl Transport for SerialTransport {
    fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.port.write_all(data).map_err(classify)?;
        self.port.flush().map_err(classify)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        match self.port.read(buf) {
            Ok(read) => Ok(read),
            // A signal such as Ctrl-C interrupts the read; the caller checks its stop flag.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            Err(error) => Err(classify(error)),
        }
    }
}

/// Maps the I/O errors an unplugged device produces to [`TransportError::Disconnected`].
fn classify(error: io::Error) -> TransportError {
    match error.kind() {
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected | io::ErrorKind::NotFound => {
            TransportError::Disconnected
        }
        _ => TransportError::Io(error),
    }
}
