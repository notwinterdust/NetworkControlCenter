//! Peer authentication for the local IPC transport.
//!
//! On Unix a Unix domain socket reports `SO_PEERCRED`. On Windows the named
//! pipe is created with a DACL that lets only the system account and the
//! configured SIDs connect, so the OS enforces access; here we only record the
//! peer process id for logging.

#[cfg(windows)]
use interprocess::local_socket::tokio::Stream as LocalStream;
#[cfg(windows)]
use interprocess::local_socket::traits::StreamCommon;
#[cfg(unix)]
use tokio::net::UnixStream;

/// Group names treated as the administrative group: `wheel` on Arch/CachyOS and
/// `sudo` on Debian/Ubuntu. A member of either may connect.
#[cfg(unix)]
const ADMIN_GROUP_NAMES: &[&str] = &["wheel", "sudo"];

/// Local account database files consulted for administrative-group membership.
#[cfg(unix)]
const GROUP_FILE: &str = "/etc/group";
#[cfg(unix)]
const PASSWD_FILE: &str = "/etc/passwd";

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
/// in `allowed` or belong to an administrative group. Windows: access is
/// already enforced by the pipe DACL.
#[cfg(unix)]
pub fn check(stream: &UnixStream, allowed: &[String]) -> Result<PeerIdentity, AuthError> {
    let cred = stream.peer_cred().map_err(AuthError::Credentials)?;
    let uid = cred.uid();
    let gid = cred.gid();
    let permitted = uid == 0
        || allowed
            .iter()
            .filter_map(|value| parse_uid(value))
            .any(|it| it == uid)
        || is_admin(uid, gid);
    if !permitted {
        return Err(AuthError::Denied(uid));
    }
    Ok(PeerIdentity {
        uid,
        gid,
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

/// True when `uid`, or its primary group `gid`, belongs to an administrative
/// group.
///
/// Membership is read from the local account database on every connection, so a
/// user added to `wheel` (or `sudo`) can connect without reinstalling the
/// helper.
#[cfg(unix)]
fn is_admin(uid: u32, gid: u32) -> bool {
    let groups = std::fs::read_to_string(GROUP_FILE).unwrap_or_default();
    let passwd = std::fs::read_to_string(PASSWD_FILE).unwrap_or_default();
    admin_membership(&groups, &passwd, uid, gid)
}

/// Pure form of [`is_admin`], split out so it can be tested without touching
/// the real account database.
#[cfg(unix)]
fn admin_membership(groups: &str, passwd: &str, uid: u32, gid: u32) -> bool {
    let admin: Vec<GroupEntry> = groups
        .lines()
        .filter_map(parse_group)
        .filter(|group| ADMIN_GROUP_NAMES.contains(&group.name.as_str()))
        .collect();
    if admin.iter().any(|group| group.gid == gid) {
        return true;
    }
    let Some(name) = passwd
        .lines()
        .filter_map(parse_passwd)
        .find_map(|user| (user.uid == uid).then_some(user.name))
    else {
        return false;
    };
    admin.iter().any(|group| group.members.contains(&name))
}

/// An `/etc/group` entry (`name:password:gid:member,member`).
#[cfg(unix)]
struct GroupEntry {
    name: String,
    gid: u32,
    members: Vec<String>,
}

#[cfg(unix)]
fn parse_group(line: &str) -> Option<GroupEntry> {
    let mut fields = line.split(':');
    let name = fields.next()?.trim();
    let _password = fields.next()?;
    let gid = fields.next()?.trim().parse().ok()?;
    let members = fields
        .next()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|member| !member.is_empty())
        .map(str::to_string)
        .collect();
    if name.is_empty() {
        return None;
    }
    Some(GroupEntry {
        name: name.to_string(),
        gid,
        members,
    })
}

/// An `/etc/passwd` entry (`name:password:uid:gid:...`).
#[cfg(unix)]
struct UserEntry {
    name: String,
    uid: u32,
}

#[cfg(unix)]
fn parse_passwd(line: &str) -> Option<UserEntry> {
    let mut fields = line.split(':');
    let name = fields.next()?.trim();
    let _password = fields.next()?;
    let uid = fields.next()?.trim().parse().ok()?;
    if name.is_empty() {
        return None;
    }
    Some(UserEntry {
        name: name.to_string(),
        uid,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const GROUPS: &str = "root:x:0:\n\
        wheel:x:10:alice,bob\n\
        sudo:x:27:carol\n\
        users:x:100:dave\n";
    const PASSWD: &str = "root:x:0:0::/root:/bin/bash\n\
        alice:x:1000:100::/home/alice:/bin/bash\n\
        erin:x:1001:10::/home/erin:/bin/bash\n\
        frank:x:1002:100::/home/frank:/bin/bash\n\
        carol:x:1003:100::/home/carol:/bin/bash\n";

    #[test]
    fn parses_numeric_uids() {
        assert_eq!(parse_uid("1000"), Some(1000));
        assert_eq!(parse_uid(" 0 "), Some(0));
        assert_eq!(parse_uid("not-a-uid"), None);
    }

    #[test]
    fn group_member_is_admin() {
        // alice (uid 1000) is listed in the wheel group.
        assert!(admin_membership(GROUPS, PASSWD, 1000, 100));
    }

    #[test]
    fn sudo_group_member_is_admin() {
        // carol (uid 1003) is listed in the sudo group.
        assert!(admin_membership(GROUPS, PASSWD, 1003, 100));
    }

    #[test]
    fn primary_group_member_is_admin() {
        // erin's primary group is wheel's gid even though she is not a member.
        assert!(admin_membership(GROUPS, PASSWD, 1001, 10));
    }

    #[test]
    fn ordinary_user_is_not_admin() {
        assert!(!admin_membership(GROUPS, PASSWD, 1002, 100));
    }

    #[test]
    fn unknown_account_is_not_admin() {
        assert!(!admin_membership(GROUPS, PASSWD, 4242, 100));
        assert!(!admin_membership("", "", 1000, 10));
    }
}
