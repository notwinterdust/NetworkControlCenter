//! Realtime process creation via the ETW `Microsoft-Windows-Kernel-Process`
//! provider.
//!
//! The kernel signals every `ProcessStart`; we enrich the event with `sysinfo`
//! (the same source the periodic scan uses) so the reported `start_time` matches
//! what [`ProcessKey`] is built from, and the tracker does not see a duplicate.
//!
//! [`ProcessKey`]: ncc_types::ProcessKey

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ferrisetw::parser::Parser;
use ferrisetw::provider::{EventFilter, Provider};
use ferrisetw::trace::{stop_trace_by_name, UserTrace};
use ferrisetw::{EventRecord, SchemaLocator};
use ncc_core::{SourceError, SpawnEvent, SpawnWatcher};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::sync::mpsc;

/// `Microsoft-Windows-Kernel-Process`.
const PROVIDER_GUID: &str = "{22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716}";
/// Real-time session name; also used to reap a session a previous crash left behind.
const SESSION_NAME: &str = "ncc-proc";
/// The `ProcessStart` event id.
const PROCESS_START: u16 = 1;

/// Realtime spawn detection backed by ETW.
pub struct EtwSpawnWatcher {
    trace: Option<UserTrace>,
    system: Arc<Mutex<System>>,
}

impl EtwSpawnWatcher {
    pub fn new() -> Self {
        Self {
            trace: None,
            system: Arc::new(Mutex::new(System::new())),
        }
    }

    fn shutdown(&mut self) {
        if let Some(trace) = self.trace.take() {
            if let Err(err) = trace.stop() {
                tracing::warn!(error = ?err, "could not stop the ETW process session");
            }
        }
    }
}

impl Default for EtwSpawnWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EtwSpawnWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[async_trait]
impl SpawnWatcher for EtwSpawnWatcher {
    fn is_realtime(&self) -> bool {
        true
    }

    async fn start(&mut self, out: mpsc::Sender<SpawnEvent>) -> Result<(), SourceError> {
        if self.trace.is_some() {
            return Ok(());
        }
        if let Err(err) = stop_trace_by_name(SESSION_NAME) {
            tracing::debug!(error = ?err, "no stale ETW process session to stop");
        }

        let system = Arc::clone(&self.system);
        let callback = move |record: &EventRecord, locator: &SchemaLocator| {
            on_process_start(record, locator, &system, &out);
        };
        let provider = Provider::by_guid(PROVIDER_GUID)
            .add_filter(EventFilter::ByEventIds(vec![PROCESS_START]))
            .add_callback(callback)
            .build();
        let trace = UserTrace::new()
            .named(SESSION_NAME.to_string())
            .enable(provider)
            .start_and_process()
            .map_err(|err| {
                SourceError::Unavailable(format!(
                    "could not start the ETW process session: {err:?}"
                ))
            })?;
        self.trace = Some(trace);
        Ok(())
    }

    async fn stop(&mut self) {
        self.shutdown();
    }
}

/// Turns one `ProcessStart` event into a [`SpawnEvent`], enriched from `sysinfo`.
fn on_process_start(
    record: &EventRecord,
    locator: &SchemaLocator,
    system: &Mutex<System>,
    out: &mpsc::Sender<SpawnEvent>,
) {
    if record.event_id() != PROCESS_START {
        return;
    }
    let Ok(schema) = locator.event_schema(record) else {
        return;
    };
    let parser = Parser::create(record, &schema);
    let Ok(pid) = parser.try_parse::<u32>("ProcessID") else {
        return;
    };
    let ppid = parser.try_parse::<u32>("ParentProcessID").unwrap_or(0);
    if let Some(event) = enrich(system, pid, ppid) {
        // The ETW callback runs on ferrisetw's own thread, not a runtime worker.
        let _ = out.blocking_send(event);
    }
}

/// Fills the fields the ETW event does not carry. Reads the same process table as
/// the periodic scan so `start_time` (and therefore `ProcessKey`) agrees with it.
fn enrich(system: &Mutex<System>, pid: u32, fallback_ppid: u32) -> Option<SpawnEvent> {
    let mut system = system.lock().ok()?;
    let id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::new().with_exe(UpdateKind::Always),
    );
    let process = system.process(id)?;
    Some(SpawnEvent {
        pid,
        ppid: process.parent().map(|parent| parent.as_u32()).unwrap_or(fallback_ppid),
        start_time: process.start_time(),
        name: process.name().to_string_lossy().into_owned(),
        exe: process
            .exe()
            .map(|path| path.to_string_lossy().into_owned()),
    })
}
