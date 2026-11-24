//! Process tracking: identity, parent/child links, sticky rule inheritance and the graveyard.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::{Duration, Instant};

use ncc_types::{BlockState, ExecutablePattern, ProcessKey, RuleId, RuleScope};

use crate::ports::{ProcessSource, RawProcess, SourceError};
use crate::rules::{matcher, RuleStore};

/// How long an exited process keeps its inheritable rules for late children.
pub const GRAVEYARD_TTL: Duration = Duration::from_secs(30);
/// Hard cap on graveyard entries.
pub const GRAVEYARD_MAX: usize = 2048;

/// Everything the engine knows about one live process.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessRecord {
    pub raw: RawProcess,
    pub key: ProcessKey,
    /// Resolved at insert time, used to re-link grandchildren on exit.
    pub parent: Option<ProcessKey>,
    /// Matched an executable rule, or carries a manual Process rule on this key.
    pub direct_rules: BTreeSet<RuleId>,
    /// Sticky set, taken from ancestors at spawn time.
    pub inherited_rules: BTreeSet<RuleId>,
    pub block_state: BlockState,
    pub rate_up: u64,
    pub rate_down: u64,
    pub total_up: u64,
    pub total_down: u64,
    pub first_seen_ms: i64,
}

impl ProcessRecord {
    pub fn is_blocked_by_rules(&self, global_on: bool) -> bool {
        global_on || !self.direct_rules.is_empty() || !self.inherited_rules.is_empty()
    }
}

/// A remembered exited process: lets late children still inherit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraveEntry {
    pub key: ProcessKey,
    pub died_at: Instant,
    pub inheritable_rules: BTreeSet<RuleId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshDiff {
    pub spawned: Vec<ProcessKey>,
    pub exited: Vec<ProcessKey>,
}

impl RefreshDiff {
    pub fn is_empty(&self) -> bool {
        self.spawned.is_empty() && self.exited.is_empty()
    }
}

/// Owns full process state. Kernel threads and pid 0 are tracked but hidden from the UI.
pub struct ProcessTracker {
    source: Box<dyn ProcessSource>,
    records: HashMap<ProcessKey, ProcessRecord>,
    by_pid: HashMap<u32, ProcessKey>,
    children: HashMap<ProcessKey, BTreeSet<ProcessKey>>,
    graveyard: VecDeque<GraveEntry>,
}

impl ProcessTracker {
    pub fn new(source: Box<dyn ProcessSource>) -> Self {
        Self {
            source,
            records: HashMap::new(),
            by_pid: HashMap::new(),
            children: HashMap::new(),
            graveyard: VecDeque::new(),
        }
    }

    /// Snapshot the OS process list and diff it against what we know.
    ///
    /// Needs the rule store (to seed fresh records) and the wall clock (for `first_seen_ms`).
    pub async fn refresh(
        &mut self,
        rules: &RuleStore,
        now: Instant,
        now_ms: i64,
    ) -> Result<RefreshDiff, SourceError> {
        let raws = self.source.scan().await?;

        let mut current: HashMap<ProcessKey, RawProcess> = HashMap::new();
        for raw in raws {
            if raw.pid == 0 {
                continue;
            }
            let key = ProcessKey {
                pid: raw.pid,
                start_time: raw.start_time,
            };
            current.entry(key).or_insert(raw);
        }

        let exited: Vec<ProcessKey> = self
            .records
            .keys()
            .filter(|key| !current.contains_key(key))
            .copied()
            .collect();
        for key in &exited {
            self.remove_exited(*key, now);
        }

        let mut spawned: Vec<ProcessKey> = current
            .keys()
            .filter(|key| !self.records.contains_key(key))
            .copied()
            .collect();
        // Ascending (start_time, pid): a parent is always inserted before its children.
        spawned.sort_by_key(|key| (key.start_time, key.pid));
        for key in &spawned {
            if let Some(raw) = current.get(key) {
                self.insert_spawned(raw.clone(), rules, now_ms);
            }
        }

        Ok(RefreshDiff { spawned, exited })
    }

    /// Insert a freshly seen process. Idempotent: a spawn event and a refresh may both report it.
    pub fn insert_spawned(
        &mut self,
        raw: RawProcess,
        rules: &RuleStore,
        now_ms: i64,
    ) -> ProcessKey {
        let pid = raw.pid;
        let ppid = raw.ppid;
        let key = ProcessKey {
            pid,
            start_time: raw.start_time,
        };
        if self.records.contains_key(&key) {
            return key;
        }

        let parent_key = match self.by_pid.get(&ppid).copied() {
            Some(parent)
                if self
                    .records
                    .get(&parent)
                    .is_some_and(|r| r.raw.start_time <= raw.start_time) =>
            {
                Some(parent)
            }
            _ => None,
        };

        let mut inheritable: BTreeSet<RuleId> = if let Some(parent) = parent_key {
            let parent = &self.records[&parent];
            parent
                .direct_rules
                .union(&parent.inherited_rules)
                .cloned()
                .collect()
        } else {
            // Parent already gone: take the sticky set it left behind.
            self.graveyard
                .iter()
                .rev()
                .find(|g| g.key.pid == ppid && g.key.start_time <= raw.start_time)
                .map(|g| g.inheritable_rules.clone())
                .unwrap_or_default()
        };
        inheritable.retain(|id| {
            rules
                .get(id)
                .is_some_and(|rule| rule.enabled && rule.include_descendants)
        });

        let mut direct: BTreeSet<RuleId> = BTreeSet::new();
        if let Some(exe) = &raw.exe {
            for rule in rules.enabled_executable_rules() {
                if let RuleScope::Executable { pattern } = &rule.scope {
                    if matcher::matches(pattern, exe) {
                        direct.insert(rule.id.clone());
                    }
                }
            }
        }

        let record = ProcessRecord {
            raw,
            key,
            parent: parent_key,
            direct_rules: direct,
            inherited_rules: inheritable,
            block_state: BlockState::Allowed,
            rate_up: 0,
            rate_down: 0,
            total_up: 0,
            total_down: 0,
            first_seen_ms: now_ms,
        };
        self.records.insert(key, record);
        self.by_pid.insert(pid, key);
        if let Some(parent) = parent_key {
            self.children.entry(parent).or_default().insert(key);
        }
        key
    }

