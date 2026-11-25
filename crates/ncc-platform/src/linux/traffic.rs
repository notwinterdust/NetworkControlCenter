//! libpcap-based traffic attribution: one capture thread per interface.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use etherparse::{NetSlice, SlicedPacket, TransportSlice};
use ncc_core::{
    InterfaceProvider, SourceError, TrafficBatch, TrafficCaps, TrafficItem, TrafficSource,
};
use ncc_types::{InterfaceId, InterfaceInfo, InterfaceKind, InterfaceSelection};
use pcap::{Active, Capture};
use tokio::sync::mpsc;

use super::sockets::{ProcSocketTable, Proto};

/// Enough for Ethernet + IPv4/IPv6 + TCP/UDP: we only need the headers.
const SNAPLEN: i32 = 96;
const TIMEOUT_MS: i32 = 100;
const FLUSH: Duration = Duration::from_millis(250);

pub struct LinuxPcapSource {
    interfaces: Arc<dyn InterfaceProvider>,
    sockets: Arc<Mutex<ProcSocketTable>>,
    handles: HashMap<InterfaceId, CaptureThread>,
    out: Option<mpsc::Sender<TrafficBatch>>,
}

struct CaptureThread {
    stop: Arc<AtomicBool>,
    join: JoinHandle<()>,
}

impl LinuxPcapSource {
    pub fn new(interfaces: Arc<dyn InterfaceProvider>) -> Self {
        Self {
            interfaces,
            sockets: Arc::new(Mutex::new(ProcSocketTable::new())),
            handles: HashMap::new(),
            out: None,
        }
    }

    /// The interfaces the selection expands to (`All` = every non-loopback,
    /// routable interface; `One` = that one, when it exists).
    async fn targets(&self, sel: &InterfaceSelection) -> Result<Vec<InterfaceInfo>, SourceError> {
        let list = self.interfaces.list().await?;
        Ok(match sel {
            InterfaceSelection::All => list
                .into_iter()
                .filter(|info| info.kind != InterfaceKind::Loopback && info.is_up)
                .collect(),
            InterfaceSelection::One { id } => list
                .into_iter()
                .filter(|info| info.id == *id)
                .collect(),
        })
    }

    fn stop_handles(&mut self) {
        for (_, thread) in self.handles.drain() {
            thread.stop.store(true, Ordering::SeqCst);
            if thread.join.join().is_err() {
                tracing::warn!("traffic capture thread panicked");
            }
        }
    }
}

impl Drop for LinuxPcapSource {
    fn drop(&mut self) {
        self.stop_handles();
    }
}

#[async_trait]
impl TrafficSource for LinuxPcapSource {
    fn capabilities(&self) -> TrafficCaps {
        TrafficCaps {
            supported: true,
            per_interface: true,
            notes: vec![
                "Linux: libpcap capture, per-process attribution via the /proc socket table"
                    .to_string(),
            ],
        }
    }

    async fn start(
        &mut self,
        sel: InterfaceSelection,
        out: mpsc::Sender<TrafficBatch>,
    ) -> Result<(), SourceError> {
        self.stop_handles();
        self.out = Some(out.clone());

        let targets = self.targets(&sel).await?;
        if targets.is_empty() {
            return Err(SourceError::Unavailable(
                "no capturable interface for the current selection".to_string(),
            ));
        }

        let mut opened = 0usize;
        for info in targets {
            let handle = match open_capture(&info) {
                Ok(handle) => handle,
                Err(err) => {
                    tracing::warn!(interface = %info.id.0, error = %err,
                        "pcap could not open the interface; skipping it");
                    continue;
                }
            };
            let local_addrs: Vec<IpAddr> = info
                .addresses
                .iter()
                .filter_map(|text| text.parse::<IpAddr>().ok())
                .collect();
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let sockets = Arc::clone(&self.sockets);
            let thread_out = out.clone();
            let name = format!("ncc-pcap-{}", info.id.0);
            let join = match std::thread::Builder::new().name(name).spawn(move || {
                capture_loop(handle, local_addrs, sockets, thread_out, thread_stop);
            }) {
                Ok(join) => join,
                Err(err) => {
                    tracing::warn!(interface = %info.id.0, error = %err,
                        "capture thread could not be spawned; skipping it");
                    continue;
                }
            };
            opened += 1;
            self.handles.insert(info.id, CaptureThread { stop, join });
        }

        if opened == 0 {
            return Err(SourceError::Unavailable(
                "no interface could be opened for capture (libpcap needs elevated privileges)"
                    .to_string(),
            ));
        }
        Ok(())
    }

