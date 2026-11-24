//! Pure path functions: normalization, matching, validation and the shared-image skip list.

use ncc_types::{ExecutablePattern, PathMatchMode};

use crate::error::EngineError;

/// Windows system programs that cannot be isolated instance-by-instance.
/// Matched on the normalized file name; core never touches the filesystem here.
const SHARED_IMAGES: &[&str] = &[
    "svchost.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "smss.exe",
    "winlogon.exe",
    "explorer.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "conhost.exe",
    "dwm.exe",
    "taskhostw.exe",
    "sihost.exe",
    "fontdrvhost.exe",
    "runtimebroker.exe",
    "searchindexer.exe",
    "spoolsv.exe",
    "dllhost.exe",
    "system",
    "idle",
];

/// Canonical text form of a path, without touching the filesystem.
///
/// Windows: separators unified, `\\?\` stripped, repeats collapsed, case-folded.
/// Unix (and macOS): repeats collapsed, no case folding.
pub fn normalize_path(path: &str) -> String {
    let mut s = path.trim().to_string();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = s[1..s.len() - 1].to_string();
    }
    if let Some(stripped) = s.strip_suffix(" (deleted)") {
        s = stripped.to_string();
    }

    if std::env::consts::OS == "windows" {
        normalize_windows(&s)
    } else {
        normalize_unix(&s)
    }
}

pub(crate) fn normalize_unix(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_slash = false;
    for ch in s.chars() {
        if ch == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(ch);
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

pub(crate) fn normalize_windows(s: &str) -> String {
    let unified = s.replace('/', "\\");
    let stripped = unified.strip_prefix("\\\\?\\").unwrap_or(&unified);
    let (prefix, rest) = match stripped.strip_prefix("\\\\") {
        Some(rest) => ("\\\\", rest),
        None => ("", stripped),
    };

    let mut out = String::with_capacity(stripped.len());
    out.push_str(prefix);
    let mut prev_slash = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(ch);
    }
    if out.len() > 1 && out.ends_with('\\') {
        let is_drive_root =
            out.len() == 3 && out.as_bytes()[1] == b':' && out.as_bytes()[0].is_ascii_alphabetic();
        if !is_drive_root {
            out.pop();
        }
    }
    out.to_lowercase()
}

/// Does `exe` match `pattern`? `None` executables never match.
pub fn matches(pattern: &ExecutablePattern, exe: &str) -> bool {
    match pattern.mode {
        PathMatchMode::ExactPath => normalize_path(exe) == normalize_path(&pattern.path),
        PathMatchMode::FileName => {
            let normalized = normalize_path(exe);
            let name = normalized.rsplit(['/', '\\']).next().unwrap_or(&normalized);
            name == normalize_path(&pattern.path)
        }
    }
}

/// True for programs that share one image across unrelated processes (Windows only).
pub fn is_shared_image(path: &str) -> bool {
    let normalized = normalize_path(path);
    let name = normalized.rsplit(['/', '\\']).next().unwrap_or(&normalized);
    SHARED_IMAGES.contains(&name)
}

/// Reject nonsense, resolve symlinks when the file exists, and return the canonical pattern.
pub fn validate_pattern(pattern: &ExecutablePattern) -> Result<ExecutablePattern, EngineError> {
    let path = pattern.path.trim();
    if path.is_empty() {
        return Err(EngineError::invalid("executable path is empty"));
    }
    if path.len() > 4096 {
        return Err(EngineError::invalid("executable path is too long"));
    }
    if path.contains('\0') || path.contains('*') || path.contains('?') {
        return Err(EngineError::invalid(
            "executable path must not contain wildcards",
        ));
    }

    match pattern.mode {
        PathMatchMode::ExactPath => {
            if !is_absolute(path) {
                return Err(EngineError::invalid("an exact path must be absolute"));
            }
            let mut resolved = path.to_string();
            let candidate = std::path::Path::new(path);
            if candidate.exists() {
                if candidate.is_dir() {
                    return Err(EngineError::invalid("path is a directory"));
                }
                if let Ok(canonical) = std::fs::canonicalize(candidate) {
                    let mut text = canonical.to_string_lossy().to_string();
                    if std::env::consts::OS == "windows" {
                        if let Some(rest) = text.strip_prefix("\\\\?\\") {
                            text = rest.to_string();
                        }
                    }
                    resolved = text;
                }
            }
            Ok(ExecutablePattern {
                path: resolved,
                mode: pattern.mode,
            })
        }
        PathMatchMode::FileName => {
            if path.contains('/') || path.contains('\\') {
                return Err(EngineError::invalid(
                    "a file name must not contain path separators",
                ));
            }
            if path.len() > 255 {
                return Err(EngineError::invalid("file name is too long"));
            }
            Ok(ExecutablePattern {
                path: path.to_string(),
                mode: pattern.mode,
            })
        }
    }
}

fn is_absolute(path: &str) -> bool {
    if std::env::consts::OS == "windows" {
        if path.starts_with("\\\\") {
            return true;
        }
        let bytes = path.as_bytes();
        bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
    } else {
        path.starts_with('/')
    }
}
