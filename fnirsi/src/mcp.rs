//! Model Context Protocol server, on stdio or streamable HTTP.
//!
//! The server exposes a small set of power supply operations to an MCP client. There is
//! no raw register access. Every write goes through the same policy check as on the
//! command line, under the limits of [`Server::policy`].
//!
//! The devices belong to a [`Hub`]. Tool calls are queued to the worker of the device
//! they name, so they are serialised per device and can run next to the terminal UI.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use fnirsi_psu::{ControlPolicy, ProtectionLimits, Psu};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::hub::{self, Device, Hub, Reach};
use crate::{Link, output};

/// How often the server checks whether it was asked to stop.
const STOP_POLL: Duration = Duration::from_millis(100);

/// Most samples one `psu_watch` call returns.
const WATCH_MAX_SAMPLES: u8 = 50;

/// Bounds of the `psu_watch` sampling interval in milliseconds.
const WATCH_INTERVAL_MS: (u32, u32) = (100, 2000);

/// Limits for a device the operator gave none for: enough for logic-level work.
const DEFAULT_LIMITS: (f32, f32, f32) = (5.5, 0.5, 2.5);

/// Path of the MCP endpoint on the HTTP server.
const HTTP_PATH: &str = "/mcp";

/// Serves MCP on stdio until the client disconnects or `stop` is set.
///
/// # Errors
///
/// Fails if the runtime cannot start or the MCP handshake fails.
pub fn serve_stdio(server: Server, stop: &AtomicBool) -> crate::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(async {
        tokio::select! {
            outcome = serve_until_closed(server) => outcome,
            () = stopped(stop) => Ok(()),
        }
    });
    // A pending read of stdin would otherwise keep the runtime from shutting down.
    runtime.shutdown_background();

    outcome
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

/// A running MCP server on streamable HTTP. Stops when dropped.
///
/// The server has no authentication, so it binds to loopback addresses only. Requests
/// whose `Host` header is not a loopback name are rejected, which stops DNS rebinding,
/// and so are requests that carry an `Origin` header, which stops web pages.
pub struct Http {
    /// URL of the endpoint.
    url: String,
    /// Set to end the server thread.
    shutdown: Arc<AtomicBool>,
    /// The server thread. `None` once joined.
    thread: Option<JoinHandle<()>>,
}

impl Http {
    /// Binds `address` and serves `server` on a background thread.
    ///
    /// # Errors
    ///
    /// Fails if `address` is not a loopback address or cannot be bound, or if the runtime
    /// cannot start.
    pub fn start(server: Server, address: SocketAddr) -> crate::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(format!(
                "{address} is not a loopback address; the MCP HTTP server has no authentication"
            )
            .into());
        }

        let listener = TcpListener::bind(address)
            .map_err(|error| format!("cannot listen on {address}: {error}"))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}{HTTP_PATH}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&shutdown);
        let thread = thread::spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    // A failed accept loop leaves the devices usable from the other frontend.
                    _ = serve_http(listener, server) => {}
                    () = stopped(&stop) => {}
                }
            });
            // Open event streams would otherwise keep the runtime alive.
            runtime.shutdown_background();
        });

        Ok(Self {
            url,
            shutdown,
            thread: Some(thread),
        })
    }

    /// Returns the URL of the MCP endpoint.
    #[cfg(feature = "tui")]
    #[must_use]
    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// Announces the endpoint on stderr and serves until `stop` is set.
    pub fn wait(self, stop: &AtomicBool) {
        eprintln!("MCP server listening on {}", self.url);

        while !stop.load(Ordering::Relaxed) {
            thread::sleep(STOP_POLL);
        }
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Accepts HTTP connections on `listener` and serves MCP at [`HTTP_PATH`].
async fn serve_http(listener: TcpListener, server: Server) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        // No web page has business here: a request that carries an `Origin` is refused.
        StreamableHttpServerConfig::default().enforce_origin_validation(),
    );
    let router = axum::Router::new().nest_service(HTTP_PATH, service);

    axum::serve(listener, router).await
}

/// Arguments of the tools that only name a device.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DeviceArgs {
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
}

/// Arguments of `psu_set_voltage`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct VoltageArgs {
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
    /// Voltage setpoint in volts.
    volts: f32,
}

/// Arguments of `psu_set_current`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CurrentArgs {
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
    /// Current setpoint (current limit) in amperes.
    amps: f32,
}

/// Arguments of `psu_set_output`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct OutputArgs {
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
    /// `true` switches the output on, `false` switches it off.
    on: bool,
}

/// Arguments of `psu_set_protection`. Thresholds left out stay as they are.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProtectionArgs {
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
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
    /// Device name from `psu_list_devices`. May be left out if there is only one device.
    device: Option<String>,
    /// Number of samples to take, 1 to 50. Defaults to 5.
    samples: Option<u8>,
    /// Milliseconds between samples, 100 to 2000. Defaults to 500.
    interval_ms: Option<u32>,
}