    async fn reconfigure(&mut self, sel: InterfaceSelection) -> Result<(), SourceError> {
        let out = self.out.clone().ok_or_else(|| {
            SourceError::Unavailable("traffic source has not been started".to_string())
        })?;
        self.start(sel, out).await
    }

    async fn stop(&mut self) {
        self.stop_handles();
        self.out = None;
    }
}

fn open_capture(info: &InterfaceInfo) -> Result<Capture<Active>, pcap::Error> {
    Capture::from_device(info.id.0.as_str())?
        .snaplen(SNAPLEN)
        .promisc(false)
        .immediate_mode(true)
        .timeout(TIMEOUT_MS)
        .open()
}

/// Per-interface capture loop. Owns its handle and its accumulator.
fn capture_loop(
    mut handle: Capture<Active>,
    local_addrs: Vec<IpAddr>,
    sockets: Arc<Mutex<ProcSocketTable>>,
    out: mpsc::Sender<TrafficBatch>,
    stop: Arc<AtomicBool>,
) {
    let mut acc: HashMap<u32, (u64, u64)> = HashMap::new();
    let mut last_flush = Instant::now();

    while !stop.load(Ordering::SeqCst) {
        if let Ok(mut table) = sockets.lock() {
            table.refresh_if_due(Instant::now());
        }

        match handle.next_packet() {
            Ok(packet) => {
                if let Some((pid, is_up, len)) = attribute(packet.data, &local_addrs, &sockets) {
                    let entry = acc.entry(pid).or_insert((0, 0));
                    if is_up {
                        entry.0 = entry.0.saturating_add(len);
                    } else {
                        entry.1 = entry.1.saturating_add(len);
                    }
                }
            }
            Err(pcap::Error::TimeoutExpired) => {}
            Err(err) => {
                tracing::debug!(error = %err, "pcap read failed; stopping this capture");
                break;
            }
        }

        let now = Instant::now();
        if !acc.is_empty() && now.duration_since(last_flush) >= FLUSH {
            let items = acc
                .drain()
                .map(|(pid, (up_bytes, down_bytes))| TrafficItem {
                    pid,
                    up_bytes,
                    down_bytes,
                })
                .collect();
            if out
                .blocking_send(TrafficBatch {
                    ts_ms: now_ms(),
                    items,
                })
                .is_err()
            {
                break;
            }
            last_flush = now;
        }
    }
}

/// `(pid, is_upload, ip_total_len)` for one frame, `None` when the frame is not
/// attributable (not IP, not TCP/UDP, foreign address, unknown owner).
fn attribute(
    data: &[u8],
    local_addrs: &[IpAddr],
    sockets: &Arc<Mutex<ProcSocketTable>>,
) -> Option<(u32, bool, u64)> {
    let packet = SlicedPacket::from_ethernet(data).ok()?;

    let (src, dst, total_len) = match packet.net.as_ref()? {
        NetSlice::Ipv4(ip) => {
            let header = ip.header();
            (
                IpAddr::V4(Ipv4Addr::from(header.source())),
                IpAddr::V4(Ipv4Addr::from(header.destination())),
                u64::from(header.total_len()),
            )
        }
        NetSlice::Ipv6(ip) => {
            let header = ip.header();
            (
                IpAddr::V6(Ipv6Addr::from(header.source())),
                IpAddr::V6(Ipv6Addr::from(header.destination())),
                40 + u64::from(header.payload_length()),
            )
        }
    };

    let (proto, src_port, dst_port) = match packet.transport.as_ref()? {
        TransportSlice::Tcp(tcp) => (Proto::Tcp, tcp.source_port(), tcp.destination_port()),
        TransportSlice::Udp(udp) => (Proto::Udp, udp.source_port(), udp.destination_port()),
        _ => return None,
    };

    let (is_up, local_ip, local_port) = if local_addrs.contains(&src) {
        (true, src, src_port)
    } else if local_addrs.contains(&dst) {
        (false, dst, dst_port)
    } else {
        return None;
    };

    let pid = {
        let mut table = sockets.lock().ok()?;
        match table.resolve(proto, local_ip, local_port) {
            Some(pid) => Some(pid),
            None => {
                // Unknown owner: one full refresh (rate limited) then retry.
                table.refresh_on_miss(Instant::now());
                table.resolve(proto, local_ip, local_port)
            }
        }
    }?;

    Some((pid, is_up, total_len))
}

fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since_epoch) => since_epoch.as_millis() as i64,
        Err(err) => -(err.duration().as_millis() as i64),
    }
}
