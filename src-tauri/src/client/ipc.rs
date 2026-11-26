//! `IpcEngineClient`: the production client that talks to the privileged helper
//! over a Unix domain socket with length-prefixed JSON frames.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use ncc_types::{
    AddExecutableRuleRequest, ApiError, BatchResult, BlockRequest, ConnectionState, EngineEvent,
    ErrorCode, Frame, GlobalStatus, Hello, InterfaceInfo, InterfaceSelection, Rule, RuleId,
    SetGlobalBlockRequest, SetGlobalRateLimitRequest, Settings, SettingsPatch, Snapshot,
    UnblockRequest, Welcome, PROTOCOL_VERSION,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Mutex};
use tokio::task::JoinHandle;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

use super::EngineClient;

const MAX_FRAME_LENGTH: usize = 4 * 1024 * 1024;
const SILENCE_TIMEOUT: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Default local-socket name when running against the installed service.
///
/// On Unix this is the Unix domain socket path; on Windows it is the named pipe
/// name (`GenericNamespaced` prepends `\\.\pipe\`).
#[cfg(unix)]
const DEFAULT_SOCKET_PATH: &str = "/run/ncc/daemon.sock";
#[cfg(windows)]
const DEFAULT_SOCKET_PATH: &str = "ncc-daemon";

/// World-readable daemon config used to pre-check the allowed users on Unix.
#[cfg(unix)]
const CONFIG_PATH: &str = "/etc/ncc/daemon.toml";

/// The connected transport: a Unix domain socket or a Windows named pipe.
#[cfg(unix)]
type Conn = tokio::net::UnixStream;
#[cfg(windows)]
type Conn = interprocess::local_socket::tokio::Stream;

type Pending = oneshot::Sender<Result<Option<Value>, ApiError>>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectError {
    #[error("this user is not allowed to talk to the helper")]
    AuthDenied,
    #[error("helper protocol {0} does not match app protocol {PROTOCOL_VERSION}")]
    VersionMismatch(u32),
    #[error("{0}")]
    Io(String),
    #[error("connecting to the helper timed out")]
    Timeout,
}

struct ClientConn {
    tx: mpsc::Sender<Frame>,
    writer: JoinHandle<()>,
    reader: JoinHandle<()>,
}

struct Inner {
    socket_path: PathBuf,
    conn: Mutex<Option<ClientConn>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
    events: broadcast::Sender<EngineEvent>,
    state_tx: watch::Sender<ConnectionState>,
}

/// Production [`EngineClient`] backed by the daemon IPC protocol.
#[derive(Clone)]
pub struct IpcEngineClient {
    inner: Arc<Inner>,
}

impl IpcEngineClient {
    pub fn new() -> Self {
        Self::with_socket_path(default_socket_path())
    }

    pub fn with_socket_path(path: impl Into<PathBuf>) -> Self {
        let (events, _) = broadcast::channel(16);
        let (state_tx, _) = watch::channel(ConnectionState::Connecting);
        Self {
            inner: Arc::new(Inner {
                socket_path: path.into(),
                conn: Mutex::new(None),
                next_id: AtomicU64::new(1),
                pending: Mutex::new(HashMap::new()),
                events,
                state_tx,
            }),
        }
    }

