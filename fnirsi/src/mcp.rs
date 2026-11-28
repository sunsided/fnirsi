//! Model Context Protocol server on stdio.
//!
//! The server exposes a small set of power supply operations to an MCP client. There is
//! no raw register access. Every write goes through the policy fixed when the server
//! starts, exactly as on the command line.
//!
//! The device is shared behind a mutex and used from blocking tasks, so tool calls are
//! strictly serialised and the port has one owner.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fnirsi_psu::{ProtectionLimits, Psu};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Link, output};

/// How often the server checks whether it was asked to stop.
const STOP_POLL: Duration = Duration::from_millis(100);

/// Most samples one `psu_watch` call returns.
const WATCH_MAX_SAMPLES: u8 = 50;

/// Bounds of the `psu_watch` sampling interval in milliseconds.
const WATCH_INTERVAL_MS: (u32, u32) = (100, 2000);

/// Serves MCP on stdio until the client disconnects or `stop` is set.
///
/// The session with the device is closed before returning, which unlocks its front
/// panel. The output state is left as it is.
///
/// # Errors
///
/// Fails if the runtime cannot start, the MCP handshake fails, or the session cannot be
/// closed.
pub fn run(psu: Psu<Link>, stop: &AtomicBool) -> crate::Result<()> {
    let psu = Arc::new(Mutex::new(psu));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let served = runtime.block_on(serve(Server::new(Arc::clone(&psu)), stop));
    let closed = lock(&psu).close();
    // A pending read of stdin would otherwise keep the runtime from shutting down.
    runtime.shutdown_background();

    served?;
    closed?;

    Ok(())
}

/// Runs the MCP service and ends it when `stop` is set, even during the handshake.
async fn serve(server: Server, stop: &AtomicBool) -> crate::Result<()> {
    tokio::select! {
        outcome = serve_until_closed(server) => outcome,
        () = stopped(stop) => Ok(()),
    }
}

/// Performs the MCP handshake and serves until the client closes the connection.
async fn serve_until_closed(server: Server) -> crate::Result<()> {
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;

    Ok(())
}

/// Completes once `stop` is set.
async fn stopped(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        tokio::time::sleep(STOP_POLL).await;
    }
}

/// Locks the device. A poisoned lock is taken over: the device state lives in the
/// hardware and every operation re-reads it.
fn lock(psu: &Mutex<Psu<Link>>) -> MutexGuard<'_, Psu<Link>> {
    psu.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Arguments of `psu_set_voltage`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct VoltageArgs {
    /// Voltage setpoint in volts.
    volts: f32,
}

/// Arguments of `psu_set_current`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CurrentArgs {
    /// Current setpoint (current limit) in amperes.
    amps: f32,
}

/// Arguments of `psu_set_output`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct OutputArgs {
    /// `true` switches the output on, `false` switches it off.
    on: bool,
}

/// Arguments of `psu_set_protection`. Thresholds left out stay as they are.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProtectionArgs {
    /// Over-voltage threshold in volts.
    ovp_v: Option<f32>,
    /// Over-current threshold in amperes.
    ocp_a: Option<f32>,
    /// Over-power threshold in watts.
    opp_w: Option<f32>,
    /// Over-temperature threshold in degrees Celsius.
    otp_c: Option<f32>,
    /// Input under-voltage threshold in volts.
    lvp_v: Option<f32>,
}

/// Arguments of `psu_watch`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct WatchArgs {
    /// Number of samples to take, 1 to 50. Defaults to 5.
    samples: Option<u8>,
    /// Milliseconds between samples, 100 to 2000. Defaults to 500.
    interval_ms: Option<u32>,
}

/// The MCP server: the shared device. Its tools are the `#[tool]` methods below.
#[derive(Clone)]
struct Server {
    /// The connected power supply. Locked for the duration of one tool call.
    psu: Arc<Mutex<Psu<Link>>>,
}

impl Server {
    /// Creates the server around a connected device.
    const fn new(psu: Arc<Mutex<Psu<Link>>>) -> Self {
        Self { psu }
    }

    /// Runs `operation` on the device in a blocking task and renders its JSON result.
    ///
    /// An error becomes the tool's error text, so the client sees why a request was
    /// refused.
    async fn with_psu(
        &self,
        operation: impl FnOnce(&mut Psu<Link>) -> Result<Value, fnirsi_psu::Error> + Send + 'static,
    ) -> Result<String, String> {
        let psu = Arc::clone(&self.psu);
        let outcome = tokio::task::spawn_blocking(move || operation(&mut lock(&psu))).await;

        match outcome {
            Ok(Ok(value)) => Ok(value.to_string()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("device task failed: {error}")),
        }
    }
}

