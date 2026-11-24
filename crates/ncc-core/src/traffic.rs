//! Accumulates traffic deltas per pid between ticks.

use std::collections::HashMap;
use std::time::Duration;

use crate::ports::TrafficBatch;
use crate::tracker::ProcessTracker;

/// Bytes reported by the OS are deltas since the previous batch. `drain` turns them into a rate.
#[derive(Debug, Default)]
pub struct TrafficAggregator {
    pending: HashMap<u32, (u64, u64)>,
    unattributed_bytes: u64,
}

impl TrafficAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ingest(&mut self, batch: TrafficBatch) {
        for item in batch.items {
            let entry = self.pending.entry(item.pid).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(item.up_bytes);
            entry.1 = entry.1.saturating_add(item.down_bytes);
        }
    }

    /// Reset every record's rate, then attribute the pending bytes. Unknown pids are dropped.
    pub fn drain(&mut self, dt: Duration, tracker: &mut ProcessTracker) {
        let secs = dt.as_secs_f64().max(0.001);

        for record in tracker.values_mut() {
            record.rate_up = 0;
            record.rate_down = 0;
        }

        let pending: Vec<(u32, (u64, u64))> = self.pending.drain().collect();
        for (pid, (up, down)) in pending {
            let Some(key) = tracker.key_for_pid(pid) else {
                self.unattributed_bytes = self
                    .unattributed_bytes
                    .saturating_add(up)
                    .saturating_add(down);
                continue;
            };
            if let Some(record) = tracker.get_mut(&key) {
                record.rate_up = (up as f64 / secs).round() as u64;
                record.rate_down = (down as f64 / secs).round() as u64;
                record.total_up = record.total_up.saturating_add(up);
                record.total_down = record.total_down.saturating_add(down);
            }
        }
    }

    /// Drop pending bytes so a new interface starts clean. Totals are NOT touched.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.unattributed_bytes = 0;
    }

    pub fn unattributed_bytes(&self) -> u64 {
        self.unattributed_bytes
    }
}
