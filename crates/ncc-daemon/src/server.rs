//! IPC listener: bind the local socket, authenticate peers, cap sessions and
//! spawn one [`Session`] per connection.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use ncc_core::EngineHandle;
use tokio::net::UnixListener;
use tokio::sync::{watch, Semaphore};

use crate::auth;
use crate::config::DaemonConfig;
use crate::session::Session;

/// The protocol allows at most four concurrent clients.
const MAX_SESSIONS: usize = 4;

pub struct IpcServer {
    handle: EngineHandle,
    cfg: DaemonConfig,
}

impl IpcServer {
    pub fn new(handle: EngineHandle, cfg: DaemonConfig) -> Self {
        Self { handle, cfg }
    }

    /// Serve until `shutdown` flips to `true` or its sender is dropped.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) -> Result<()> {
        let path = self.cfg.socket_path.clone();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("could not create {}", parent.display()))?;
            set_dir_mode(parent)?;
        }
        // A stale socket from a previous crash must be removed before bind.
        if path.exists() {
            std::fs::remove_file(&path)
                .with_context(|| format!("could not remove stale {}", path.display()))?;
        }
        let listener = UnixListener::bind(&path)
            .with_context(|| format!("could not bind {}", path.display()))?;
        set_socket_access(&path, &self.cfg.allowed_users)?;
        tracing::info!(path = %path.display(), "IPC server listening");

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
                    let (stream, _addr) = match accepted {
                        Ok(pair) => pair,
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
        if let Err(err) = std::fs::remove_file(&path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %err, "could not remove the socket");
            }
        }
        Ok(())
    }
}

fn set_dir_mode(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Root-only for zero or one allowed uid (the socket is chowned to that uid).
/// With several allowed users the socket is world-writable but every peer is
/// still authorized through `SO_PEERCRED`.
fn set_socket_access(path: &Path, allowed: &[String]) -> Result<()> {
    #[cfg(unix)]
    {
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
    }
    Ok(())
}
