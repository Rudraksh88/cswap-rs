//! Two lock kinds, both compatible with the Python implementation:
//!
//! * `FileLock` — `flock(LOCK_EX)` on a lock file, polled until a timeout
//!   (cswap's own `.lock`, `.usage.lock`, `.consume-N.lock`, ...).
//! * `ProperLock` — Claude Code's `proper-lockfile` protocol: `mkdir` of a
//!   `<name>.lock` directory, mtime kept fresh by a toucher thread, stale
//!   locks taken over through a `.takeover` dir.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::paths;

#[derive(Debug)]
pub struct LockError(pub String);

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub struct FileLock {
    file: Option<File>,
}

impl FileLock {
    pub const DEFAULT_TIMEOUT: f64 = 10.0;

    /// Blocks up to `timeout` seconds; `Ok(None)` when the lock stayed held.
    pub fn try_acquire(path: &Path, timeout: f64) -> io::Result<Option<FileLock>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
        let start = Instant::now();
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc == 0 {
                return Ok(Some(FileLock { file: Some(file) }));
            }
            let elapsed = start.elapsed().as_secs_f64();
            if elapsed > timeout {
                return Ok(None);
            }
            let left = (timeout - elapsed).max(0.0);
            thread::sleep(Duration::from_secs_f64(left.min(0.1)));
        }
    }

    pub fn acquire(path: &Path) -> Result<FileLock, LockError> {
        Self::acquire_timeout(path, Self::DEFAULT_TIMEOUT)
    }

    pub fn acquire_timeout(path: &Path, timeout: f64) -> Result<FileLock, LockError> {
        match Self::try_acquire(path, timeout) {
            Ok(Some(l)) => Ok(l),
            Ok(None) => Err(LockError("Failed to acquire lock - another instance may be running".into())),
            Err(e) => Err(LockError(format!("Failed to open lock {}: {e}", path.display()))),
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

pub const CREDENTIALS_STALENESS_S: f64 = 60.0;
pub const CONFIG_STALENESS_S: f64 = 10.0;
const TOUCH_INTERVAL_S: f64 = 3.0;
const DEFAULT_TIMEOUT_S: f64 = 9.0;
const DECLINE_BACKOFF_S: f64 = 0.05;
const TAKEOVER_STALENESS_S: f64 = 5.0;

pub struct ProperLock {
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    toucher: Option<JoinHandle<()>>,
}

fn age_s(path: &Path, follow: bool) -> Option<f64> {
    let meta = if follow { fs::metadata(path) } else { fs::symlink_metadata(path) }.ok()?;
    let mtime = meta.modified().ok()?;
    Some(SystemTime::now().duration_since(mtime).map(|d| d.as_secs_f64()).unwrap_or(0.0))
}

fn remove_if_still_stale(lock_dir: &Path, staleness: f64) -> bool {
    let takeover = lock_dir.with_file_name(format!("{}.takeover", lock_dir.file_name().unwrap().to_string_lossy()));
    match fs::create_dir(&takeover) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if age_s(&takeover, false).map(|a| a > TAKEOVER_STALENESS_S).unwrap_or(false) {
                if fs::remove_dir(&takeover).is_err() {
                    let _ = fs::remove_file(&takeover);
                }
            }
            return false;
        }
        Err(_) => return false,
    }
    let removed = match age_s(lock_dir, true) {
        Some(age) if age > staleness => fs::remove_dir(lock_dir).is_ok(),
        _ => false,
    };
    let _ = fs::remove_dir(&takeover);
    removed
}

impl ProperLock {
    pub fn acquire(lock_dir: PathBuf, timeout: Option<f64>, staleness: f64) -> Result<ProperLock, LockError> {
        let timeout = timeout.unwrap_or(DEFAULT_TIMEOUT_S);
        if let Some(parent) = lock_dir.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let start = Instant::now();
        let nap = |want: f64| {
            let left = timeout - start.elapsed().as_secs_f64();
            if left > 0.0 {
                thread::sleep(Duration::from_secs_f64(want.min(left)));
            }
        };
        loop {
            match fs::create_dir(&lock_dir) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(LockError(format!("Could not create {}: {e}", lock_dir.display()))),
            }
            if start.elapsed().as_secs_f64() > timeout {
                return Err(LockError(format!(
                    "Could not acquire {} — Claude Code appears to be refreshing credentials. Retry in a few seconds.",
                    lock_dir.file_name().unwrap().to_string_lossy()
                )));
            }
            match age_s(&lock_dir, true) {
                None => {
                    nap(DECLINE_BACKOFF_S);
                    continue;
                }
                Some(age) if age > staleness => {
                    if !remove_if_still_stale(&lock_dir, staleness) {
                        nap(DECLINE_BACKOFF_S);
                    }
                    continue;
                }
                Some(_) => nap(0.25 + fastrand::f64() * 0.25),
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dir2) = (stop.clone(), lock_dir.clone());
        let toucher = thread::spawn(move || {
            let step = Duration::from_millis(100);
            let mut waited = 0.0;
            while !stop2.load(Ordering::Relaxed) {
                thread::sleep(step);
                waited += 0.1;
                if waited >= TOUCH_INTERVAL_S {
                    waited = 0.0;
                    let c = crate::fsutil::cstring(&dir2);
                    if unsafe { libc::utimes(c.as_ptr(), std::ptr::null()) } != 0
                        && io::Error::last_os_error().kind() == io::ErrorKind::NotFound
                    {
                        return;
                    }
                }
            }
        });
        Ok(ProperLock { dir: lock_dir, stop, toucher: Some(toucher) })
    }
}

impl Drop for ProperLock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.toucher.take() {
            let _ = t.join();
        }
        match fs::remove_dir(&self.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                crate::log::warn(format!("Lock {} vanished while held (taken over as stale?)", self.dir.display()))
            }
            Err(e) => crate::log::warn(format!("Failed to release lock {}: {e}", self.dir.display())),
        }
    }
}

pub fn credentials_lock_dir() -> PathBuf {
    let home = paths::claude_config_home();
    home.with_file_name(format!("{}.lock", home.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
}

pub fn oauth_refresh_lock_dir() -> PathBuf {
    paths::claude_config_home().join(".oauth_refresh.lock")
}

pub fn config_lock_dir() -> PathBuf {
    let p = paths::global_config_path();
    p.with_file_name(format!("{}.lock", p.file_name().unwrap().to_string_lossy()))
}

/// Claude Code's credential locks: the OAuth refresh lock, then the store lock.
pub struct ClaudeCredentialsLock {
    _store: ProperLock,
    _refresh: ProperLock,
}

pub fn claude_credentials_lock() -> Result<ClaudeCredentialsLock, LockError> {
    let refresh = ProperLock::acquire(oauth_refresh_lock_dir(), None, CREDENTIALS_STALENESS_S)?;
    let store = ProperLock::acquire(credentials_lock_dir(), None, CREDENTIALS_STALENESS_S)?;
    Ok(ClaudeCredentialsLock { _store: store, _refresh: refresh })
}

pub fn claude_config_lock() -> Result<ProperLock, LockError> {
    ProperLock::acquire(config_lock_dir(), None, CONFIG_STALENESS_S)
}
