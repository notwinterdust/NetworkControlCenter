//! One daemon session: framing, hello handshake, request dispatch and event
//! fan-out. Each request runs in its own task so a slow call cannot block the
//! rest of the session.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use ncc_core::EngineHandle;
use ncc_types::{
    AddExecutableRuleRequest, ApiError, BlockRequest, EngineEvent, ErrorCode, Frame, Hello,
    RuleIdRequest, SetGlobalBlockRequest, SetGlobalRateLimitRequest, SetInterfaceRequest,
    SetRuleEnabledRequest, SettingsPatch, UnblockRequest, Welcome, PROTOCOL_VERSION,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

use crate::auth::PeerIdentity;

const MAX_FRAME_LENGTH: usize = 4 * 1024 * 1024;
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Session {
    id: u32,
    peer: PeerIdentity,
}

impl Session {
    pub fn new(id: u32, peer: PeerIdentity) -> Self {
        Self { id, peer }
    }

    pub async fn run<S>(self, stream: S, handle: EngineHandle) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        tracing::debug!(
            session = self.id,
            uid = self.peer.uid,
            gid = self.peer.gid,
            pid = ?self.peer.pid,
            "session accepted"
        );
        let (read_half, write_half) = tokio::io::split(stream);
        let mut reader = FramedRead::new(read_half, codec());
        let mut writer = FramedWrite::new(write_half, codec());

        let first = match tokio::time::timeout(HELLO_TIMEOUT, reader.next()).await {
            Ok(Some(Ok(bytes))) => bytes,
            Ok(Some(Err(err))) => return Err(err).context("reading hello"),
            Ok(None) => return Ok(()),
            Err(_) => return Err(anyhow!("timed out waiting for hello")),
        };
        let frame = serde_json::from_slice::<Frame>(&first).context("decoding hello frame")?;
        let (id, method, params) = match frame {
            Frame::Request { id, method, params } => (id, method, params),
            _ => {
                tracing::warn!(session = self.id, "first frame is not a request");
                return Ok(());
            }
        };
        if method != "hello" {
            tracing::warn!(session = self.id, method, "request before hello");
            return Ok(());
        }
        let hello: Hello = serde_json::from_value(params).context("decoding Hello")?;

        let snapshot = handle
            .get_snapshot()
            .await
            .map_err(|err| anyhow!(err.to_string()))?;

        if hello.protocol_version != PROTOCOL_VERSION {
            let error = ApiError {
                code: ErrorCode::VersionMismatch,
                message: format!(
                    "helper protocol {} does not match app protocol {}",
                    hello.protocol_version, PROTOCOL_VERSION
                ),
                // The client uses this to fill `ConnectionState::VersionMismatch`.
                details: Some(hello.protocol_version.to_string()),
            };
            writer
                .send(frame_bytes(Frame::Response {
                    id,
                    result: None,
                    error: Some(error),
                })?)
                .await
                .context("sending version mismatch")?;
            return Ok(());
        }

        writer
            .send(frame_bytes(Frame::Response {
                id,
                result: Some(serde_json::to_value(Welcome {
                    protocol_version: PROTOCOL_VERSION,
                    daemon: snapshot.daemon,
                })?),
                error: None,
            })?)
            .await
            .context("sending welcome")?;

        let (tx, rx) = mpsc::channel::<Frame>(64);
        let writer_task = tokio::spawn(writer_loop(writer, rx));
        let event_task = spawn_event_forwarder(handle.clone(), tx.clone());

        let mut requests = JoinSet::new();
        while let Some(next) = reader.next().await {
            let bytes = match next {
                Ok(bytes) => bytes,
                Err(err) => {
                    tracing::debug!(session = self.id, error = %err, "session read failed");
                    break;
                }
            };
            let frame = match serde_json::from_slice::<Frame>(&bytes) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(session = self.id, error = %err, "invalid frame; closing");
                    break;
                }
            };
            match frame {
                Frame::Request { id, method, params } => {
                    let tx = tx.clone();
                    let handle = handle.clone();
                    requests.spawn(async move {
                        let response = match dispatch(&method, params, &handle).await {
                            Ok(result) => Frame::Response {
                                id,
                                result,
                                error: None,
                            },
                            Err(error) => Frame::Response {
                                id,
                                result: None,
                                error: Some(error),
                            },
                        };
                        // Response frames must never be dropped.
                        let _ = tx.send(response).await;
                    });
                }
                Frame::Response { .. } => {
                    tracing::warn!(session = self.id, "unexpected response from client");
                }
                Frame::Event { .. } => {
                    tracing::warn!(session = self.id, "unexpected event from client");
                }
            }
        }

        drop(tx);
        requests.abort_all();
        event_task.abort();
        let _ = writer_task.await;
        Ok(())
    }
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(MAX_FRAME_LENGTH)
        .new_codec()
}

