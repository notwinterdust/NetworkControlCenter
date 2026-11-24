//! The rule set: in-memory index plus the persisted Global/Executable rules.

use indexmap::IndexMap;
use ncc_types::{NoticeLevel, ProcessKey, Rule, RuleId, RuleScope};

use crate::error::EngineError;
use crate::persistence::{JsonFile, LoadOutcome, RulesFile, SCHEMA_VERSION};
use crate::rules::matcher;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleLoadStatus {
    Loaded,
    Missing,
    Corrupt,
    TooNew,
}

/// Result of loading `rules.json`, including the notices the engine must surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleLoadOutcome {
    pub status: RuleLoadStatus,
    pub notices: Vec<(NoticeLevel, String)>,
}

impl RuleLoadOutcome {
    /// `true` when the file was written by a newer schema: mutating rules must be refused.
    pub fn safe_mode(&self) -> bool {
        self.status == RuleLoadStatus::TooNew
    }
}

pub struct RuleStore {
    rules: IndexMap<RuleId, Rule>,
    file: JsonFile<RulesFile>,
    safe_mode: bool,
}

impl RuleStore {
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            rules: IndexMap::new(),
            file: JsonFile::new(path),
            safe_mode: false,
        }
    }

    /// Read the file, dropping invalid entries and reporting what was dropped.
    pub fn load(&mut self) -> RuleLoadOutcome {
        let mut notices: Vec<(NoticeLevel, String)> = Vec::new();
        let status = match self.file.load() {
            LoadOutcome::Missing => RuleLoadStatus::Missing,
            LoadOutcome::Corrupt => {
                notices.push((
                    NoticeLevel::Warning,
                    "rules file was corrupt; it was quarantined and the rule list was reset"
                        .to_string(),
                ));
                RuleLoadStatus::Corrupt
            }
            LoadOutcome::TooNew => {
                self.safe_mode = true;
                self.file.disable_saving();
                notices.push((
                    NoticeLevel::Error,
                    "rules file was written by a newer version; it will not be saved".to_string(),
                ));
                RuleLoadStatus::TooNew
            }
            LoadOutcome::Loaded(file) => {
                let mut global_seen = false;
                for rule in file.rules {
                    match &rule.scope {
                        RuleScope::Process { .. } => {
                            tracing::warn!(rule = %rule.id.0, "dropping process-scoped rule from rules file");
                        }
                        RuleScope::Global => {
                            if global_seen {
                                notices.push((
                                    NoticeLevel::Warning,
                                    "duplicate global rule dropped".to_string(),
                                ));
                                continue;
                            }
                            global_seen = true;
                            self.rules.insert(rule.id.clone(), rule);
                        }
                        RuleScope::Executable { pattern } => {
                            match matcher::validate_pattern(pattern) {
                                Ok(normalized) => {
                                    let mut rule = rule;
                                    rule.scope = RuleScope::Executable {
                                        pattern: normalized,
                                    };
                                    self.rules.insert(rule.id.clone(), rule);
                                }
                                Err(_) => notices.push((
                                    NoticeLevel::Warning,
                                    format!(
                                        "rule {} dropped: invalid executable pattern",
                                        rule.id.0
                                    ),
                                )),
                            }
                        }
                    }
                }
                RuleLoadStatus::Loaded
            }
        };
        RuleLoadOutcome { status, notices }
    }

    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Add a rule. Process rules stay in memory; Global/Executable rules are persisted first.
    pub fn add(&mut self, rule: Rule) -> Result<(), EngineError> {
        match &rule.scope {
            RuleScope::Global => {
                if self
                    .rules
                    .values()
                    .any(|r| matches!(r.scope, RuleScope::Global))
                {
                    return Err(EngineError::conflict("a global rule already exists"));
                }
                self.insert_persisting(rule)
            }
            RuleScope::Executable { pattern } => {
                let target = matcher::normalize_path(&pattern.path);
                let duplicate = self.rules.values().any(|r| match &r.scope {
                    RuleScope::Executable { pattern: other } => {
                        other.mode == pattern.mode && matcher::normalize_path(&other.path) == target
                    }
                    _ => false,
                });
                if duplicate {
                    return Err(EngineError::conflict(
                        "an identical executable rule already exists",
                    ));
                }
                self.insert_persisting(rule)
            }
            RuleScope::Process { key } => {
                let duplicate = self
                    .rules
                    .values()
                    .any(|r| matches!(&r.scope, RuleScope::Process { key: k } if k == key));
                if duplicate {
                    return Err(EngineError::conflict(
                        "this process already has a manual rule",
                    ));
                }
                if self.safe_mode {
                    return Err(EngineError::SafeMode);
                }
                self.rules.insert(rule.id.clone(), rule);
                Ok(())
            }
        }
    }

    fn insert_persisting(&mut self, rule: Rule) -> Result<(), EngineError> {
        if self.safe_mode {
            return Err(EngineError::SafeMode);
        }
        let id = rule.id.clone();
        self.rules.insert(id.clone(), rule);
        if let Err(err) = self.persist() {
            self.rules.shift_remove(&id);
            return Err(err);
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &RuleId) -> Result<Rule, EngineError> {
        let rule = self.rules.get(id).cloned().ok_or(EngineError::NotFound)?;
        if is_persisted(&rule.scope) {
            if self.safe_mode {
                return Err(EngineError::SafeMode);
            }
            self.rules.shift_remove(id);
            if let Err(err) = self.persist() {
                self.rules.insert(id.clone(), rule.clone());
                return Err(err);
            }
        } else {
            self.rules.shift_remove(id);
        }
        Ok(rule)
    }

    pub fn set_enabled(&mut self, id: &RuleId, enabled: bool) -> Result<Rule, EngineError> {
        let rule = self.rules.get(id).cloned().ok_or(EngineError::NotFound)?;
        if rule.enabled == enabled {
            return Ok(rule);
        }
        let persisted = is_persisted(&rule.scope);
        if persisted && self.safe_mode {
            return Err(EngineError::SafeMode);
        }
        let mut updated = rule.clone();
        updated.enabled = enabled;
        self.rules.insert(id.clone(), updated.clone());
        if persisted {
            if let Err(err) = self.persist() {
                self.rules.insert(id.clone(), rule);
                return Err(err);
            }
        }
        Ok(updated)
    }

    /// Disable every rule and drop all runtime Process rules. Used by the panic button.
    pub fn reset_all(&mut self) -> Result<(), EngineError> {
        self.rules.retain(|_, rule| is_persisted(&rule.scope));
        for rule in self.rules.values_mut() {
            rule.enabled = false;
        }
        if self.safe_mode {
            return Ok(());
        }
        self.persist()
    }

    pub fn get(&self, id: &RuleId) -> Option<&Rule> {
        self.rules.get(id)
    }

    pub fn global_rule(&self) -> Option<&Rule> {
        self.rules
            .values()
            .find(|rule| matches!(rule.scope, RuleScope::Global))
    }

    pub fn enabled_executable_rules(&self) -> Vec<&Rule> {
        self.rules
            .values()
            .filter(|rule| rule.enabled && matches!(rule.scope, RuleScope::Executable { .. }))
            .collect()
    }

    pub fn process_rule_for(&self, key: &ProcessKey) -> Option<&Rule> {
        self.rules
            .values()
            .find(|rule| matches!(&rule.scope, RuleScope::Process { key: k } if k == key))
    }

    pub fn all(&self) -> impl Iterator<Item = &Rule> {
        self.rules.values()
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Global first, then Executable and Process by `created_at_ms`.
    pub fn ordered(&self) -> Vec<Rule> {
        let mut globals = Vec::new();
        let mut executables = Vec::new();
        let mut processes = Vec::new();
        for rule in self.rules.values() {
            match rule.scope {
                RuleScope::Global => globals.push(rule.clone()),
                RuleScope::Executable { .. } => executables.push(rule.clone()),
                RuleScope::Process { .. } => processes.push(rule.clone()),
            }
        }
        executables.sort_by_key(|rule| rule.created_at_ms);
        processes.sort_by_key(|rule| rule.created_at_ms);
        globals
            .into_iter()
            .chain(executables)
            .chain(processes)
            .collect()
    }

    /// Write Global and Executable rules only.
    pub fn persist(&self) -> Result<(), EngineError> {
        let rules: Vec<Rule> = self
            .rules
            .values()
            .filter(|rule| is_persisted(&rule.scope))
            .cloned()
            .collect();
        let file = RulesFile {
            schema_version: SCHEMA_VERSION,
            rules,
        };
        self.file.save(&file)
    }
}

fn is_persisted(scope: &RuleScope) -> bool {
    matches!(scope, RuleScope::Global | RuleScope::Executable { .. })
}
