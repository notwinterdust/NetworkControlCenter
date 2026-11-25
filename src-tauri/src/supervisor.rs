//! Connection supervision.
//!
//! In daemon mode [`ConnectionSupervisor`] owns the reconnect loop. In-process
//! mode never starts it, so [`SupervisorHandle::poke`] is a no-op there.

use tokio::sync::mpsc;

/// Lets commands wake the supervisor immediately, e.g. after a helper install.
#[derive(Clone, Debug)]
pub struct SupervisorHandle {
    poke_tx: mpsc::Sender<()>,
}

impl SupervisorHandle {
    /// A handle plus the receiver the supervisor loop drains.
    pub fn channel() -> (Self, mpsc::Receiver<()>) {
        let (poke_tx, poke_rx) = mpsc::channel(1);
        (Self { poke_tx }, poke_rx)
    }

    /// Wake the supervisor now. Silently ignored when nothing is listening.
    pub fn poke(&self) {
        let _ = self.poke_tx.try_send(());
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod daemon {
    use std::sync::Arc;
    use std::time::Duration;

    use ncc_core::{HelperInstaller, HelperStatus};
    use ncc_types::ConnectionState;
    use tokio::sync::mpsc;

    use crate::client::ipc::{ConnectError, IpcEngineClient};
    use crate::client::EngineClient;

    const MIN_BACKOFF: Duration = Duration::from_millis(250);
    const MAX_BACKOFF: Duration = Duration::from_secs(5);

    pub struct ConnectionSupervisor {
        client: Arc<IpcEngineClient>,
        helper: Arc<dyn HelperInstaller>,
    }

    impl ConnectionSupervisor {
        pub fn new(client: Arc<IpcEngineClient>, helper: Arc<dyn HelperInstaller>) -> Self {
            Self { client, helper }
        }

        /// Runs until the application exits.
        pub async fn run(self, mut poke: mpsc::Receiver<()>) {
            let mut backoff = MIN_BACKOFF;
            loop {
                self.client.set_state(ConnectionState::Connecting);

                if self.helper.status().await != HelperStatus::Running {
                    self.client.set_state(ConnectionState::HelperMissing);
                    sleep_or_poke(&mut poke, Duration::from_secs(2)).await;
                    backoff = MIN_BACKOFF;
                    continue;
                }

                match tokio::time::timeout(Duration::from_secs(2), self.client.connect_once()).await
                {
                    Ok(Ok(_welcome)) => {
                        backoff = MIN_BACKOFF;
                        wait_for_drop(&self.client).await;
                        self.client.set_state(ConnectionState::Disconnected);
                    }
                    Ok(Err(ConnectError::VersionMismatch(daemon_protocol))) => {
                        self.client.set_state(ConnectionState::VersionMismatch {
                            daemon_protocol,
                            app_protocol: ncc_types::PROTOCOL_VERSION,
                        });
                        sleep_or_poke(&mut poke, Duration::from_secs(3)).await;
                    }
                    Ok(Err(ConnectError::AuthDenied)) => {
                        self.client.set_state(ConnectionState::AuthDenied);
                        sleep_or_poke(&mut poke, Duration::from_secs(5)).await;
                    }
                    Ok(Err(_)) | Err(_) => {
                        self.client.set_state(ConnectionState::Disconnected);
                        sleep_or_poke(&mut poke, backoff).await;
                        backoff = (backoff * 2).min(MAX_BACKOFF);
                    }
                }
            }
        }
    }

    async fn wait_for_drop(client: &IpcEngineClient) {
        let mut connection = client.connection();
        loop {
            if !matches!(*connection.borrow_and_update(), ConnectionState::Connected) {
                return;
            }
            if connection.changed().await.is_err() {
                return;
            }
        }
    }

    async fn sleep_or_poke(poke: &mut mpsc::Receiver<()>, duration: Duration) {
        tokio::select! {
            _ = tokio::time::sleep(duration) => {}
            _ = poke.recv() => {}
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use daemon::ConnectionSupervisor;
