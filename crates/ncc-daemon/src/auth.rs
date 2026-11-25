//! Peer authentication for Unix domain sockets: `SO_PEERCRED`.

use tokio::net::UnixStream;

/// Identity of the process that opened the socket.
#[derive(Clone, Copy, Debug)]
pub struct PeerIdentity {
    pub uid: u32,
    pub gid: u32,
    pub pid: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("could not read peer credentials: {0}")]
    Credentials(#[source] std::io::Error),
    #[error("uid {0} is not allowed to connect")]
    Denied(u32),
}

/// Root is always allowed; every other peer must be listed in `allowed`.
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

fn parse_uid(value: &str) -> Option<u32> {
    value.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::parse_uid;

    #[test]
    fn parses_numeric_uids() {
        assert_eq!(parse_uid("1000"), Some(1000));
        assert_eq!(parse_uid(" 0 "), Some(0));
        assert_eq!(parse_uid("not-a-uid"), None);
    }
}
