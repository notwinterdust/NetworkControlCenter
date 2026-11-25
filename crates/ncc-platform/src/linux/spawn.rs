//! Realtime process creation via the netlink process connector
//! (`NETLINK_CONNECTOR` + `CN_IDX_PROC`).

use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use async_trait::async_trait;
use ncc_core::{SourceError, SpawnEvent, SpawnWatcher};
use tokio::sync::mpsc;

/// Connector multicast group for process events (`CN_IDX_PROC`).
const CN_IDX_PROC: u32 = 1;
/// Connector message value for process events (`CN_VAL_PROC`).
const CN_VAL_PROC: u32 = 1;
/// `enum proc_cn_mcast_op`.
const PROC_CN_MCAST_LISTEN: u32 = 1;
/// `PROC_EVENT_EXEC` from `linux/cn_proc.h`.
const PROC_EVENT_EXEC: u32 = 0x0000_0002;

const NLMSG_HDR_LEN: usize = 16;
const CN_MSG_HDR_LEN: usize = 20;
const PROC_EVENT_HDR_LEN: usize = 16;
const RECV_TIMEOUT_US: i64 = 200_000;

/// Realtime spawn detection backed by the netlink process connector.
pub struct ProcConnectorWatcher {
    socket: Option<Arc<NetlinkSocket>>,
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ProcConnectorWatcher {
    /// Binds the netlink socket. `None` when the connector is unavailable (no
    /// privilege or no module), so the caller can fall back to polling.
    pub fn try_new() -> Option<Self> {
        let socket = NetlinkSocket::open().ok()?;
        Some(Self {
            socket: Some(Arc::new(socket)),
            running: Arc::new(AtomicBool::new(false)),
            handle: None,
        })
    }

    fn shutdown(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                tracing::warn!("proc connector thread panicked");
            }
        }
        self.socket = None;
    }
}

impl Drop for ProcConnectorWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[async_trait]
impl SpawnWatcher for ProcConnectorWatcher {
    fn is_realtime(&self) -> bool {
        true
    }

    async fn start(&mut self, out: mpsc::Sender<SpawnEvent>) -> Result<(), SourceError> {
        if self.handle.is_some() {
            return Ok(());
        }
        let socket = self.socket.clone().ok_or_else(|| {
            SourceError::Unavailable("the netlink process connector is not available".to_string())
        })?;
        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);
        let handle = std::thread::Builder::new()
            .name("ncc-proc-connector".to_string())
            .spawn(move || connector_loop(&socket, &running, &out))
            .map_err(|err| SourceError::Io(format!("spawn proc connector thread: {err}")))?;
        self.handle = Some(handle);
        Ok(())
    }

    async fn stop(&mut self) {
        self.shutdown();
    }
}

/// A bound `NETLINK_CONNECTOR` socket; closes itself on drop.
struct NetlinkSocket(RawFd);

impl NetlinkSocket {
    fn open() -> io::Result<Self> {
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM,
                libc::NETLINK_CONNECTOR,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // From here on the socket is closed by `Drop` on every early return.
        let socket = Self(fd);
        socket.set_recv_timeout()?;
        socket.bind()?;
        Ok(socket)
    }

