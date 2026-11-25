//! Port implementations shared by every OS.

pub mod interfaces;
pub mod processes;

pub use interfaces::SysinfoInterfaceProvider;
pub use processes::SysinfoProcessSource;

use async_trait::async_trait;
use ncc_core::{SourceError, SpawnEvent, SpawnWatcher};
use tokio::sync::mpsc;

/// Never emits anything and reports `is_realtime() == false`, so the engine keeps
/// relying on its periodic `ProcessSource::scan` for spawn detection.
#[derive(Debug, Default)]
pub struct NullSpawnWatcher;

impl NullSpawnWatcher {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl SpawnWatcher for NullSpawnWatcher {
    fn is_realtime(&self) -> bool {
        false
    }

    async fn start(&mut self, _out: mpsc::Sender<SpawnEvent>) -> Result<(), SourceError> {
        Ok(())
    }

    async fn stop(&mut self) {}
}