    /// Connect and complete the `hello` handshake. The supervisor owns retries.
    pub async fn connect_once(&self) -> Result<Welcome, ConnectError> {
        self.inner.close_from_caller().await;

        // A custom socket path means a development daemon; skip the config check.
        if self.inner.socket_path == Path::new(DEFAULT_SOCKET_PATH) && !local_user_allowed() {
            self.set_state(ConnectionState::AuthDenied);
            return Err(ConnectError::AuthDenied);
        }

        let stream =
            match tokio::time::timeout(CONNECT_TIMEOUT, connect(&self.inner.socket_path)).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(err)) => {
                    self.set_state(ConnectionState::Disconnected);
                    return Err(ConnectError::Io(err.to_string()));
                }
                Err(_) => {
                    self.set_state(ConnectionState::Disconnected);
                    return Err(ConnectError::Timeout);
                }
            };

        self.set_state(ConnectionState::Connecting);
        let (read_half, write_half) = tokio::io::split(stream);
        let (tx, rx) = mpsc::channel::<Frame>(64);
        let writer = tokio::spawn(writer_loop(write_half, rx));
        let reader = tokio::spawn(reader_loop(self.inner.clone(), read_half));
        {
            let mut slot = self.inner.conn.lock().await;
            *slot = Some(ClientConn { tx, writer, reader });
        }

        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            client_kind: "tauri-app".to_string(),
        };
        let params = match serde_json::to_value(hello) {
            Ok(params) => params,
            Err(err) => {
                self.inner.close_from_caller().await;
                self.set_state(ConnectionState::Disconnected);
                return Err(ConnectError::Io(err.to_string()));
            }
        };

        let welcome: Welcome = match self.call("hello", params).await {
            Ok(welcome) => welcome,
            Err(err) => {
                self.inner.close_from_caller().await;
                let result = match err.code {
                    ErrorCode::VersionMismatch => {
                        let daemon = err
                            .details
                            .as_deref()
                            .and_then(|value| value.parse::<u32>().ok())
                            .unwrap_or(0);
                        self.set_state(ConnectionState::VersionMismatch {
                            daemon_protocol: daemon,
                            app_protocol: PROTOCOL_VERSION,
                        });
                        ConnectError::VersionMismatch(daemon)
                    }
                    ErrorCode::PermissionDenied => {
                        self.set_state(ConnectionState::AuthDenied);
                        ConnectError::AuthDenied
                    }
                    _ => {
                        self.set_state(ConnectionState::Disconnected);
                        ConnectError::Io(err.message)
                    }
                };
                return Err(result);
            }
        };

        if welcome.protocol_version != PROTOCOL_VERSION {
            self.inner.close_from_caller().await;
            self.set_state(ConnectionState::VersionMismatch {
                daemon_protocol: welcome.protocol_version,
                app_protocol: PROTOCOL_VERSION,
            });
            return Err(ConnectError::VersionMismatch(welcome.protocol_version));
        }

        self.set_state(ConnectionState::Connected);
        Ok(welcome)
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, ApiError> {
        let tx = {
            let conn = self.inner.conn.lock().await;
            conn.as_ref().map(|conn| conn.tx.clone())
        }
        .ok_or_else(disconnected)?;

        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, reply_tx);

        let request = Frame::Request {
            id,
            method: method.to_string(),
            params,
        };
        if tx.send(request).await.is_err() {
            self.inner.pending.lock().await.remove(&id);
            return Err(disconnected());
        }

        match tokio::time::timeout(CALL_TIMEOUT, reply_rx).await {
            Ok(Ok(Ok(result))) => {
                serde_json::from_value(result.unwrap_or(Value::Null)).map_err(|err| ApiError {
                    code: ErrorCode::Internal,
                    message: format!("could not decode the helper response: {err}"),
                    details: None,
                })
            }
            Ok(Ok(Err(err))) => Err(err),
            Ok(Err(_)) => Err(disconnected()),
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                self.inner.close_from_caller().await;
                self.set_state(ConnectionState::Disconnected);
                Err(disconnected())
            }
        }
    }

    pub(crate) fn set_state(&self, state: ConnectionState) {
        self.inner.state_tx.send_if_modified(|current| {
            if *current == state {
                false
            } else {
                *current = state;
                true
            }
        });
    }
}

impl Default for IpcEngineClient {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl EngineClient for IpcEngineClient {
    async fn get_snapshot(&self) -> Result<Snapshot, ApiError> {
        self.call("get_snapshot", Value::Null).await
    }

    async fn block_processes(&self, request: BlockRequest) -> Result<BatchResult, ApiError> {
        self.call("block_processes", params(request)?).await
    }

    async fn unblock_processes(&self, request: UnblockRequest) -> Result<BatchResult, ApiError> {
        self.call("unblock_processes", params(request)?).await
    }