    fn set_recv_timeout(&self) -> io::Result<()> {
        let timeout = libc::timeval {
            tv_sec: 0,
            tv_usec: RECV_TIMEOUT_US,
        };
        let rc = unsafe {
            libc::setsockopt(
                self.0,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                std::ptr::addr_of!(timeout).cast(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn bind(&self) -> io::Result<()> {
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_pid = std::process::id();
        addr.nl_groups = CN_IDX_PROC;
        let rc = unsafe {
            libc::bind(
                self.0,
                std::ptr::addr_of!(addr).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for NetlinkSocket {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

/// Sends `PROC_CN_MCAST_LISTEN`, then forwards one [`SpawnEvent`] per exec.
fn connector_loop(
    socket: &Arc<NetlinkSocket>,
    running: &Arc<AtomicBool>,
    out: &mpsc::Sender<SpawnEvent>,
) {
    if let Err(err) = send_msg(socket.0, &build_listen()) {
        tracing::warn!(error = %err, "could not subscribe to the netlink process connector");
        return;
    }

    let mut buf = vec![0u8; 8192];
    let mut pids: Vec<u32> = Vec::new();
    while running.load(Ordering::SeqCst) {
        let read = unsafe { libc::recv(socket.0, buf.as_mut_ptr().cast(), buf.len(), 0) };
        if read < 0 {
            let err = io::Error::last_os_error();
            match err.kind() {
                io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted => continue,
                _ => {
                    tracing::warn!(error = %err, "netlink process connector read failed");
                    return;
                }
            }
        }
        pids.clear();
        parse_events(&buf[..read as usize], &mut pids);
        for pid in pids.iter().copied() {
            let Some(event) = spawn_event(pid) else {
                continue;
            };
            if out.blocking_send(event).is_err() {
                return;
            }
        }
    }
}

fn send_msg(fd: RawFd, bytes: &[u8]) -> io::Result<()> {
    let sent = unsafe { libc::send(fd, bytes.as_ptr().cast(), bytes.len(), 0) };
    if sent < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `nlmsghdr` + `cn_msg` + `enum proc_cn_mcast_op`, the subscription request.
fn build_listen() -> [u8; 40] {
    let mut buf = [0u8; 40];
    let len = 40u32;
    buf[0..4].copy_from_slice(&len.to_ne_bytes());
    buf[4..6].copy_from_slice(&(libc::NLMSG_DONE as u16).to_ne_bytes());
    buf[16..20].copy_from_slice(&CN_IDX_PROC.to_ne_bytes());
    buf[20..24].copy_from_slice(&CN_VAL_PROC.to_ne_bytes());
    buf[32..34].copy_from_slice(&(4u16).to_ne_bytes());
    buf[36..40].copy_from_slice(&PROC_CN_MCAST_LISTEN.to_ne_bytes());
    buf
}

/// Walks the netlink messages in `buf` and appends the pid of every exec.
fn parse_events(buf: &[u8], out: &mut Vec<u32>) {
    let mut offset = 0usize;
    while offset + NLMSG_HDR_LEN <= buf.len() {
        let len = read_u32(buf, offset) as usize;
        let msg_type = read_u16(buf, offset + 4);
        if len < NLMSG_HDR_LEN || offset + len > buf.len() {
            return;
        }
        if msg_type == libc::NLMSG_DONE as u16 {
            let payload = &buf[offset + NLMSG_HDR_LEN..offset + len];
            if let Some(pid) = parse_exec(payload) {
                out.push(pid);
            }
        }
        // NLMSG_ALIGN
        offset += (len + 3) & !3;
    }
}

fn parse_exec(payload: &[u8]) -> Option<u32> {
    if payload.len() < CN_MSG_HDR_LEN + PROC_EVENT_HDR_LEN + 8 {
        return None;
    }
    if read_u32(payload, 0) != CN_IDX_PROC || read_u32(payload, 4) != CN_VAL_PROC {
        return None;
    }
    let cn_len = read_u16(payload, 16) as usize;
    let data_len = cn_len.min(payload.len() - CN_MSG_HDR_LEN);
    let data = &payload[CN_MSG_HDR_LEN..CN_MSG_HDR_LEN + data_len];
    if data.len() < PROC_EVENT_HDR_LEN + 8 || read_u32(data, 0) != PROC_EVENT_EXEC {
        return None;
    }
    let tgid = read_u32(data, PROC_EVENT_HDR_LEN + 4);
    (tgid != 0).then_some(tgid)
}

/// Fills the fields the exec event does not carry from `/proc/<pid>`.
fn spawn_event(pid: u32) -> Option<SpawnEvent> {
    let process = procfs::process::Process::new(pid as i32).ok()?;
    let stat = process.stat().ok()?;
    let ticks = procfs::ticks_per_second();
    let start_time = procfs::boot_time_secs().ok()? + stat.starttime.checked_div(ticks)?;
    Some(SpawnEvent {
        pid,
        ppid: u32::try_from(stat.ppid).unwrap_or(0),
        start_time,
        name: stat.comm,
        exe: process
            .exe()
            .ok()
            .map(|path| path.to_string_lossy().into_owned()),
    })
}

fn read_u16(buf: &[u8], at: usize) -> u16 {
    u16::from_ne_bytes([buf[at], buf[at + 1]])
}

fn read_u32(buf: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}
