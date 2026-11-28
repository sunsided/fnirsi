//! Diagnostic capture of the raw frame exchange.
//!
//! The capture opens a session, reads every identity and state register once, listens to
//! the pushed telemetry and closes the session. It never writes a register.

use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fnirsi_psu::protocol::{Decoder, Direction, Frame, MAX_FRAME, Register, encode};
use fnirsi_psu::transport::Transport;

use crate::cli::SniffArgs;
use crate::{Link, Result};

/// Pause after the session frames. The DPS-150 drops requests sent sooner.
const SESSION_SETTLE: Duration = Duration::from_millis(500);

/// Time given to the device to answer one read request.
const QUERY_WINDOW: Duration = Duration::from_millis(150);

/// Registers read once at the start of a capture, identity first.
const QUERIES: &[Register] = &[
    Register::Model,
    Register::HardwareVersion,
    Register::FirmwareVersion,
    Register::Address,
    Register::Snapshot,
    Register::Output,
    Register::ProtectionState,
    Register::Mode,
    Register::Brightness,
    Register::Volume,
    Register::Metering,
    Register::MaxVoltage,
    Register::MaxCurrent,
];

/// Runs a capture on `transport` until done or until `stop` is set.
///
/// The session is closed on every path out, so the front panel is never left locked.
///
/// # Errors
///
/// Fails if the record file cannot be written or the transport breaks.
pub fn run(transport: Link, args: &SniffArgs, stop: &AtomicBool) -> Result<()> {
    let record = args.record.as_ref().map(File::create).transpose()?;
    let mut capture = Capture {
        transport,
        started: Instant::now(),
        rx: Decoder::new(),
        record,
        stop,
    };
    let result = capture.exchange(Duration::try_from_secs_f32(args.duration)?);
    let closed = capture.session(false);

    result.and(closed)
}

/// One running capture: the port, the clock and the log state.
struct Capture<'a> {
    /// The open transport.
    transport: Link,
    /// Start of the capture; log timestamps count from here.
    started: Instant,
    /// Decoder for received bytes. Keeps partial frames between reads.
    rx: Decoder,
    /// File receiving the raw received bytes, if recording.
    record: Option<File>,
    /// Set by Ctrl-C to end the capture early.
    stop: &'a AtomicBool,
}

impl Capture<'_> {
    /// Opens the session, runs the queries and listens for `duration`.
    fn exchange(&mut self, duration: Duration) -> Result<()> {
        self.session(true)?;

        for &register in QUERIES {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(());
            }

            let mut request = [0u8; MAX_FRAME];
            let len = encode::get(register, &mut request)?;
            self.send(&request[..len])?;
            self.listen(QUERY_WINDOW)?;
        }

        self.listen(duration)
    }

    /// Sends the session open or close frame and waits for the device to settle.
    fn session(&mut self, open: bool) -> Result<()> {
        let mut request = [0u8; MAX_FRAME];
        let len = encode::session(open, &mut request)?;
        self.send(&request[..len])?;

        self.listen(SESSION_SETTLE)
    }

    /// Logs and writes one encoded request.
    fn send(&mut self, request: &[u8]) -> Result<()> {
        let elapsed = self.started.elapsed();
        let mut lines = Vec::new();
        Decoder::new().push(request, |frame| lines.push(event_line(elapsed, frame)));
        // Write before logging: a failing stdout must not keep the close frame from going out.
        self.transport.write_all(request)?;

        print_lines(&lines)
    }

    /// Reads and logs received frames for `window`, or until stopped.
    fn listen(&mut self, window: Duration) -> Result<()> {
        let deadline = Instant::now() + window;
        let mut buf = [0u8; 512];

        while Instant::now() < deadline && !self.stop.load(Ordering::Relaxed) {
            let read = self.transport.read(&mut buf)?;
            let elapsed = self.started.elapsed();
            let mut lines = Vec::new();

            if let Some(file) = &mut self.record {
                file.write_all(&buf[..read])?;
            }

            self.rx
                .push(&buf[..read], |frame| lines.push(event_line(elapsed, frame)));
            print_lines(&lines)?;
        }

        Ok(())
    }
}

/// Writes log lines to stdout.
fn print_lines(lines: &[String]) -> Result<()> {
    let mut stdout = std::io::stdout().lock();

    for line in lines {
        writeln!(stdout, "{line}")?;
    }

    Ok(())
}

/// Formats one decoded frame or decode problem with its timestamp.
fn event_line<E: std::fmt::Display>(
    elapsed: Duration,
    event: std::result::Result<Frame<'_>, E>,
) -> String {
    let seconds = elapsed.as_secs_f32();

    match event {
        Ok(frame) => format!("[{seconds:8.3}] {}", describe(&frame)),
        Err(error) => format!("[{seconds:8.3}] !! {error}"),
    }
}

/// Formats a frame as direction, command, register, hex payload and a decoded guess.
fn describe(frame: &Frame<'_>) -> String {
    let direction = match frame.direction {
        Direction::HostToDevice => "TX",
        Direction::DeviceToHost => "RX",
    };
    let register = Register::try_from(frame.register)
        .map_or_else(|_| "?".to_owned(), |register| register.name().to_owned());
    let hex: Vec<String> = frame
        .payload
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();

    format!(
        "{direction} {:?} {:#04X} {register} len={} [{}]{}",
        frame.command,
        frame.register,
        frame.payload.len(),
        hex.join(" "),
        interpret(frame.payload)
    )
}

/// Guesses a readable form of a payload: text, or little-endian floats.
fn interpret(payload: &[u8]) -> String {
    let printable = payload.len() > 1 && payload.iter().all(|byte| (0x20..0x7F).contains(byte));

    if printable {
        return format!(" \"{}\"", String::from_utf8_lossy(payload));
    }

    let (chunks, rest) = payload.as_chunks::<4>();

    if chunks.is_empty() || !rest.is_empty() || chunks.len() > 3 {
        return String::new();
    }

    let floats: Vec<String> = chunks
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk).to_string())
        .collect();

    format!(" = {}", floats.join(", "))
}