    async fn add_executable_rule(
        &self,
        request: AddExecutableRuleRequest,
    ) -> Result<Rule, ApiError> {
        self.call("add_executable_rule", params(request)?).await
    }

    async fn remove_rule(&self, id: RuleId) -> Result<(), ApiError> {
        self.call("remove_rule", params(ncc_types::RuleIdRequest { id })?)
            .await
    }

    async fn set_rule_enabled(&self, id: RuleId, enabled: bool) -> Result<Rule, ApiError> {
        self.call(
            "set_rule_enabled",
            params(ncc_types::SetRuleEnabledRequest { id, enabled })?,
        )
        .await
    }

    async fn set_global_block(
        &self,
        request: SetGlobalBlockRequest,
    ) -> Result<GlobalStatus, ApiError> {
        self.call("set_global_block", params(request)?).await
    }

    async fn confirm_global(&self) -> Result<GlobalStatus, ApiError> {
        self.call("confirm_global", Value::Null).await
    }

    async fn set_interface(&self, selection: InterfaceSelection) -> Result<Settings, ApiError> {
        self.call(
            "set_interface",
            params(ncc_types::SetInterfaceRequest { selection })?,
        )
        .await
    }

    async fn update_settings(&self, patch: SettingsPatch) -> Result<Settings, ApiError> {
        self.call("update_settings", params(patch)?).await
    }

    async fn set_global_rate_limit(
        &self,
        request: SetGlobalRateLimitRequest,
    ) -> Result<Settings, ApiError> {
        self.call("set_global_rate_limit", params(request)?).await
    }

    async fn list_interfaces(&self) -> Result<Vec<InterfaceInfo>, ApiError> {
        self.call("list_interfaces", Value::Null).await
    }

    async fn reset_enforcement(&self) -> Result<(), ApiError> {
        self.call("reset_enforcement", Value::Null).await
    }

    fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.inner.events.subscribe()
    }

    fn connection(&self) -> watch::Receiver<ConnectionState> {
        self.inner.state_tx.subscribe()
    }
}

impl Inner {
    /// The reader detected EOF/IO/silence. Drop the link but do not abort the
    /// reader task (it is the caller).
    async fn link_lost(&self) {
        let mut conn = self.conn.lock().await;
        if let Some(conn) = conn.take() {
            conn.writer.abort();
        }
        drop(conn);
        self.fail_pending().await;
        let state = self.state_tx.borrow().clone();
        if matches!(
            state,
            ConnectionState::Connecting | ConnectionState::Connected
        ) {
            self.set_state(ConnectionState::Disconnected);
        }
    }

    /// Called outside the reader task: tear down both halves.
    async fn close_from_caller(&self) {
        let mut conn = self.conn.lock().await;
        if let Some(conn) = conn.take() {
            conn.writer.abort();
            conn.reader.abort();
        }
        drop(conn);
        self.fail_pending().await;
    }

    async fn fail_pending(&self) {
        let mut pending = self.pending.lock().await;
        for (_, reply) in pending.drain() {
            let _ = reply.send(Err(disconnected()));
        }
    }

    fn set_state(&self, state: ConnectionState) {
        self.state_tx.send_if_modified(|current| {
            if *current == state {
                false
            } else {
                *current = state;
                true
            }
        });
    }
}

async fn writer_loop<W>(write_half: W, mut rx: mpsc::Receiver<Frame>)
where
    W: AsyncWrite + Unpin,
{
    let mut writer = FramedWrite::new(write_half, codec());
    while let Some(frame) = rx.recv().await {
        let bytes = match serde_json::to_vec(&frame) {
            Ok(bytes) => Bytes::from(bytes),
            Err(err) => {
                tracing::error!(error = %err, "could not encode frame");
                continue;
            }
        };
        if writer.send(bytes).await.is_err() {
            break;
        }
    }
}

