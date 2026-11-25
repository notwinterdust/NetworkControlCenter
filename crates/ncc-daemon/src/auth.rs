//! Peer authentication for the local IPC transport.
//!
//! On Unix a Unix domain socket reports `SO_PEERCRED`. On Windows the named
//! pipe is created with a DACL that lets only the system account and the
//! configured SIDs connect, so the OS enforces access; here we only record the
//! peer process id for logging.

#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(windows)]
use interprocess::local_socket::tokio::Stream as LocalStream;
#[cfg(windows)]
use interprocess::local_socket::traits::StreamCommon;

/// Identity of the process that opened the connection.
#[derive(Clone, Copy, Debug)]
pub struct PeerIdentity {
    /// Unix effective uid. Always 0 on Windows.
    pub uid: u32,
    /// Unix effective gid. Always 0 on Windows.
    pub gid: u32,
    pub pid: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("could not read peer credentials: {0}")]
    Credentials(#[source] std::io::Error),
    #[cfg(unix)]
    #[error("uid {0} is not allowed to connect")]
    Denied(u32),
}

/// Unix: the system account is always allowed; every other peer must be listed
/// in `allowed`. Windows: access is already enforced by the pipe DACL.
#[cfg(unix)]
pub fn check(stream: &UnixStream, allowed: &[String]) -> Result<PeerIdentity, AuthError> {
    let cred = stream.peer_cred().map_err(AuthError::Credentials)?;
    let uid = cred.uid();
    let permitted = uid == 0
        || allowed
            .iter()
            .filter_map(|value| parse_uid(value))
            .any(|it| it == uid);
    if !permitted {
        return Err(AuthError::Denied(uid));
    }
    Ok(PeerIdentity {
        uid,
        gid: cred.gid(),
        pid: cred.pid().map(|pid| pid as u32),
    })
}

#[cfg(windows)]
pub fn check(stream: &LocalStream, _allowed: &[String]) -> Result<PeerIdentity, AuthError> {
    let pid = stream.peer_creds().map_err(AuthError::Credentials)?.pid();
    Ok(PeerIdentity {
        uid: 0,
        gid: 0,
        pid,
    })
}

#[cfg(unix)]
fn parse_uid(value: &str) -> Option<u32> {
    value.trim().parse().ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::parse_uid;

    #[test]
    fn parses_numeric_uids() {
        assert_eq!(parse_uid("1000"), Some(1000));
        assert_eq!(parse_uid(" 0 "), Some(0));
        assert_eq!(parse_uid("not-a-uid"), None);
    }
}
