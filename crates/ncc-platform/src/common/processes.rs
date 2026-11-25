//! `ProcessSource` backed by `sysinfo`, shared by every OS.

use std::sync::Mutex;

use async_trait::async_trait;
use ncc_core::{ProcessSource, RawProcess, SourceError};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// One `System` instance is reused across scans so `start_time` and `exe` stay
/// stable for a given pid; that stability is exactly what [`ProcessKey`] needs.
///
/// [`ProcessKey`]: ncc_types::ProcessKey
pub struct SysinfoProcessSource {
    system: Mutex<System>,
}

impl SysinfoProcessSource {
    pub fn new() -> Self {
        Self {
            system: Mutex::new(System::new()),
        }
    }
}

impl Default for SysinfoProcessSource {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ProcessSource for SysinfoProcessSource {
    async fn scan(&self) -> Result<Vec<RawProcess>, SourceError> {
        let mut system = self
            .system
            .lock()
            .map_err(|_| SourceError::Io("process source lock poisoned".to_string()))?;
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_exe(UpdateKind::OnlyIfNotSet),
        );
        Ok(system
            .processes()
            .values()
            .map(|process| RawProcess {
                pid: process.pid().as_u32(),
                ppid: process.parent().map(|pid| pid.as_u32()).unwrap_or(0),
                // sysinfo resolves this internally as boot_time + starttime / CLK_TCK.
                start_time: process.start_time(),
                name: process.name().to_string_lossy().into_owned(),
                exe: process
                    .exe()
                    .map(|path| path.to_string_lossy().into_owned()),
            })
            .collect())
    }
}
