use std::path::{Path, PathBuf};

/// Where the engine keeps its persisted state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataPaths {
    pub data_dir: PathBuf,
    pub rules_file: PathBuf,
    pub settings_file: PathBuf,
}

impl DataPaths {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            rules_file: data_dir.join("rules.json"),
            settings_file: data_dir.join("settings.json"),
            data_dir,
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}
