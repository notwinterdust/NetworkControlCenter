//! The `/proc` socket table: maps a captured packet's `(proto, local ip, local
//! port)` back to the pid that owns the socket.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

const FULL_REFRESH: Duration = Duration::from_secs(1);
/// A miss refresh is attempt-limited to 5 per second.
const MISS_REFRESH: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Debug, Default)]
pub struct ProcSocketTable {
    sock_to_inode: HashMap<(Proto, IpAddr, u16), u64>,
    inode_to_pid: HashMap<u64, u32>,
    last_full_refresh: Option<Instant>,
    last_miss_refresh: Option<Instant>,
}

impl ProcSocketTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Exact `(proto, ip, port)` first, then the unspecified address with the same
    /// port (listening TCP sockets and unconnected UDP sockets are bound to it).
    pub fn resolve(&self, proto: Proto, local_ip: IpAddr, local_port: u16) -> Option<u32> {
        let ip = normalize(local_ip);
        let inode = self
            .sock_to_inode
            .get(&(proto, ip, local_port))
            .or_else(|| self.sock_to_inode.get(&(proto, unspecified(ip), local_port)))
            .copied()?;
        self.inode_to_pid.get(&inode).copied()
    }

    /// Refresh sockets and inodes when the last full refresh is at least 1 s old.
    pub fn refresh_if_due(&mut self, now: Instant) {
        let due = self
            .last_full_refresh
            .is_none_or(|last| now.duration_since(last) >= FULL_REFRESH);
        if due {
            self.full_refresh(now);
        }
    }

    /// Refresh triggered by a resolve miss. Rate limited: at most 5 per second.
    pub fn refresh_on_miss(&mut self, now: Instant) {
        let allowed = self
            .last_miss_refresh
            .is_none_or(|last| now.duration_since(last) >= MISS_REFRESH);
        if !allowed {
            return;
        }
        self.last_miss_refresh = Some(now);
        self.full_refresh(now);
    }

    pub fn full_refresh(&mut self, now: Instant) {
        self.last_full_refresh = Some(now);
        self.refresh_sockets();
        self.refresh_inodes();
    }

    /// Parse `/proc/net/tcp`, `tcp6`, `udp` and `udp6` (inode 0 entries are skipped).
    pub fn refresh_sockets(&mut self) {
        let mut table: HashMap<(Proto, IpAddr, u16), u64> = HashMap::new();
        if let Ok(entries) = procfs::net::tcp() {
            insert_tcp(&mut table, Proto::Tcp, entries.iter().map(|e| (e.local_address, e.inode)));
        }
        if let Ok(entries) = procfs::net::tcp6() {
            insert_tcp(&mut table, Proto::Tcp, entries.iter().map(|e| (e.local_address, e.inode)));
        }
        if let Ok(entries) = procfs::net::udp() {
            insert_tcp(&mut table, Proto::Udp, entries.iter().map(|e| (e.local_address, e.inode)));
        }
        if let Ok(entries) = procfs::net::udp6() {
            insert_tcp(&mut table, Proto::Udp, entries.iter().map(|e| (e.local_address, e.inode)));
        }
        self.sock_to_inode = table;
    }

    /// Scan `/proc/<pid>/fd` for `socket:[inode]` links. Permission errors are ignored.
    pub fn refresh_inodes(&mut self) {
        let mut table: HashMap<u64, u32> = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            self.inode_to_pid = table;
            return;
        };
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                if let Ok(target) = std::fs::read_link(fd.path()) {
                    if let Some(inode) = parse_socket_inode(&target.to_string_lossy()) {
                        table.insert(inode, pid);
                    }
                }
            }
        }
        self.inode_to_pid = table;
    }
}

fn insert_tcp(
    table: &mut HashMap<(Proto, IpAddr, u16), u64>,
    proto: Proto,
    entries: impl Iterator<Item = (SocketAddr, u64)>,
) {
    for (address, inode) in entries {
        if inode == 0 {
            continue;
        }
        table.insert((proto, normalize(address.ip()), address.port()), inode);
    }
}

/// `"socket:[12345]"` -> `12345`.
fn parse_socket_inode(target: &str) -> Option<u64> {
    target.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

/// IPv4-mapped IPv6 addresses are folded into IPv4 so both `/proc/net/tcp` and
/// `/proc/net/tcp6` entries match the same key.
fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

fn unspecified(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    }
}
