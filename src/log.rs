//! Append-only log shared with Python cswap: same file, same line format
//! (`2026-12-03 18:05:49,942 - INFO - message`), same 1 MB x 3 rotation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 1024 * 1024;
const BACKUP_COUNT: u32 = 3;

struct Logger {
    path: PathBuf,
    debug: bool,
    lock: Mutex<()>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init(dir: PathBuf, debug: bool) {
    let _ = LOGGER.set(Logger { path: dir.join("claude-swap.log"), debug, lock: Mutex::new(()) });
}

pub fn debug_enabled() -> bool {
    LOGGER.get().map(|l| l.debug).unwrap_or(false)
}

fn emit(level: &str, msg: &str) {
    let Some(logger) = LOGGER.get() else { return };
    if level == "DEBUG" && !logger.debug {
        return;
    }
    let now = chrono::Local::now();
    let line = format!("{},{:03} - {} - {}\n", now.format("%Y-%m-%d %H:%M:%S"), now.timestamp_subsec_millis(), level, msg);
    if logger.debug {
        eprint!("{level}: {msg}\n");
    }
    let _guard = logger.lock.lock();
    if let Some(parent) = logger.path.parent() {
        if !parent.exists() {
            let _ = fs::create_dir_all(parent);
        }
    }
    rotate_if_needed(&logger.path, line.len() as u64);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&logger.path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn rotate_if_needed(path: &PathBuf, incoming: u64) {
    let Ok(meta) = fs::metadata(path) else { return };
    if meta.len() + incoming < MAX_BYTES {
        return;
    }
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let sibling = |n: u32| path.with_file_name(format!("{name}.{n}"));
    let _ = fs::remove_file(sibling(BACKUP_COUNT));
    for n in (1..BACKUP_COUNT).rev() {
        let _ = fs::rename(sibling(n), sibling(n + 1));
    }
    let _ = fs::rename(path, sibling(1));
}

pub fn debug(msg: impl AsRef<str>) {
    emit("DEBUG", msg.as_ref());
}
pub fn info(msg: impl AsRef<str>) {
    emit("INFO", msg.as_ref());
}
pub fn warn(msg: impl AsRef<str>) {
    emit("WARNING", msg.as_ref());
}
pub fn error(msg: impl AsRef<str>) {
    emit("ERROR", msg.as_ref());
}
