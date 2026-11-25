//! Wake handle for the connection supervisor.
//!
//! The supervisor loop itself belongs to daemon mode (added with the daemon
//! milestone). In-process mode never starts it, so [`SupervisorHandle::channel`]'s
//! receiver is simply dropped and every [`SupervisorHandle::poke`] is a no-op.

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