/// Reads the state and renders it as the status object.
fn status(psu: &mut Psu<Link>) -> Result<Value, fnirsi_psu::Error> {
    let state = psu.state()?;

    Ok(output::status_json(psu.info(), &state))
}

/// Takes `samples` measurements `interval` apart.
fn watch(psu: &mut Psu<Link>, samples: u8, interval: Duration) -> Result<Value, fnirsi_psu::Error> {
    let mut taken = Vec::with_capacity(usize::from(samples));

    for index in 0..samples {
        if index > 0 {
            psu.poll(interval)?;
        }

        taken.push(output::telemetry_json(&psu.telemetry()?));
    }

    Ok(json!({ "samples": taken }))
}

#[tool_router]
impl Server {
    /// Reports identity, device limits and the policy limits of this server.
    #[tool(
        description = "Get the power supply's model, versions, device limits, and the safety policy limits this server enforces."
    )]
    async fn psu_get_info(&self) -> Result<String, String> {
        self.with_psu(|psu| {
            Ok(output::info_json(
                psu.info(),
                psu.capabilities(),
                psu.policy(),
            ))
        })
        .await
    }

    /// Reports the complete device state.
    #[tool(
        description = "Get setpoints, measured voltage/current/power, output state, CC/CV mode, and protection state."
    )]
    async fn psu_get_state(&self) -> Result<String, String> {
        self.with_psu(status).await
    }

    /// Sets the voltage setpoint.
    #[tool(
        description = "Set the voltage setpoint in volts. Refused above the policy limit. Does not switch the output."
    )]
    async fn psu_set_voltage(
        &self,
        Parameters(args): Parameters<VoltageArgs>,
    ) -> Result<String, String> {
        self.with_psu(move |psu| {
            psu.set_voltage(args.volts)?;
            status(psu)
        })
        .await
    }

    /// Sets the current setpoint.
    #[tool(
        description = "Set the current limit in amperes. Refused above the policy limit. Does not switch the output."
    )]
    async fn psu_set_current(
        &self,
        Parameters(args): Parameters<CurrentArgs>,
    ) -> Result<String, String> {
        self.with_psu(move |psu| {
            psu.set_current(args.amps)?;
            status(psu)
        })
        .await
    }

    /// Switches the output.
    #[tool(
        description = "Switch the output on or off. Off always works. On requires that the server was started with permission, that the setpoints are within the policy limits, and that no protection has tripped."
    )]
    async fn psu_set_output(
        &self,
        Parameters(args): Parameters<OutputArgs>,
    ) -> Result<String, String> {
        self.with_psu(move |psu| {
            psu.set_output(args.on)?;
            status(psu)
        })
        .await
    }

    /// Changes protection thresholds.
    #[tool(
        description = "Set protection thresholds (OVP, OCP, OPP, OTP, input under-voltage). Omitted thresholds are unchanged."
    )]
    async fn psu_set_protection(
        &self,
        Parameters(args): Parameters<ProtectionArgs>,
    ) -> Result<String, String> {
        self.with_psu(move |psu| {
            let current = psu.state()?.protection;
            psu.set_protection(ProtectionLimits {
                over_voltage: args.ovp_v.unwrap_or(current.over_voltage),
                over_current: args.ocp_a.unwrap_or(current.over_current),
                over_power: args.opp_w.unwrap_or(current.over_power),
                over_temperature: args.otp_c.unwrap_or(current.over_temperature),
                under_voltage: args.lvp_v.unwrap_or(current.under_voltage),
            })?;
            status(psu)
        })
        .await
    }

    /// Takes a short series of measurements.
    #[tool(
        description = "Sample measured voltage, current and power several times. At most 50 samples, 100 to 2000 ms apart."
    )]
    async fn psu_watch(&self, Parameters(args): Parameters<WatchArgs>) -> Result<String, String> {
        let samples = args.samples.unwrap_or(5).clamp(1, WATCH_MAX_SAMPLES);
        let (shortest, longest) = WATCH_INTERVAL_MS;
        let interval = args.interval_ms.unwrap_or(500).clamp(shortest, longest);

        self.with_psu(move |psu| watch(psu, samples, Duration::from_millis(interval.into())))
            .await
    }
}

#[tool_handler(
    name = "fnirsi",
    instructions = "Controls a FNIRSI bench power supply. Read psu_get_info first: it lists the voltage, current and power limits this server enforces. Set voltage and current before switching the output on, and switch it off when done."
)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "the methods are generated by rmcp's tool_handler macro"
)]
impl ServerHandler for Server {}
