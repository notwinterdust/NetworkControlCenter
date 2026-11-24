//! Schema-versioned JSON files with atomic writes and quarantine on corruption.

use std::fs;
use std::path::{Path, PathBuf};

use ncc_types::{Rule, Settings};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::error::EngineError;

pub const SCHEMA_VERSION: u32 = 1;

/// A persisted document that carries a `schema_version`.
pub trait SchemaVersioned: Serialize + DeserializeOwned {
    fn schema_version(&self) -> u32;
    fn set_schema_version(&mut self, version: u32);
}

#[derive(Debug)]
pub enum LoadOutcome<T> {
    Loaded(T),
    Missing,
    /// File existed but could not be parsed; it was quarantined.
    Corrupt,
    /// Written by a newer schema; the caller must go to safe mode.
    TooNew,
}

pub struct JsonFile<T> {
    path: PathBuf,
    saving_disabled: bool,
    _marker: std::marker::PhantomData<T>,
}

impl<T: SchemaVersioned + Default> JsonFile<T> {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            saving_disabled: false,
            _marker: std::marker::PhantomData,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn disable_saving(&mut self) {
        self.saving_disabled = true;
    }

    pub fn load(&mut self) -> LoadOutcome<T> {
        if !self.path.exists() {
            return LoadOutcome::Missing;
        }
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(_) => {
                self.quarantine();
                return LoadOutcome::Corrupt;
            }
        };
        let mut value: T = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => {
                self.quarantine();
                return LoadOutcome::Corrupt;
            }
        };
        if value.schema_version() > SCHEMA_VERSION {
            return LoadOutcome::TooNew;
        }
        value.set_schema_version(SCHEMA_VERSION);
        LoadOutcome::Loaded(value)
    }

    /// Atomic write: `<path>.tmp` then rename.
    pub fn save(&self, value: &T) -> Result<(), EngineError> {
        if self.saving_disabled {
            return Err(EngineError::SafeMode);
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| EngineError::io(e.to_string()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let text = serde_json::to_vec_pretty(value).map_err(|e| EngineError::io(e.to_string()))?;
        fs::write(&tmp, text).map_err(|e| EngineError::io(e.to_string()))?;
        fs::rename(&tmp, &self.path).map_err(|e| EngineError::io(e.to_string()))?;
        Ok(())
    }

    /// Rename a broken file to `<name>.corrupt-<millis>`. Uses the file mtime for the
    /// suffix so core never calls `SystemTime::now()`.
    fn quarantine(&self) {
        let suffix = fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("corrupt");
        let target = self
            .path
            .with_file_name(format!("{file_name}.corrupt-{suffix}"));
        let _ = fs::rename(&self.path, target);
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SettingsFile {
    pub schema_version: u32,
    pub settings: Settings,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            settings: Settings::default(),
        }
    }
}

impl SchemaVersioned for SettingsFile {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
    fn set_schema_version(&mut self, version: u32) {
        self.schema_version = version;
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct RulesFile {
    pub schema_version: u32,
    pub rules: Vec<Rule>,
}

impl SchemaVersioned for RulesFile {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
    fn set_schema_version(&mut self, version: u32) {
        self.schema_version = version;
    }
}