async fn reader_loop<R>(inner: Arc<Inner>, read_half: R)
where
    R: AsyncRead + Unpin,
{
    let mut reader = FramedRead::new(read_half, codec());
    loop {
        let next = match tokio::time::timeout(SILENCE_TIMEOUT, reader.next()).await {
            Ok(next) => next,
            Err(_) => {
                tracing::debug!("helper link silent for 10 s; closing");
                break;
            }
        };
        let bytes = match next {
            Some(Ok(bytes)) => bytes,
            Some(Err(err)) => {
                tracing::debug!(error = %err, "helper link read failed");
                break;
            }
            None => break,
        };
        let frame = match serde_json::from_slice::<Frame>(&bytes) {
            Ok(frame) => frame,
            Err(err) => {
                tracing::warn!(error = %err, "invalid frame from helper; closing");
                break;
            }
        };
        match frame {
            Frame::Response { id, result, error } => {
                if let Some(reply) = inner.pending.lock().await.remove(&id) {
                    let outcome = match (result, error) {
                        (_, Some(err)) => Err(err),
                        (result, None) => Ok(result),
                    };
                    let _ = reply.send(outcome);
                }
            }
            Frame::Event { event } => {
                let _ = inner.events.send(event);
            }
            Frame::Request { .. } => {
                tracing::warn!("helper sent a request; ignoring");
            }
        }
    }
    inner.link_lost().await;
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(MAX_FRAME_LENGTH)
        .new_codec()
}

fn params<T: serde::Serialize>(value: T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|err| ApiError {
        code: ErrorCode::Internal,
        message: format!("could not encode the request: {err}"),
        details: None,
    })
}

fn disconnected() -> ApiError {
    ApiError {
        code: ErrorCode::Disconnected,
        message: "not connected to the helper".to_string(),
        details: None,
    }
}

fn default_socket_path() -> PathBuf {
    std::env::var_os("NCC_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET_PATH))
}

/// Connect to the helper over the platform local socket.
#[cfg(unix)]
async fn connect(socket_path: &Path) -> std::io::Result<Conn> {
    Conn::connect(socket_path).await
}

/// Windows: connect to the daemon's named pipe. `GenericNamespaced` prepends
/// `\\.\pipe\` to the plain name.
#[cfg(windows)]
async fn connect(socket_path: &Path) -> std::io::Result<Conn> {
    use interprocess::local_socket::traits::tokio::Stream as _;
    use interprocess::local_socket::{GenericNamespaced, ToNsName};

    let name = socket_path
        .to_str()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the pipe name is not valid UTF-8",
            )
        })?
        .to_ns_name::<GenericNamespaced>()?;
    Conn::connect(name).await
}

/// The daemon refuses peers that are neither listed in `daemon.toml` nor
/// members of an administrative group. Mirroring that decision locally turns an
/// immediate EOF into `AuthDenied`.
#[cfg(unix)]
fn local_user_allowed() -> bool {
    // SAFETY: `getuid` takes no arguments and has no failure mode.
    let uid = unsafe { libc::getuid() };
    if uid == 0 || listed_in_config(uid) {
        return true;
    }
    // SAFETY: `getgid` takes no arguments and has no failure mode.
    let gid = unsafe { libc::getgid() };
    is_admin(uid, gid)
}

/// Whether `uid` is listed in the world-readable `daemon.toml`.
#[cfg(unix)]
fn listed_in_config(uid: u32) -> bool {
    let Ok(text) = std::fs::read_to_string(Path::new(CONFIG_PATH)) else {
        return false;
    };
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        allowed_users: Vec<String>,
    }
    let Ok(file) = toml::from_str::<File>(&text) else {
        // Let the daemon decide if the file cannot be parsed here.
        return true;
    };
    file.allowed_users
        .iter()
        .any(|value| value.trim() == uid.to_string())
}

/// Group names the daemon treats as administrative: `wheel` on Arch/CachyOS and
/// `sudo` on Debian/Ubuntu.
#[cfg(unix)]
const ADMIN_GROUPS: &[&str] = &["wheel", "sudo"];

