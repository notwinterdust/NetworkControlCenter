//! `daemon.toml`: socket location, allowed peers and log level.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Default Unix socket path when running as the installed system service.
pub const DEFAULT_SOCKET_PATH: &str = "/run/ncc/daemon.sock";
/// Default configuration file written by `ncc-daemon install`.
pub const CONFIG_PATH: &str = "/etc/ncc/daemon.toml";
/// Root-owned state directory for rules and settings.
pub const DATA_DIR: &str = "/var/lib/ncc";

/// The daemon configuration. A missing file means "root only".
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    pub socket_path: PathBuf,
    /// Unix uids allowed to connect. Root is always allowed.
    pub allowed_users: Vec<String>,
    pub log_level: String,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: PathBuf::from(DEFAULT_SOCKET_PATH),
            allowed_users: Vec::new(),
            log_level: "info".to_string(),
        }
    }
}

impl DaemonConfig {
    /// Load a config file, or defaults when it does not exist.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))
    }

    pub fn load_default() -> Result<Self> {
        Self::load(Path::new(CONFIG_PATH))
    }

    /// Write the config root-owned and readable only by root.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("could not create {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)
            .with_context(|| format!("could not write {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_root_only() {
        let cfg = DaemonConfig::default();
        assert_eq!(cfg.socket_path, PathBuf::from(DEFAULT_SOCKET_PATH));
        assert!(cfg.allowed_users.is_empty());
        assert_eq!(cfg.log_level, "info");
    }

    #[test]
    fn parses_toml() {
        let cfg: DaemonConfig = toml::from_str(
            "socket_path = \"/tmp/ncc.sock\"\nallowed_users = [\"1000\"]\nlog_level = \"debug\"\n",
        )
        .expect("valid toml");
        assert_eq!(cfg.socket_path, PathBuf::from("/tmp/ncc.sock"));
        assert_eq!(cfg.allowed_users, vec!["1000".to_string()]);
        assert_eq!(cfg.log_level, "debug");
    }
}
