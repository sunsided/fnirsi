//! Several power supplies, each driven by its own worker thread.
//!
//! The terminal UI and the MCP server share the devices through a [`Hub`]. A worker
//! owns the connection of one device, so each serial port has one owner and a device
//! that does not answer cannot stall the others.
//!
//! ```mermaid
//! flowchart LR
//!     tui[terminal UI] -- request / off --> hub
//!     mcp[MCP server] -- request / off --> hub
//!     hub[Hub] --> w1[worker: device 1] --> p1[serial port]
//!     hub --> w2[worker: device 2] --> p2[serial port]
//!     w1 -- Status --> hub
//!     w2 -- Status --> hub
//! ```
//!
//! A worker that loses its device keeps trying to reconnect, by serial number where the
//! device is pinned. Devices can be added while the hub runs, never removed, so a
//! device keeps its position.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fnirsi_psu::{Capabilities, ControlPolicy, DeviceInfo, Psu, Snapshot, Timing, emergency};

use crate::select::Target;
use crate::{Link, Result};

/// How long a worker listens for pushed telemetry between looking at its job queue.
const LISTEN: Duration = Duration::from_millis(50);

/// How often a worker reads the complete state.
const REFRESH: Duration = Duration::from_millis(250);

/// How long a worker waits before it tries to reach a lost device again.
const RETRY: Duration = Duration::from_secs(2);

/// Whether a device can be reached.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Reach {
    /// The first connection attempt is still running.
    #[default]
    Connecting,
    /// The device answers.
    Online,
    /// The device cannot be reached. Holds the reason. The worker keeps retrying.
    Offline(String),
}

/// What a worker last learned about its device.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// Whether the device can be reached.
    pub reach: Reach,
    /// Identity and limits. `None` until the first successful connection.
    pub identity: Option<(DeviceInfo, Capabilities)>,
    /// Latest state. `None` until the first successful connection; stale while offline.
    pub state: Option<Snapshot>,
}

/// The reply to a request, delivered once the worker has run it.
pub type Reply<R> = Receiver<Result<R>>;

/// Work for a worker: called with the connection, or with the reason there is none.
type Job = Box<dyn FnOnce(std::result::Result<&mut Psu<Link>, &str>) + Send>;

/// What a worker is asked to do.
enum Task {
    /// Run a job on the connection.
    Run(Job),
    /// Switch the output off, also when the device is marked offline.
    Off(Sender<Result<()>>),
}

/// One device of the hub.
pub struct Device {
    /// Name shown to the operator and used by MCP clients.
    pub name: String,
    /// USB serial number the device is pinned to, if any.
    pub serial: Option<String>,
    /// The operator's limits for this device.
    pub policy: ControlPolicy,
    /// Queue to the worker.
    tasks: Sender<Task>,
    /// What the worker last learned.
    status: Arc<Mutex<Status>>,
}

impl Device {
    /// Returns a copy of what the worker last learned.
    #[must_use]
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Queues `operation` to run on the connection under `policy`.
    ///
    /// The reply carries the operation's result, or an error if the device is offline.
    pub fn request<R: Send + 'static>(
        &self,
        policy: ControlPolicy,
        operation: impl FnOnce(&mut Psu<Link>) -> std::result::Result<R, fnirsi_psu::Error>
        + Send
        + 'static,
    ) -> Reply<R> {
        let (reply, outcome) = mpsc::channel();
        let name = self.name.clone();
        let job: Job = Box::new(move |psu| {
            let result = match psu {
                Ok(psu) => {
                    psu.set_policy(policy);
                    operation(psu).map_err(|error| format!("{name}: {error}").into())
                }
                Err(reason) => Err(format!("{name} is offline: {reason}").into()),
            };
            // The caller may have stopped waiting; the operation has run either way.
            let _ = reply.send(result);
        });
        // A stopped worker drops the task, which the caller sees as a closed reply.
        let _ = self.tasks.send(Task::Run(job));

        outcome
    }

    /// Queues switching the output off. Tried even while the device is marked offline.
    pub fn off(&self) -> Reply<()> {
        let (reply, outcome) = mpsc::channel();
        let _ = self.tasks.send(Task::Off(reply));

        outcome
    }
}