/// The MCP server: the shared devices. Its tools are the `#[tool]` methods below.
#[derive(Clone)]
pub struct Server {
    /// The devices and their workers.
    hub: Arc<Hub>,
    /// Whether clients may switch outputs on.
    allow_output_on: bool,
}

impl Server {
    /// Creates the server for the devices of `hub`.
    #[must_use]
    pub const fn new(hub: Arc<Hub>, allow_output_on: bool) -> Self {
        Self {
            hub,
            allow_output_on,
        }
    }

    /// Returns the limits MCP clients get on `device`.
    ///
    /// A limit the operator set, on the command line or in the workbench file, is taken
    /// over. Where the operator set none, [`DEFAULT_LIMITS`] apply.
    fn policy(&self, device: &Device) -> ControlPolicy {
        let (voltage, current, power) = DEFAULT_LIMITS;
        let or_default = |limit: f32, default: f32| if limit.is_finite() { limit } else { default };

        ControlPolicy {
            max_voltage: or_default(device.policy.max_voltage, voltage),
            max_current: or_default(device.policy.max_current, current),
            max_power: or_default(device.policy.max_power, power),
            allow_output_on: self.allow_output_on && device.policy.allow_output_on,
        }
    }

    /// Runs `operation` on the named device and renders its JSON result.
    ///
    /// An error becomes the tool's error text, so the client sees why a request was
    /// refused.
    async fn with_psu(
        &self,
        device: Option<String>,
        operation: impl FnOnce(&mut Psu<Link>) -> Result<Value, fnirsi_psu::Error> + Send + 'static,
    ) -> Result<String, String> {
        let server = self.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let device = server.hub.find(device.as_deref())?;
            let mut value = hub::wait(&device.request(server.policy(device), operation))?;

            if let Some(object) = value.as_object_mut() {
                object.insert("name".to_owned(), json!(device.name));
            }

            Ok::<_, crate::Error>(value)
        })
        .await;

        match outcome {
            Ok(Ok(value)) => Ok(value.to_string()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("device task failed: {error}")),
        }
    }

    /// Describes one device for `psu_list_devices` from its published status.
    fn describe(&self, device: &Device) -> Value {
        let status = device.status();
        let reach = match &status.reach {
            Reach::Connecting => "connecting".to_owned(),
            Reach::Online => "online".to_owned(),
            Reach::Offline(reason) => format!("offline: {reason}"),
        };
        let policy = self.policy(device);

        json!({
            "name": device.name,
            "serial": device.serial,
            "reach": reach,
            "model": status.identity.as_ref().map(|(info, _)| info.model.name().to_owned()),
            "output_enabled": status.state.map(|state| state.output),
            "limits": {
                "max_voltage_v": policy.max_voltage,
                "max_current_a": policy.max_current,
                "max_power_w": policy.max_power,
                "output_on_allowed": policy.allow_output_on,
            },
        })
    }

    /// Returns the latest published measurements of the named device.
    fn sample(&self, device: Option<&str>) -> Result<Value, String> {
        let device = self.hub.find(device).map_err(|error| error.to_string())?;
        let status = device.status();

        match (status.reach, status.state) {
            (Reach::Online, Some(state)) => Ok(output::telemetry_json(&state.measurements)),
            (Reach::Offline(reason), _) => Err(format!("{} is offline: {reason}", device.name)),
            _ => Err(format!("{} is not connected yet", device.name)),
        }
    }
}

/// Reads the state and renders it as the status object.
fn status(psu: &mut Psu<Link>) -> Result<Value, fnirsi_psu::Error> {
    let state = psu.state()?;

    Ok(output::status_json(psu.info(), &state))
}

