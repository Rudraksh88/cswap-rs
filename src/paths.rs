//! Path resolution mirroring Claude Code (and Python cswap).

use std::env;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn env_nonempty(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn claude_config_home() -> PathBuf {
    env_nonempty("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".claude"))
}

pub fn default_claude_config_home() -> PathBuf {
    home().join(".claude")
}

fn pick_global_config(legacy: &Path, global_cfg: &Path) -> PathBuf {
    let Ok(meta) = fs::metadata(legacy) else { return global_cfg.to_path_buf() };
    let writable = meta.permissions().mode() & 0o222 != 0;
    if meta.is_file() && (meta.size() > 0 || (writable && !global_cfg.exists())) {
        return legacy.to_path_buf();
    }
    global_cfg.to_path_buf()
}

/// `~/.claude.json` (or the legacy `<config_home>/.config.json`).
pub fn global_config_path() -> PathBuf {
    let base = env_nonempty("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(home);
    pick_global_config(&claude_config_home().join(".config.json"), &base.join(".claude.json"))
}

pub fn default_global_config_path() -> PathBuf {
    pick_global_config(&default_claude_config_home().join(".config.json"), &home().join(".claude.json"))
}

pub fn credentials_path() -> PathBuf {
    match env::var("CLAUDE_SECURESTORAGE_CONFIG_DIR") {
        Ok(v) if v.is_empty() => default_claude_config_home().join(".credentials.json"),
        Ok(v) => PathBuf::from(v).join(".credentials.json"),
        Err(_) => claude_config_home().join(".credentials.json"),
    }
}

pub fn legacy_backup_root() -> PathBuf {
    home().join(".claude-swap-backup")
}

pub fn backup_root() -> PathBuf {
    if let Some(xdg) = env_nonempty("XDG_DATA_HOME") {
        let expanded = if let Some(rest) = xdg.strip_prefix("~/") { home().join(rest) } else { PathBuf::from(&xdg) };
        if expanded.is_absolute() {
            return expanded.join("claude-swap");
        }
    }
    home().join(".local").join("share").join("claude-swap")
}

pub fn same_directory(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

pub fn abbreviate(path: &str) -> String {
    let h = home().to_string_lossy().to_string();
    match path.strip_prefix(&h) {
        Some(rest) => format!("~{rest}"),
        None => path.to_string(),
    }
}