/// Whether the local user `uid` (with primary group `gid`) belongs to an
/// administrative group, read from the local account database so that the check
/// matches the daemon's.
#[cfg(unix)]
fn is_admin(uid: u32, gid: u32) -> bool {
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    let admin: Vec<(u32, Vec<String>)> = groups
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?.trim();
            fields.next()?;
            let group_gid: u32 = fields.next()?.trim().parse().ok()?;
            if !ADMIN_GROUPS.contains(&name) {
                return None;
            }
            let members = fields
                .next()
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|member| !member.is_empty())
                .map(str::to_string)
                .collect();
            Some((group_gid, members))
        })
        .collect();
    if admin.iter().any(|(group_gid, _)| *group_gid == gid) {
        return true;
    }
    match current_user_name(uid) {
        Some(name) => admin.iter().any(|(_, members)| members.contains(&name)),
        None => false,
    }
}

/// Resolve `uid` to its login name from `/etc/passwd`.
#[cfg(unix)]
fn current_user_name(uid: u32) -> Option<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?.trim();
        fields.next()?;
        let entry_uid: u32 = fields.next()?.trim().parse().ok()?;
        (entry_uid == uid).then_some(name.to_string())
    })
}

/// The named-pipe DACL is enforced by the OS, so there is nothing to pre-check:
/// the connect either succeeds or fails with `PermissionDenied`.
#[cfg(windows)]
fn local_user_allowed() -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use ncc_types::{DaemonInfo, InterfaceInfo};
    use tokio::net::unix::OwnedReadHalf;
    use tokio::net::UnixListener;
    use tokio_util::codec::{FramedRead, FramedWrite};

    use super::*;

    #[tokio::test]
    async fn connects_handshakes_and_calls() {
        let dir = std::env::temp_dir().join(format!(
            "ncc-ipc-client-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let socket = dir.join("daemon.sock");
        let listener = UnixListener::bind(&socket).expect("bind");

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let (read_half, write_half) = stream.into_split();
            let mut reader = FramedRead::new(read_half, codec());
            let mut writer = FramedWrite::new(write_half, codec());
            writer
                .send(Bytes::from(
                    serde_json::to_vec(&answer(&mut reader, 1, "hello").await).expect("welcome"),
                ))
                .await
                .expect("send welcome");
            writer
                .send(Bytes::from(
                    serde_json::to_vec(&answer(&mut reader, 2, "list_interfaces").await)
                        .expect("interfaces"),
                ))
                .await
                .expect("send interfaces");
        });

        let client = IpcEngineClient::with_socket_path(&socket);
        let welcome = client.connect_once().await.expect("connect");
        assert_eq!(welcome.protocol_version, PROTOCOL_VERSION);
        assert_eq!(client.list_interfaces().await.expect("interfaces"), vec![]);

        server.await.expect("server join");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn answer(
        reader: &mut FramedRead<OwnedReadHalf, LengthDelimitedCodec>,
        id: u64,
        method: &str,
    ) -> Frame {
        let bytes = reader.next().await.expect("frame").expect("read frame");
        match serde_json::from_slice::<Frame>(&bytes).expect("decode") {
            Frame::Request {
                id: got,
                method: got_method,
                params,
            } => {
                assert_eq!(got, id);
                assert_eq!(got_method, method);
                match method {
                    "hello" => {
                        let hello: Hello = serde_json::from_value(params).expect("hello");
                        assert_eq!(hello.protocol_version, PROTOCOL_VERSION);
                        Frame::Response {
                            id,
                            result: Some(
                                serde_json::to_value(Welcome {
                                    protocol_version: PROTOCOL_VERSION,
                                    daemon: DaemonInfo {
                                        version: "test".to_string(),
                                        protocol_version: PROTOCOL_VERSION,
                                        os: "linux".to_string(),
                                        started_at_ms: 0,
                                        mode: "daemon".to_string(),
                                    },
                                })
                                .expect("welcome"),
                            ),
                            error: None,
                        }
                    }
                    _ => Frame::Response {
                        id,
                        result: Some(
                            serde_json::to_value(Vec::<InterfaceInfo>::new()).expect("interfaces"),
                        ),
                        error: None,
                    },
                }
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }
}
