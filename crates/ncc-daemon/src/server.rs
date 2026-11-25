//! IPC listener: bind the local socket, authenticate peers, cap sessions and
//! spawn one [`Session`] per connection.
//!
//! Unix uses a Unix domain socket; Windows uses a named pipe whose DACL is
//! built from `DaemonConfig.allowed_users`.

use std::sync::Arc;

use ncc_core::EngineHandle;
use tokio::sync::{watch, Semaphore};

use crate::auth;
use crate::config::DaemonConfig;
use crate::session::Session;

/// The protocol allows at most four concurrent clients.
const MAX_SESSIONS: usize = 4;

#[cfg(unix)]
type Conn = tokio::net::UnixStream;
#[cfg(windows)]
type Conn = interprocess::local_socket::tokio::Stream;

pub struct IpcServer {
    handle: EngineHandle,
    cfg: DaemonConfig,
}

impl IpcServer {
    pub fn new(handle: EngineHandle, cfg: DaemonConfig) -> Self {
        Self { handle, cfg }
    }

    /// Serve until `shutdown` flips to `true` or its sender is dropped.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) -> anyhow::Result<()> {
        let listener = bind(&self.cfg)?;
        tracing::info!(name = %self.cfg.socket_path.display(), "IPC server listening");

        let permits = Arc::new(Semaphore::new(MAX_SESSIONS));
        let mut sessions = tokio::task::JoinSet::new();
        let mut next_id = 0u32;

        loop {
            while sessions.try_join_next().is_some() {}

            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let stream = match accepted {
                        Ok(stream) => stream,
                        Err(err) => {
                            tracing::warn!(error = %err, "accept failed");
                            continue;
                        }
                    };
                    let peer = match auth::check(&stream, &self.cfg.allowed_users) {
                        Ok(peer) => peer,
                        Err(err) => {
                            tracing::warn!(error = %err, "rejected peer");
                            drop(stream);
                            continue;
                        }
                    };
                    let permit = match permits.clone().try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_) => {
                            tracing::warn!(uid = peer.uid, "too many sessions; closing new peer");
                            drop(stream);
                            continue;
                        }
                    };
                    next_id = next_id.wrapping_add(1);
                    let session = Session::new(next_id, peer);
                    let handle = self.handle.clone();
                    sessions.spawn(async move {
                        let _permit = permit;
                        tracing::debug!(session = next_id, uid = peer.uid, pid = ?peer.pid, "session started");
                        if let Err(err) = session.run(stream, handle).await {
                            tracing::debug!(session = next_id, error = %err, "session ended");
                        }
                    });
                }
            }
        }

        sessions.abort_all();
        drop(listener);
        cleanup_socket(&self.cfg);
        Ok(())
    }
}

/// Unix: bind a Unix domain socket with root-only permissions.
#[cfg(unix)]
fn bind(cfg: &DaemonConfig) -> anyhow::Result<Listener> {
    use anyhow::Context;
    use tokio::net::UnixListener;

    let path = &cfg.socket_path;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
        set_dir_mode(parent)?;
    }
    // A stale socket from a previous crash must be removed before bind.
    if path.exists() {
        std::fs::remove_file(path)
            .with_context(|| format!("could not remove stale {}", path.display()))?;
    }
    let listener =
        UnixListener::bind(path).with_context(|| format!("could not bind {}", path.display()))?;
    set_socket_access(path, &cfg.allowed_users)?;
    Ok(Listener::Unix(listener))
}

/// Windows: create a named pipe listener restricted by a DACL.
#[cfg(windows)]
fn bind(cfg: &DaemonConfig) -> anyhow::Result<Listener> {
    use anyhow::Context;
    use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use widestring::U16CString;

    let name = cfg
        .socket_path
        .to_str()
        .context("the pipe name is not valid UTF-8")?
        .to_ns_name::<GenericNamespaced>()
        .context("invalid pipe name")?;
    let sddl = security_descriptor_sddl(&cfg.allowed_users);
    let sddl = U16CString::from_str(&sddl).context("could not encode the pipe DACL")?;
    let descriptor =
        SecurityDescriptor::deserialize(&sddl).context("could not build the pipe DACL")?;
    let listener = ListenerOptions::new()
        .name(name)
        .security_descriptor(descriptor)
        .create_tokio()
        .context("could not create the named pipe")?;
    Ok(Listener::Pipe(listener))
}

/// Build the SDDL for the pipe DACL: the system account plus every allowed SID
/// get full access. With no allowed SIDs only the system account may connect,
/// mirroring the Unix "root only" default.
#[cfg(windows)]
fn security_descriptor_sddl(allowed: &[String]) -> String {
    let mut sddl = String::from("D:P(A;;GA;;;SY)");
    for sid in allowed {
        let sid = sid.trim();
        if !sid.is_empty() {
            sddl.push_str(&format!("(A;;GA;;;{sid})"));
        }
    }
    sddl
}

enum Listener {
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
    #[cfg(windows)]
    Pipe(interprocess::local_socket::tokio::Listener),
}

impl Listener {
    #[cfg(unix)]
    async fn accept(&self) -> std::io::Result<Conn> {
        match self {
            Listener::Unix(listener) => listener.accept().await.map(|(stream, _)| stream),
        }
    }

    #[cfg(windows)]
    async fn accept(&self) -> std::io::Result<Conn> {
        use interprocess::local_socket::traits::tokio::Listener as _;
        match self {
            Listener::Pipe(listener) => listener.accept().await,
        }
    }
}

#[cfg(unix)]
fn cleanup_socket(cfg: &DaemonConfig) {
    if let Err(err) = std::fs::remove_file(&cfg.socket_path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, "could not remove the socket");
        }
    }
}

#[cfg(windows)]
fn cleanup_socket(_cfg: &DaemonConfig) {}

#[cfg(unix)]
fn set_dir_mode(path: &std::path::Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Root-only for zero or one allowed uid (the socket is chowned to that uid).
/// With several allowed users the socket is world-writable but every peer is
/// still authorized through `SO_PEERCRED`.
#[cfg(unix)]
fn set_socket_access(path: &std::path::Path, allowed: &[String]) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::unix::fs::PermissionsExt;

    let uids: Vec<u32> = allowed
        .iter()
        .filter_map(|it| it.trim().parse().ok())
        .collect();
    let mode = if uids.len() > 1 { 0o666 } else { 0o600 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    if let Some(uid) = uids.first() {
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: `c_path` is a valid NUL-terminated string and `chown` does not
        // retain the pointer after returning.
        let rc = unsafe { libc::chown(c_path.as_ptr(), *uid, u32::MAX) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error()).context("chown socket");
        }
    }
    Ok(())
}