/// Waits for a reply.
///
/// # Errors
///
/// Returns the error of the operation, or an error if the worker has stopped.
#[cfg(any(feature = "mcp", test))]
pub fn wait<R>(reply: &Reply<R>) -> Result<R> {
    reply
        .recv()
        .unwrap_or_else(|_| Err("device worker has stopped".into()))
}

/// The devices of a session and their workers.
///
/// [`Hub::shutdown`] stops the workers, which closes the sessions and so unlocks the
/// front panels. Outputs stay as they are. Dropping the hub does the same.
pub struct Hub {
    /// The devices, in the order they were added.
    devices: RwLock<Vec<Arc<Device>>>,
    /// Set to end the workers.
    shutdown: Arc<AtomicBool>,
    /// The worker threads that have not been joined yet.
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Hub {
    /// Starts one worker per target. Each target comes with the operator's policy for it.
    ///
    /// Returns at once; the workers connect in the background.
    #[must_use]
    pub fn start(targets: Vec<(Target, ControlPolicy)>) -> Self {
        let hub = Self {
            devices: RwLock::new(Vec::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
            workers: Mutex::new(Vec::new()),
        };

        for (target, policy) in targets {
            hub.attach(target, policy);
        }

        hub
    }

    /// Adds a device under the operator's `policy` and starts its worker.
    ///
    /// The device goes after the existing ones. Returns at once; the worker connects in
    /// the background.
    pub fn attach(&self, target: Target, policy: ControlPolicy) {
        let (tasks, queue) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let device = Device {
            name: target.name.clone(),
            serial: target.serial.clone(),
            policy,
            tasks,
            status: Arc::clone(&status),
        };
        let worker = Worker {
            target,
            policy,
            queue,
            status,
            shutdown: Arc::clone(&self.shutdown),
        };
        self.workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(thread::spawn(move || worker.run()));
        self.devices
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::new(device));
    }

    /// Returns the devices in the order they were added.
    #[must_use]
    pub fn devices(&self) -> Vec<Arc<Device>> {
        self.devices
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns the device called `name`, or the only device if `name` is `None`.
    ///
    /// # Errors
    ///
    /// Fails with the list of names if the name is unknown, or missing with several
    /// devices to choose from.
    #[cfg(any(feature = "mcp", test))]
    pub fn find(&self, name: Option<&str>) -> Result<Arc<Device>> {
        let devices = self.devices();
        let found = match name {
            Some(name) => devices.iter().find(|device| device.name == name),
            None if devices.len() == 1 => devices.first(),
            None => None,
        };

        found.cloned().ok_or_else(|| {
            let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
            let wanted = name.map_or_else(
                || "no device named".to_owned(),
                |n| format!("no device \"{n}\""),
            );
            format!("{wanted}; devices: {}", names.join(", ")).into()
        })
    }

    /// Switches every output off and waits for all devices to confirm.
    ///
    /// The requests go out to all workers before any is waited on. Returns one result
    /// per device, in order.
    #[cfg(any(feature = "mcp", test))]
    #[must_use]
    pub fn all_off(&self) -> Vec<(String, Result<()>)> {
        let devices = self.devices();
        let replies: Vec<_> = devices.iter().map(|device| device.off()).collect();

        devices
            .iter()
            .zip(replies)
            .map(|(device, reply)| (device.name.clone(), wait(&reply)))
            .collect()
    }
}

impl Hub {
    /// Stops the workers and waits until every session is closed.
    ///
    /// Call this before the process exits: a hub that is still shared with a server task
    /// would otherwise never be dropped. Requests made afterwards fail.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);

        for worker in workers.drain(..) {
            // A worker that panicked has already dropped its connection.
            let _ = worker.join();
        }
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The thread that owns one device.
struct Worker {
    /// How to reach the device.
    target: Target,
    /// The operator's policy, used for connecting.
    policy: ControlPolicy,
    /// Tasks from the frontends.
    queue: Receiver<Task>,
    /// Where the latest status is published.
    status: Arc<Mutex<Status>>,
    /// Set when the hub shuts down.
    shutdown: Arc<AtomicBool>,
}

impl Worker {
    /// Connects, serves tasks and reconnects until the hub is dropped.
    fn run(mut self) {
        while !self.shutdown.load(Ordering::Relaxed) {
            match self.connect() {
                Ok(mut psu) => {
                    let reason = self.serve(&mut psu);
                    self.publish(|status| status.reach = Reach::Offline(reason));
                }
                Err(error) => {
                    self.publish(|status| status.reach = Reach::Offline(error.to_string()));
                }
            }

            self.idle();
        }
    }

    /// Looks the device up again and connects to it.
    fn connect(&mut self) -> Result<Psu<Link>> {
        self.target.refresh()?;
        let psu = self.target.connect(self.policy)?;
        let identity = (psu.info().clone(), psu.capabilities().clone());
        let state = *psu.cached();
        self.publish(|status| {
            status.reach = Reach::Online;
            status.identity = Some(identity);
            status.state = Some(state);
        });

        Ok(psu)
    }

    /// Serves tasks and publishes the state while the device answers.
    ///
    /// Returns why serving ended. On shutdown the reason is not shown to anyone.
    fn serve(&self, psu: &mut Psu<Link>) -> String {
        let mut refresh_at = Instant::now();

        while !self.shutdown.load(Ordering::Relaxed) {
            let (tasks, open) = self.take_queued(None);

            for task in tasks {
                match task {
                    Task::Run(job) => job(Ok(psu)),
                    Task::Off(reply) => {
                        let outcome = psu.set_output(false);
                        let _ = reply.send(outcome.map_err(Into::into));
                    }
                }
            }

            if !open {
                return "stopped".to_owned();
            }

            if let Err(error) = self.observe(psu, &mut refresh_at) {
                return error.to_string();
            }
        }

        "stopped".to_owned()
    }

    /// Listens for telemetry, reads the complete state when it is due, and publishes.
    fn observe(
        &self,
        psu: &mut Psu<Link>,
        refresh_at: &mut Instant,
    ) -> std::result::Result<(), fnirsi_psu::Error> {
        psu.poll(LISTEN)?;

        if Instant::now() >= *refresh_at {
            psu.state()?;
            *refresh_at = Instant::now() + REFRESH;
        }

        let state = *psu.cached();
        self.publish(|status| status.state = Some(state));

        Ok(())
    }

    /// Answers tasks while the device is unreachable, until it is time to retry.
    fn idle(&mut self) {
        let retry_at = Instant::now() + RETRY;

        while !self.shutdown.load(Ordering::Relaxed) && Instant::now() < retry_at {
            let first = match self.queue.recv_timeout(LISTEN) {
                Ok(task) => task,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let (tasks, open) = self.take_queued(Some(first));

            for task in tasks {
                match task {
                    Task::Run(job) => job(Err(&self.offline_reason())),
                    Task::Off(reply) => {
                        let _ = reply.send(self.off_without_connection());
                    }
                }
            }

            if !open {
                return;
            }
        }
    }

    /// Takes `first` and every task already queued, the output-off requests first.
    ///
    /// A job that runs cannot be interrupted, but an emergency stop must not also wait
    /// for the jobs queued before it. Returns `false` once the hub has gone away.
    fn take_queued(&self, first: Option<Task>) -> (Vec<Task>, bool) {
        let mut tasks: Vec<Task> = first.into_iter().collect();
        let open = loop {
            match self.queue.try_recv() {
                Ok(task) => tasks.push(task),
                Err(TryRecvError::Empty) => break true,
                Err(TryRecvError::Disconnected) => break false,
            }
        };
        // Stable, so the offs and the jobs each keep their order.
        tasks.sort_by_key(|task| matches!(task, Task::Run(_)));

        (tasks, open)
    }

    /// Tries to switch the output off on a device that is marked offline.
    ///
    /// The device may still be powered and merely have failed a read, so the off frame is
    /// sent anyway, on a fresh session that needs no identity read.
    fn off_without_connection(&mut self) -> Result<()> {
        self.target.refresh()?;
        let link = self.target.open()?;

        emergency::all_off([link], Timing::default())
            .remove(0)
            .map_err(|error| format!("{}: {error}", self.target.name).into())
    }

    /// Returns why the device is offline.
    fn offline_reason(&self) -> String {
        match &self
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reach
        {
            Reach::Offline(reason) => reason.clone(),
            Reach::Connecting | Reach::Online => "not connected".to_owned(),
        }
    }

    /// Changes the published status.
    fn publish(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

#[cfg(test)]
pub mod tests {
    use fnirsi_psu::ControlPolicy;

    use super::*;
    use crate::bench::Bench;
    use crate::select;

    /// Starts a hub of two simulated devices and waits until both are online.
    pub fn hub() -> Hub {
        let bench = Bench::parse(
            "devices:\n  - name: a\n    serial: \"sim:a\"\n  - name: b\n    serial: \"sim:b\"\n",
        )
        .expect("valid bench");
        let targets = select::from_bench(&bench, None, &[]).expect("resolves");
        let hub = Hub::start(
            targets
                .into_iter()
                .map(|target| (target, ControlPolicy::default()))
                .collect(),
        );

        let deadline = Instant::now() + Duration::from_secs(10);

        for device in hub.devices() {
            while device.status().reach != Reach::Online {
                assert!(Instant::now() < deadline, "{} comes online", device.name);
                thread::sleep(Duration::from_millis(10));
            }
        }

        hub
    }

    /// Requests reach the named device only, and all-off reaches every device.
    #[test]
    fn drives_devices_independently_and_switches_all_off() {
        let hub = hub();
        let policy = ControlPolicy::default();

        for device in hub.devices() {
            wait(&device.request(policy, |psu| {
                psu.set_setpoints(Some(3.3), Some(0.1))?;
                psu.set_output(true)
            }))
            .expect("output on");
        }

        let a = hub.find(Some("a")).expect("exists");
        wait(&a.request(policy, |psu| psu.set_voltage(5.0))).expect("set");
        let read = |name| {
            let device = hub.find(Some(name)).expect("exists");
            wait(&device.request(policy, Psu::state)).expect("state")
        };

        assert!((read("a").set_voltage - 5.0).abs() < 0.01);
        assert!((read("b").set_voltage - 3.3).abs() < 0.01);
        assert!(read("b").output);

        assert!(hub.all_off().iter().all(|(_, outcome)| outcome.is_ok()));
        assert!(!read("a").output);
        assert!(!read("b").output);
    }

    /// A device attached to a running hub goes last and comes online.
    #[test]
    fn attached_device_comes_online() {
        let hub = hub();
        let bench =
            Bench::parse("devices:\n  - name: c\n    serial: \"sim:c\"\n").expect("valid bench");
        let target = select::from_bench(&bench, None, &[])
            .expect("resolves")
            .remove(0);
        hub.attach(target, ControlPolicy::default());
        let device = &hub.devices()[2];
        let deadline = Instant::now() + Duration::from_secs(10);

        assert_eq!(device.name, "c");
        while device.status().reach != Reach::Online {
            assert!(Instant::now() < deadline, "c comes online");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The policy of a request applies to that request.
    #[test]
    fn request_policy_is_enforced() {
        let hub = hub();
        let tight = ControlPolicy {
            max_voltage: 5.0,
            ..ControlPolicy::default()
        };
        let device = hub.find(Some("a")).expect("exists");

        assert!(wait(&device.request(tight, |psu| psu.set_voltage(6.0))).is_err());
        assert!(
            wait(&device.request(ControlPolicy::default(), |psu| psu.set_voltage(6.0))).is_ok()
        );
    }

    /// The worker keeps publishing the state, so a change shows in the status.
    #[test]
    fn worker_publishes_state_changes() {
        let hub = hub();
        let device = hub.find(Some("a")).expect("exists");
        wait(&device.request(ControlPolicy::default(), |psu| psu.set_voltage(7.5))).expect("set");
        let deadline = Instant::now() + Duration::from_secs(10);

        while device
            .status()
            .state
            .is_none_or(|state| (state.set_voltage - 7.5).abs() > 0.01)
        {
            assert!(Instant::now() < deadline, "the new setpoint is published");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// An off request overtakes the jobs queued before it.
    #[test]
    fn off_overtakes_queued_jobs() {
        let hub = hub();
        let policy = ControlPolicy::default();
        let device = hub.find(Some("a")).expect("exists");
        wait(&device.request(policy, |psu| {
            psu.set_setpoints(Some(3.3), Some(0.1))?;
            psu.set_output(true)
        }))
        .expect("output on");

        // Hold the worker in a job so that the next two requests queue up behind it.
        let (release, gate) = mpsc::channel::<()>();
        let blocker = device.request(policy, move |_| {
            let _ = gate.recv();
            Ok(())
        });
        let queued = device.request(policy, |psu| Ok(psu.state()?.output));
        let off = device.off();
        release.send(()).expect("worker waits");

        wait(&blocker).expect("blocker ran");
        wait(&off).expect("off");
        assert!(
            !wait(&queued).expect("job ran"),
            "the job ran before the off"
        );
    }

    /// A device the worker could not connect to is still sent the off frame.
    #[test]
    fn offline_device_is_still_switched_off() {
        let bench =
            Bench::parse("devices:\n  - name: odd\n    serial: \"sim:a\"\n    model: DPS-150\n")
                .expect("valid bench");
        let target = select::from_bench(&bench, None, &[])
            .expect("resolves")
            .remove(0);
        let hub = Hub::start(vec![(target, ControlPolicy::default())]);
        let device = &hub.devices()[0];
        let refused = wait(&device.request(ControlPolicy::default(), |_| Ok(())));

        assert!(
            refused
                .expect_err("offline")
                .to_string()
                .contains("expected model DPS-150")
        );
        assert!(matches!(device.status().reach, Reach::Offline(_)));
        assert!(hub.all_off().iter().all(|(_, outcome)| outcome.is_ok()));
    }

    /// Off on an offline device that is not attached reports the failure: the worker
    /// really tries the port and does not claim success.
    #[test]
    fn offline_off_reports_a_missing_device() {
        let bench =
            Bench::parse("devices:\n  - name: gone\n    serial: \"FFFF\"\n").expect("valid bench");
        let target = select::from_bench(&bench, None, &[])
            .expect("resolves")
            .remove(0);
        let hub = Hub::start(vec![(target, ControlPolicy::default())]);
        let outcomes = hub.all_off();

        assert!(
            outcomes[0]
                .1
                .as_ref()
                .expect_err("not attached")
                .to_string()
                .contains("not attached"),
            "{outcomes:?}"
        );
    }

    /// A request to a stopped worker fails at once instead of waiting forever: the task
    /// is dropped, and with it the sending end of the reply.
    #[test]
    fn request_after_shutdown_fails() {
        let hub = hub();
        hub.shutdown();
        let device = &hub.devices()[0];
        let refused = wait(&device.request(ControlPolicy::default(), |_| Ok(())));

        assert!(
            refused
                .expect_err("stopped")
                .to_string()
                .contains("worker has stopped")
        );
        assert!(wait(&device.off()).is_err());
    }

    /// With several devices a name is required, and an unknown name lists the choices.
    #[test]
    fn find_needs_a_name_among_several() {
        let hub = hub();

        assert!(hub.find(None).is_err());
        assert!(
            hub.find(Some("zz"))
                .err()
                .expect("unknown")
                .to_string()
                .contains("a, b")
        );
    }
}