fn frame_bytes(frame: Frame) -> Result<Bytes> {
    Ok(Bytes::from(serde_json::to_vec(&frame)?))
}

async fn writer_loop<W>(
    mut writer: FramedWrite<W, LengthDelimitedCodec>,
    mut rx: mpsc::Receiver<Frame>,
) where
    W: AsyncWrite + Unpin,
{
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

fn spawn_event_forwarder(
    handle: EngineHandle,
    tx: mpsc::Sender<Frame>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut events = handle.subscribe();
        loop {
            match events.recv().await {
                Ok(event) => {
                    // Events are lossy when the client cannot keep up.
                    let _ = tx.try_send(Frame::Event { event });
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if let Ok(snapshot) = handle.get_snapshot().await {
                        let _ = tx.try_send(Frame::Event {
                            event: EngineEvent::State { snapshot },
                        });
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

async fn dispatch(
    method: &str,
    params: Value,
    handle: &EngineHandle,
) -> Result<Option<Value>, ApiError> {
    Ok(match method {
        "get_snapshot" => Some(json(
            handle.get_snapshot().await.map_err(|err| err.to_api())?,
        )?),
        "block_processes" => {
            let request: BlockRequest = decode(params)?;
            Some(json(
                handle
                    .block_processes(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "unblock_processes" => {
            let request: UnblockRequest = decode(params)?;
            Some(json(
                handle
                    .unblock_processes(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "add_executable_rule" => {
            let request: AddExecutableRuleRequest = decode(params)?;
            Some(json(
                handle
                    .add_executable_rule(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "remove_rule" => {
            let request: RuleIdRequest = decode(params)?;
            handle
                .remove_rule(request.id)
                .await
                .map_err(|err| err.to_api())?;
            None
        }
        "set_rule_enabled" => {
            let request: SetRuleEnabledRequest = decode(params)?;
            Some(json(
                handle
                    .set_rule_enabled(request.id, request.enabled)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "set_global_block" => {
            let request: SetGlobalBlockRequest = decode(params)?;
            Some(json(
                handle
                    .set_global_block(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "confirm_global" => Some(json(
            handle.confirm_global().await.map_err(|err| err.to_api())?,
        )?),
        "set_interface" => {
            let request: SetInterfaceRequest = decode(params)?;
            Some(json(
                handle
                    .set_interface(request.selection)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "update_settings" => {
            let request: SettingsPatch = decode(params)?;
            Some(json(
                handle
                    .update_settings(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "set_global_rate_limit" => {
            let request: SetGlobalRateLimitRequest = decode(params)?;
            Some(json(
                handle
                    .set_global_rate_limit(request)
                    .await
                    .map_err(|err| err.to_api())?,
            )?)
        }
        "list_interfaces" => Some(json(
            handle.list_interfaces().await.map_err(|err| err.to_api())?,
        )?),
        "reset_enforcement" => {
            handle
                .reset_enforcement()
                .await
                .map_err(|err| err.to_api())?;
            None
        }
        "hello" => {
            return Err(invalid("hello has already completed"));
        }
        other => {
            return Err(invalid(format!("unknown method: {other}")));
        }
    })
}

fn decode<T: DeserializeOwned>(params: Value) -> Result<T, ApiError> {
    serde_json::from_value(params).map_err(|err| invalid(format!("invalid params: {err}")))
}

fn json<T: serde::Serialize>(value: T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|err| ApiError {
        code: ErrorCode::Internal,
        message: format!("could not encode response: {err}"),
        details: None,
    })
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError {
        code: ErrorCode::InvalidArgument,
        message: message.into(),
        details: None,
    }
}
