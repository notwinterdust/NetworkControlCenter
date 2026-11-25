//! End-to-end checks for the local IPC framing and dispatch table.

use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use ncc_core::testing::FakePlatform;
use ncc_core::{DataPaths, EngineConfig, HostMode};
use ncc_types::{ErrorCode, Frame, Hello, Snapshot, Welcome, PROTOCOL_VERSION};
use serde_json::Value;
use tokio::net::UnixStream;
use tokio::sync::watch;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

use crate::config::DaemonConfig;
use crate::server::IpcServer;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ncc-daemon-test-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Reader = FramedRead<tokio::net::unix::OwnedReadHalf, LengthDelimitedCodec>;
type Writer = FramedWrite<tokio::net::unix::OwnedWriteHalf, LengthDelimitedCodec>;

#[tokio::test]
async fn hello_then_snapshot_and_unknown_method() {
    let dir = TempDir::new();
    let socket = dir.path().join("daemon.sock");
    let fake = FakePlatform::pid_granularity();
    let engine_cfg = EngineConfig {
        mode: HostMode::Daemon,
        own_pid: std::process::id(),
        protected_images: Vec::new(),
        data: DataPaths::new(dir.path().join("data")),
    };
    let (handle, join) = ncc_core::spawn_engine(engine_cfg, fake.platform())
        .await
        .expect("engine starts");

    let cfg = DaemonConfig {
        socket_path: socket.clone(),
        allowed_users: vec![current_uid().to_string()],
        log_level: "info".to_string(),
    };
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let server = tokio::spawn({
        let handle = handle.clone();
        async move { IpcServer::new(handle, cfg).run(shutdown_rx).await }
    });

    wait_for_socket(&socket).await;
    let stream = UnixStream::connect(&socket).await.expect("connect");
    let (read_half, write_half) = stream.into_split();
    let mut reader: Reader = FramedRead::new(read_half, codec());
    let mut writer: Writer = FramedWrite::new(write_half, codec());

    send(
        &mut writer,
        Frame::Request {
            id: 1,
            method: "hello".to_string(),
            params: serde_json::to_value(Hello {
                protocol_version: PROTOCOL_VERSION,
                client_version: "test".to_string(),
                client_kind: "tauri-app".to_string(),
            })
            .expect("hello"),
        },
    )
    .await;
    let welcome: Welcome =
        serde_json::from_value(read_response(&mut reader, 1).await.expect("welcome result"))
            .expect("decode welcome");
    assert_eq!(welcome.protocol_version, PROTOCOL_VERSION);

    send(
        &mut writer,
        Frame::Request {
            id: 2,
            method: "get_snapshot".to_string(),
            params: Value::Null,
        },
    )
    .await;
    let snapshot: Snapshot =
        serde_json::from_value(read_response(&mut reader, 2).await.expect("snapshot"))
            .expect("decode snapshot");
    assert_eq!(snapshot.daemon.protocol_version, PROTOCOL_VERSION);

    send(
        &mut writer,
        Frame::Request {
            id: 3,
            method: "does_not_exist".to_string(),
            params: Value::Null,
        },
    )
    .await;
    let error = read_error(&mut reader, 3)
        .await
        .expect("unknown method error");
    assert_eq!(error.code, ErrorCode::InvalidArgument);

    let _ = shutdown_tx.send(true);
    server.await.expect("server join").expect("server result");
    let _ = handle.shutdown(false).await;
    let _ = join.await;
}

#[tokio::test]
async fn request_before_hello_closes_the_session() {
    let dir = TempDir::new();
    let socket = dir.path().join("daemon.sock");
    let fake = FakePlatform::pid_granularity();
    let engine_cfg = EngineConfig {
        mode: HostMode::Daemon,
        own_pid: std::process::id(),
        protected_images: Vec::new(),
        data: DataPaths::new(dir.path().join("data")),
    };
    let (handle, join) = ncc_core::spawn_engine(engine_cfg, fake.platform())
        .await
        .expect("engine starts");
    let cfg = DaemonConfig {
        socket_path: socket.clone(),
        allowed_users: vec![current_uid().to_string()],
        log_level: "info".to_string(),
    };
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let server = tokio::spawn({
        let handle = handle.clone();
        async move { IpcServer::new(handle, cfg).run(shutdown_rx).await }
    });
    wait_for_socket(&socket).await;

    let stream = UnixStream::connect(&socket).await.expect("connect");
    let (read_half, write_half) = stream.into_split();
    let mut reader: Reader = FramedRead::new(read_half, codec());
    let mut writer: Writer = FramedWrite::new(write_half, codec());
    send(
        &mut writer,
        Frame::Request {
            id: 1,
            method: "get_snapshot".to_string(),
            params: Value::Null,
        },
    )
    .await;
    assert!(reader.next().await.is_none());

    let _ = shutdown_tx.send(true);
    server.await.expect("server join").expect("server result");
    let _ = handle.shutdown(false).await;
    let _ = join.await;
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(4 * 1024 * 1024)
        .new_codec()
}

async fn send(writer: &mut Writer, frame: Frame) {
    let bytes = Bytes::from(serde_json::to_vec(&frame).expect("encode frame"));
    writer.send(bytes).await.expect("send frame");
}

async fn read_response(reader: &mut Reader, id: u64) -> Option<Value> {
    loop {
        let bytes = reader.next().await?.expect("read frame");
        match serde_json::from_slice::<Frame>(&bytes).expect("decode frame") {
            Frame::Response {
                id: got,
                result,
                error,
            } if got == id => {
                assert!(error.is_none(), "unexpected error: {error:?}");
                return result;
            }
            Frame::Event { .. } => continue,
            other => panic!("unexpected frame: {other:?}"),
        }
    }
}

async fn read_error(reader: &mut Reader, id: u64) -> Option<ncc_types::ApiError> {
    loop {
        let bytes = reader.next().await?.expect("read frame");
        match serde_json::from_slice::<Frame>(&bytes).expect("decode frame") {
            Frame::Response { id: got, error, .. } if got == id => return error,
            Frame::Event { .. } => continue,
            other => panic!("unexpected frame: {other:?}"),
        }
    }
}

async fn wait_for_socket(path: &std::path::Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "socket did not appear"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn current_uid() -> u32 {
    // SAFETY: `getuid` takes no arguments and has no failure mode.
    unsafe { libc::getuid() }
}