    /// Drop a process, remember its rules, and re-link its children to its parent.
    pub fn remove_exited(&mut self, key: ProcessKey, now: Instant) {
        let Some(rec) = self.records.remove(&key) else {
            return;
        };
        if self.by_pid.get(&rec.raw.pid) == Some(&key) {
            self.by_pid.remove(&rec.raw.pid);
        }
        if let Some(parent) = rec.parent {
            if let Some(set) = self.children.get_mut(&parent) {
                set.remove(&key);
            }
        }
        if let Some(kids) = self.children.remove(&key) {
            for child in kids {
                if let Some(child_rec) = self.records.get_mut(&child) {
                    child_rec.parent = rec.parent;
                }
                if let Some(parent) = rec.parent {
                    self.children.entry(parent).or_default().insert(child);
                }
            }
        }

        let mut inheritable = rec.direct_rules.clone();
        inheritable.extend(rec.inherited_rules.iter().cloned());
        self.graveyard.push_back(GraveEntry {
            key,
            died_at: now,
            inheritable_rules: inheritable,
        });
        self.prune_graveyard(now);
    }

    fn prune_graveyard(&mut self, now: Instant) {
        while let Some(front) = self.graveyard.front() {
            if now.saturating_duration_since(front.died_at) > GRAVEYARD_TTL {
                self.graveyard.pop_front();
            } else {
                break;
            }
        }
        while self.graveyard.len() > GRAVEYARD_MAX {
            self.graveyard.pop_front();
        }
    }

    pub fn get(&self, key: &ProcessKey) -> Option<&ProcessRecord> {
        self.records.get(key)
    }

    pub fn get_mut(&mut self, key: &ProcessKey) -> Option<&mut ProcessRecord> {
        self.records.get_mut(key)
    }

    pub fn key_for_pid(&self, pid: u32) -> Option<ProcessKey> {
        self.by_pid.get(&pid).copied()
    }

    pub fn contains(&self, key: &ProcessKey) -> bool {
        self.records.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Breadth-first, visited-set guarded, excludes `key` itself.
    pub fn descendants_of(&self, key: &ProcessKey) -> Vec<ProcessKey> {
        let mut out = Vec::new();
        let mut visited: BTreeSet<ProcessKey> = BTreeSet::new();
        let mut queue: VecDeque<ProcessKey> = VecDeque::new();
        if let Some(kids) = self.children.get(key) {
            for kid in kids {
                queue.push_back(*kid);
            }
        }
        while let Some(next) = queue.pop_front() {
            if !visited.insert(next) {
                continue;
            }
            out.push(next);
            if let Some(kids) = self.children.get(&next) {
                for kid in kids {
                    queue.push_back(*kid);
                }
            }
        }
        out
    }

    /// Records shown in the UI: kernel threads and pid 0 are hidden.
    pub fn listable(&self) -> impl Iterator<Item = &ProcessRecord> {
        self.records.values().filter(|rec| is_listable(rec))
    }

    pub fn all_keys(&self) -> Vec<ProcessKey> {
        self.records.keys().copied().collect()
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut ProcessRecord> {
        self.records.values_mut()
    }

    /// Keys of records whose executable matches `pattern`.
    pub fn keys_matching_exe(&self, pattern: &ExecutablePattern) -> Vec<ProcessKey> {
        self.records
            .values()
            .filter(|rec| match &rec.raw.exe {
                Some(exe) => matcher::matches(pattern, exe),
                None => false,
            })
            .map(|rec| rec.key)
            .collect()
    }

    /// Strip a rule id from every record and from the graveyard.
    pub fn strip_rule(&mut self, id: &RuleId) {
        for rec in self.records.values_mut() {
            rec.direct_rules.remove(id);
            rec.inherited_rules.remove(id);
        }
        for entry in self.graveyard.iter_mut() {
            entry.inheritable_rules.remove(id);
        }
    }

    pub fn graveyard_len(&self) -> usize {
        self.graveyard.len()
    }

    pub fn graveyard_contains(&self, id: &RuleId) -> bool {
        self.graveyard
            .iter()
            .any(|entry| entry.inheritable_rules.contains(id))
    }

    /// Drop remembered rules that no longer exist or are not inheritable any more.
    pub fn prune_graveyard_rules(&mut self, rules: &RuleStore) {
        for entry in self.graveyard.iter_mut() {
            entry.inheritable_rules.retain(|id| {
                rules
                    .get(id)
                    .is_some_and(|rule| rule.enabled && rule.include_descendants)
            });
        }
    }
}

/// Kernel threads / system pseudo-processes are tracked but never listed nor blockable.
pub fn is_listable(rec: &ProcessRecord) -> bool {
    let pid = rec.raw.pid;
    if pid == 0 {
        return false;
    }
    match std::env::consts::OS {
        "linux" => !(pid == 2 || rec.raw.ppid == 2),
        "windows" => pid != 4,
        _ => true,
    }
}
