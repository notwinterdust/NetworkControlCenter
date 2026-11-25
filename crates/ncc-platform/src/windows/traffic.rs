//! ETW-based traffic attribution via the `Microsoft-Windows-Kernel-Network`
//! provider.
//!
//! The kernel logs one event per TCP/UDP transfer, tagged with the owning pid and
//! the transfer size. We aggregate those per pid and flush every 250 ms, which
//! mirrors what `LinuxPcapSource` does with a per-interface capture thread.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use ferrisetw::parser::Parser;
use ferrisetw::provider::{EventFilter, Provider};
use ferrisetw::trace::{stop_trace_by_name, UserTrace};
use ferrisetw::{EventRecord, SchemaLocator};
use ncc_core::{
    InterfaceProvider, SourceError, TrafficBatch, TrafficCaps, TrafficItem, TrafficSource,
};
use ncc_types::InterfaceSelection;
use tokio::sync::mpsc;

/// `Microsoft-Windows-Kernel-Network`.
const PROVIDER_GUID: &str = "{7DD42A49-5329-4832-8DFD-43D979153A88}";
/// Real-time session name; also used to reap a session a previous crash left behind.
const SESSION_NAME: &str = "ncc-net";

/// Transfer event ids. IPv6 variants are the +16 block of the IPv4 ones.
const TCP_SEND: u16 = 10;
const TCP_RECV: u16 = 11;
const UDP_SEND: u16 = 42;
const UDP_RECV: u16 = 43;
const TCP_SEND_V6: u16 = 26;
const TCP_RECV_V6: u16 = 27;
const UDP_SEND_V6: u16 = 58;
const UDP_RECV_V6: u16 = 59;
const EVENT_IDS: [u16; 8] = [
    TCP_SEND, TCP_RECV, UDP_SEND, UDP_RECV, TCP_SEND_V6, TCP_RECV_V6, UDP_SEND_V6, UDP_RECV_V6,
];

const FLUSH: Duration = Duration::from_millis(250);

/// `pid -> (up_bytes, down_bytes)`, shared between the ETW callback and the flusher.
type Accumulator = Arc<Mutex<HashMap<u32, (u64, u64)>>>;

/// Per-process traffic from the kernel's network trace provider.
pub struct EtwTrafficSource {
    interfaces: Arc<dyn InterfaceProvider>,
    session: Option<EtwSession>,
    out: Option<mpsc::Sender<TrafficBatch>>,
}

/// An active session: the ETW trace and its flush thread.
struct EtwSession {
    trace: UserTrace,
    stop: Arc<AtomicBool>,
    flush: JoinHandle<()>,
}

impl EtwSession {
    fn shutdown(self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Err(err) = self.trace.stop() {
            tracing::warn!(error = ?err, "could not stop the ETW network session");
        }
        if self.flush.join().is_err() {
            tracing::warn!("the ETW traffic flush thread panicked");
        }
    }
}

impl EtwTrafficSource {
    pub fn new(interfaces: Arc<dyn InterfaceProvider>) -> Self {
        Self {
            interfaces,
            session: None,
            out: None,
        }
    }

    fn shutdown(&mut self) {
        if let Some(session) = self.session.take() {
            session.shutdown();
        }
    }
}

impl Drop for EtwTrafficSource {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[async_trait]
impl TrafficSource for EtwTrafficSource {
    fn capabilities(&self) -> TrafficCaps {
        TrafficCaps {
            supported: true,
            per_interface: true,
            notes: vec![
                "Windows: ETW Microsoft-Windows-Kernel-Network, per-process attribution by the kernel"
                    .to_string(),
            ],
        }
    }