#[tool_router]
impl Server {
    /// Lists the devices this server controls.
    #[tool(
        description = "List the power supplies: name, serial number, whether each is reachable, its model, output state, and the limits this server enforces on it."
    )]
    async fn psu_list_devices(&self) -> Result<String, String> {
        let devices: Vec<Value> = self
            .hub
            .devices()
            .iter()
            .map(|device| self.describe(device))
            .collect();

        Ok(json!({ "devices": devices }).to_string())
    }

    /// Switches every output off.
    #[tool(
        description = "Emergency stop: switch off the output of every power supply at once. Always allowed. Fails if any device did not confirm; the others are switched off regardless."
    )]
    async fn psu_all_off(&self) -> Result<String, String> {
        let hub = Arc::clone(&self.hub);
        let outcomes = tokio::task::spawn_blocking(move || hub.all_off())
            .await
            .map_err(|error| format!("device task failed: {error}"))?;
        let failures: Vec<String> = outcomes
            .iter()
            .filter_map(|(_, outcome)| outcome.as_ref().err().map(ToString::to_string))
            .collect();

        if failures.is_empty() {
            Ok(
                json!({ "off": outcomes.iter().map(|(name, _)| name).collect::<Vec<_>>() })
                    .to_string(),
            )
        } else {
            Err(format!("not confirmed off: {}", failures.join("; ")))
        }
    }

    /// Reports identity, device limits and the policy limits of this server.
    #[tool(
        description = "Get a power supply's model, versions, device limits, and the safety policy limits this server enforces."
    )]
    async fn psu_get_info(
        &self,
        Parameters(args): Parameters<DeviceArgs>,
    ) -> Result<String, String> {
        self.with_psu(args.device, |psu| {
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
    async fn psu_get_state(
        &self,
        Parameters(args): Parameters<DeviceArgs>,
    ) -> Result<String, String> {
        self.with_psu(args.device, status).await
    }

    /// Sets the voltage setpoint.
    #[tool(
        description = "Set the voltage setpoint in volts. Refused above the policy limit. Does not switch the output."
    )]
    async fn psu_set_voltage(
        &self,
        Parameters(args): Parameters<VoltageArgs>,
    ) -> Result<String, String> {
        self.with_psu(args.device, move |psu| {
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
        self.with_psu(args.device, move |psu| {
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
        self.with_psu(args.device, move |psu| {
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
        self.with_psu(args.device, move |psu| {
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
    ///
    /// The samples come from the state the worker publishes, so a long watch never keeps
    /// the device from serving other requests, an emergency stop least of all.
    #[tool(
        description = "Sample measured voltage, current and power several times. At most 50 samples, 100 to 2000 ms apart."
    )]
    async fn psu_watch(&self, Parameters(args): Parameters<WatchArgs>) -> Result<String, String> {
        let samples = args.samples.unwrap_or(5).clamp(1, WATCH_MAX_SAMPLES);
        let (shortest, longest) = WATCH_INTERVAL_MS;
        let interval = Duration::from_millis(
            args.interval_ms
                .unwrap_or(500)
                .clamp(shortest, longest)
                .into(),
        );
        let mut taken = Vec::with_capacity(usize::from(samples));

        for index in 0..samples {
            if index > 0 {
                tokio::time::sleep(interval).await;
            }

            taken.push(self.sample(args.device.as_deref())?);
        }

        Ok(json!({ "samples": taken }).to_string())
    }
}

#[tool_handler(
    name = "fnirsi",
    instructions = "Controls FNIRSI bench power supplies. Call psu_list_devices first: it names the devices and the voltage, current and power limits this server enforces on each. Pass the device name to the other tools when there are several. Set voltage and current before switching an output on, and switch it off when done. psu_all_off switches every output off."
)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "the methods are generated by rmcp's tool_handler macro"
)]
impl ServerHandler for Server {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::Bench;
    use crate::select;

    /// Builds a server over one simulated device with the given bench limits.
    fn server(limits: &str, allow_output_on: bool) -> Server {
        let text = format!("devices:\n  - name: a\n    serial: \"sim:a\"\n{limits}");
        let bench = Bench::parse(&text).expect("valid bench");
        let targets = select::from_bench(&bench, None, &[])
            .expect("resolves")
            .into_iter()
            .map(|target| {
                let policy = target.policy(ControlPolicy::default());
                (target, policy)
            })
            .collect();

        Server::new(Arc::new(Hub::start(targets)), allow_output_on)
    }

    /// Without operator limits the conservative defaults apply; operator limits replace
    /// them one by one.
    #[test]
    fn operator_limits_replace_the_defaults() {
        let plain = server("", false);
        let limited = server("    limits:\n      max_voltage: 12.0\n", true);
        let default = plain.policy(&plain.hub.devices()[0]);
        let custom = limited.policy(&limited.hub.devices()[0]);

        assert_eq!((default.max_voltage, default.max_current), (5.5, 0.5));
        assert!(!default.allow_output_on);
        assert_eq!((custom.max_voltage, custom.max_current), (12.0, 0.5));
        assert!(custom.allow_output_on);
    }

    /// Tool calls are checked against the server's limits and name the device.
    #[test]
    fn tools_enforce_the_limits() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let server = server("", false);

        runtime.block_on(async {
            let set = |volts| {
                server.psu_set_voltage(Parameters(VoltageArgs {
                    device: None,
                    volts,
                }))
            };

            assert!(set(3.3).await.expect("allowed").contains("\"name\":\"a\""));
            assert!(set(9.0).await.is_err());

            let on = server
                .psu_set_output(Parameters(OutputArgs {
                    device: Some("a".to_owned()),
                    on: true,
                }))
                .await;
            assert!(on.is_err());
            assert!(server.psu_all_off().await.is_ok());
            assert!(
                server
                    .psu_list_devices()
                    .await
                    .expect("lists")
                    .contains("online")
            );
        });
    }
}