    async fn start(
        &mut self,
        sel: InterfaceSelection,
        out: mpsc::Sender<TrafficBatch>,
    ) -> Result<(), SourceError> {
        self.shutdown();
        self.out = Some(out.clone());

        // A session with our name may still exist after a crash; reaping it first
        // is what makes `StartTraceW` succeed.
        if let Err(err) = stop_trace_by_name(SESSION_NAME) {
            tracing::debug!(error = ?err, "no stale ETW network session to stop");
        }

        let acc: Accumulator = Arc::new(Mutex::new(HashMap::new()));
        let interfaces = Arc::clone(&self.interfaces);
        let callback_acc = Arc::clone(&acc);
        let callback = move |record: &EventRecord, locator: &SchemaLocator| {
            on_event(record, locator, &callback_acc, interfaces.as_ref(), &sel);
        };

        let provider = Provider::by_guid(PROVIDER_GUID)
            .add_filter(EventFilter::ByEventIds(EVENT_IDS.to_vec()))
            .add_callback(callback)
            .build();
        let trace = UserTrace::new()
            .named(SESSION_NAME.to_string())
            .enable(provider)
            .start_and_process()
            .map_err(|err| {
                SourceError::Unavailable(format!("could not start the ETW network session: {err:?}"))
            })?;

        let stop = Arc::new(AtomicBool::new(false));
        let flush = spawn_flush_thread(acc, Arc::clone(&stop), out)?;
        self.session = Some(EtwSession { trace, stop, flush });
        Ok(())
    }

    async fn reconfigure(&mut self, sel: InterfaceSelection) -> Result<(), SourceError> {
        let out = self.out.clone().ok_or_else(|| {
            SourceError::Unavailable("traffic source has not been started".to_string())
        })?;
        // The callback captures the selection, so a change means a fresh session.
        self.start(sel, out).await
    }

    async fn stop(&mut self) {
        self.shutdown();
        self.out = None;
    }
}

/// Drains the accumulator every 250 ms and forwards a batch.
fn spawn_flush_thread(
    acc: Accumulator,
    stop: Arc<AtomicBool>,
    out: mpsc::Sender<TrafficBatch>,
) -> Result<JoinHandle<()>, SourceError> {
    std::thread::Builder::new()
        .name("ncc-etw-flush".to_string())
        .spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(FLUSH);
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let items: Vec<TrafficItem> = match acc.lock() {
                    Ok(mut map) if !map.is_empty() => map
                        .drain()
                        .map(|(pid, (up_bytes, down_bytes))| TrafficItem {
                            pid,
                            up_bytes,
                            down_bytes,
                        })
                        .collect(),
                    _ => continue,
                };
                if items.is_empty() {
                    continue;
                }
                if out
                    .blocking_send(TrafficBatch {
                        ts_ms: now_ms(),
                        items,
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .map_err(|err| SourceError::Io(format!("spawn the ETW flush thread: {err}")))
}

/// Folds one kernel network event into the accumulator.
fn on_event(
    record: &EventRecord,
    locator: &SchemaLocator,
    acc: &Accumulator,
    interfaces: &dyn InterfaceProvider,
    sel: &InterfaceSelection,
) {
    let is_send = match record.event_id() {
        TCP_SEND | UDP_SEND | TCP_SEND_V6 | UDP_SEND_V6 => true,
        TCP_RECV | UDP_RECV | TCP_RECV_V6 | UDP_RECV_V6 => false,
        _ => return,
    };

    let Ok(schema) = locator.event_schema(record) else {
        return;
    };
    let parser = Parser::create(record, &schema);
    let Ok(pid) = parser.try_parse::<u32>("PID") else {
        return;
    };
    let Ok(size) = parser.try_parse::<u32>("size") else {
        return;
    };

    let saddr = parser.try_parse::<IpAddr>("saddr").ok();
    let daddr = parser.try_parse::<IpAddr>("daddr").ok();

    // Traffic that never leaves the machine is none of our business.
    if let (Some(source), Some(dest)) = (saddr, daddr) {
        if source.is_loopback() && dest.is_loopback() {
            return;
        }
    }

    // With an explicit interface selected, keep only events bound to it. An
    // unresolvable interface counts only when every interface is selected.
    if let InterfaceSelection::One { id } = sel {
        let local = if is_send { saddr } else { daddr };
        match local.and_then(|ip| interfaces.interface_for_addr(ip)) {
            Some(iface) if iface == *id => {}
            _ => return,
        }
    }

    let Ok(mut map) = acc.lock() else {
        return;
    };
    let entry = map.entry(pid).or_insert((0, 0));
    if is_send {
        entry.0 = entry.0.saturating_add(u64::from(size));
    } else {
        entry.1 = entry.1.saturating_add(u64::from(size));
    }
}

fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since_epoch) => since_epoch.as_millis() as i64,
        Err(err) => -(err.duration().as_millis() as i64),
    }
}
