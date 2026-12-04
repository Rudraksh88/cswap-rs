//! Credential storage on Linux (port of credentials.py, file backend only):
//! the live `~/.claude/.credentials.json`, per-slot base64 `.enc` backups
//! with a `.prev` generation, and the unclaimed-successor stash.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{json, Map, Value};

use crate::fsutil;
use crate::lock::FileLock;
use crate::log;
use crate::oauth;
use crate::paths;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

pub const SHARED_CREDENTIAL_KEYS: &[&str] =
    &["mcpOAuth", "mcpOAuthClientConfig", "mcpXaaIdp", "mcpXaaIdpConfig", "pluginSecrets", "keychainOverflow"];

pub fn looks_like_api_key(credentials: &str) -> bool {
    let t = credentials.trim();
    !t.is_empty() && !t.starts_with('{') && t.starts_with("sk-ant-") && !t.starts_with("sk-ant-oat") && !t.starts_with("sk-ant-ort")
}

fn credential_object(credentials: &str) -> Option<Map<String, Value>> {
    if credentials.is_empty() || looks_like_api_key(credentials) {
        return None;
    }
    match serde_json::from_str::<Value>(credentials).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

pub fn shared_credential_fields(credentials: &str) -> Option<Map<String, Value>> {
    let data = credential_object(credentials)?;
    Some(SHARED_CREDENTIAL_KEYS.iter().filter_map(|k| data.get(*k).map(|v| (k.to_string(), v.clone()))).collect())
}

pub fn merge_shared_credential_fields(target: &str, shared: &Map<String, Value>) -> String {
    let Some(t) = credential_object(target) else { return target.to_string() };
    if !t.contains_key("claudeAiOauth") {
        return target.to_string();
    }
    let mut composed: Map<String, Value> = t.iter().filter(|(k, _)| !SHARED_CREDENTIAL_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, v) in shared {
        composed.insert(k.clone(), v.clone());
    }
    let pointer_ok = |p: Option<&Value>| match p {
        None => true,
        Some(Value::Object(m)) => m.keys().all(|k| k == "slot" || k == "key"),
        Some(_) => false,
    };
    if !pointer_ok(shared.get("keychainOverflow")) || !pointer_ok(t.get("keychainOverflow")) {
        composed.remove("keychainOverflow");
        if let Some(v) = t.get("keychainOverflow") {
            composed.insert("keychainOverflow".into(), v.clone());
        }
    }
    crate::pyjson::dumps(&Value::Object(composed))
}

/// The live credential: `Some("")` when absent, `None` when unreadable.
pub fn read_active() -> Option<String> {
    let path = paths::credentials_path();
    if path.exists() {
        match fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => return Some(text),
            Ok(_) => {}
            Err(e) => {
                log::error(format!("Failed to read credentials file: {e}"));
                return None;
            }
        }
    }
    let key = read_global_config()
        .and_then(|c| c.get("primaryApiKey").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    Some(key)
}

pub fn read_global_config() -> Option<Map<String, Value>> {
    let path = paths::global_config_path();
    if !path.exists() {
        return None;
    }
    match fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => Some(m),
        _ => {
            log::warn(format!("Failed to read global config: {}", path.display()));
            None
        }
    }
}

fn update_global_config(mutate: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
    let path = paths::global_config_path();
    let data = read_global_config();
    if data.is_none() && path.exists() {
        return Err(format!("{} exists but could not be read — refusing to overwrite it. Move or repair the file, then retry.", path.display()));
    }
    let mut data = data.unwrap_or_default();
    mutate(&mut data);
    if let Some(p) = path.parent() {
        let _ = fs::create_dir_all(p);
    }
    fsutil::write_json(&path, &Value::Object(data)).map_err(|e| e.to_string())
}

/// Write the live store (OAuth JSON to the credentials file; an API key into
/// the global config, as Claude Code's managed-key path expects).
pub fn write_active(credentials: &str) -> Result<(), String> {
    if looks_like_api_key(credentials) {
        let key = credentials.trim().to_string();
        let approved: String = key.chars().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect();
        update_global_config(|cfg| {
            let mut responses = cfg.get("customApiKeyResponses").and_then(Value::as_object).cloned().unwrap_or_default();
            let mut list = responses.get("approved").and_then(Value::as_array).cloned().unwrap_or_default();
            if !list.iter().any(|v| v.as_str() == Some(approved.as_str())) {
                list.push(json!(approved));
            }
            responses.insert("approved".into(), Value::Array(list));
            responses.entry("rejected").or_insert(json!([]));
            cfg.insert("customApiKeyResponses".into(), Value::Object(responses));
            cfg.insert("primaryApiKey".into(), json!(key));
        })?;
        let path = paths::credentials_path();
        if path.exists() {
            if let Err(e) = fs::remove_file(&path) {
                log::warn(format!("Failed to remove credentials file: {e}"));
            }
        }
        return Ok(());
    }
    let path = paths::credentials_path();
    if let Some(p) = path.parent() {
        let _ = fs::create_dir_all(p);
    }
    fsutil::atomic_write(&path, credentials.as_bytes()).map_err(|e| format!("Failed to write credentials: {e}"))?;
    // Clear a managed API key so the OAuth login wins.
    let path = paths::global_config_path();
    match read_global_config() {
        None if path.exists() => log::warn("Could not clear primaryApiKey: the global config exists but could not be read"),
        Some(cfg) if cfg.get("primaryApiKey").map(|v| !v.is_null()).unwrap_or(false) => {
            if let Err(e) = update_global_config(|c| {
                c.remove("primaryApiKey");
            }) {
                log::warn(format!("Failed to clear primaryApiKey: {e}"));
            }
        }
        _ => {}
    }
    Ok(())
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(credentials_dir: PathBuf) -> Self {
        Store { dir: credentials_dir }
    }

    pub fn enc_path(&self, num: &str, email: &str) -> PathBuf {
        self.dir.join(format!(".creds-{num}-{email}.enc"))
    }
    fn prev_path(&self, num: &str, email: &str) -> PathBuf {
        self.dir.join(format!(".creds-{num}-{email}.enc.prev"))
    }

    fn b64_write(&self, target: &Path, credentials: &str) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fsutil::atomic_write(target, B64.encode(credentials.as_bytes()).as_bytes())
    }

    fn b64_read(path: &Path) -> Result<Option<String>, ()> {
        match fs::read(path) {
            Ok(bytes) => {
                let trimmed: Vec<u8> = bytes.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
                match B64.decode(&trimmed).ok().and_then(|d| String::from_utf8(d).ok()) {
                    Some(s) if !s.is_empty() => Ok(Some(s)),
                    _ => {
                        log::warn(format!("Failed to read credentials file: {}", path.display()));
                        Ok(None)
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => {
                log::warn(format!("Failed to read credentials file: {e}"));
                Err(())
            }
        }
    }

    /// `(value, unreadable)`; an absent backup is `("", false)`.
    pub fn read_ex(&self, num: &str, email: &str) -> (String, bool) {
        match Self::b64_read(&self.enc_path(num, email)) {
            Ok(Some(s)) => (s, false),
            Ok(None) => (String::new(), false),
            Err(()) => (String::new(), true),
        }
    }

    pub fn read(&self, num: &str, email: &str) -> String {
        self.read_ex(num, email).0
    }

    pub fn write(&self, num: &str, email: &str, credentials: &str) -> std::io::Result<()> {
        // Keep the generation being replaced as `.prev`.
        let (current, unreadable) = self.read_ex(num, email);
        if unreadable {
            log::info(format!("Could not retain previous credential generation for account {num}: the current backup exists but could not be read (not absent) — no .prev recovery copy will exist for this write"));
        } else if !current.is_empty() && current != credentials {
            if let Err(e) = self.b64_write(&self.prev_path(num, email), &current) {
                log::warn(format!("Failed to retain previous credential generation for account {num}: {e}"));
            }
        }
        self.b64_write(&self.enc_path(num, email), credentials).map_err(|e| {
            log::warn(format!("Failed to write credentials file: {e}"));
            e
        })
    }

    pub fn delete(&self, num: &str, email: &str) {
        let mut nums = vec![num.to_string()];
        if num != "None" {
            nums.push("None".into());
        }
        for n in nums {
            let p = self.enc_path(&n, email);
            if p.exists() {
                if let Err(e) = fs::remove_file(&p) {
                    log::warn(format!("Failed to delete credentials file: {e}"));
                }
            }
            self.delete_prev(&n, email);
        }
    }

    pub fn delete_strict(&self, num: &str, email: &str) -> Result<(), String> {
        self.delete(num, email);
        let (v, unreadable) = self.read_ex(num, email);
        if !v.is_empty() || unreadable {
            return Err(format!("Could not clear stored credentials for slot {num} ({email}) — aborting before commit"));
        }
        Ok(())
    }

    pub fn delete_prev(&self, num: &str, email: &str) {
        let p = self.prev_path(num, email);
        if p.exists() {
            if let Err(e) = fs::remove_file(&p) {
                log::warn(format!("Failed to delete .prev file: {e}"));
            }
        }
    }

    // ---- unclaimed stash -------------------------------------------------

    fn manifest_path(&self) -> PathBuf {
        self.dir.join(".unclaimed-manifest.json")
    }
    fn entry_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!(".unclaimed-{id}.enc"))
    }

    /// `(entries, verdict)` with verdict `ok` | `unreadable` | `corrupt`.
    pub fn read_manifest_ex(&self) -> (Map<String, Value>, &'static str) {
        let raw = match fs::read(self.manifest_path()) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Map::new(), "ok"),
            Err(e) => {
                log::warn(format!("Unclaimed manifest unreadable: {e}"));
                return (Map::new(), "unreadable");
            }
        };
        match serde_json::from_slice::<Value>(&raw).ok().and_then(|v| v.get("entries").cloned()) {
            Some(Value::Object(m)) => (m, "ok"),
            _ => {
                log::warn("Failed to read unclaimed manifest");
                (Map::new(), "corrupt")
            }
        }
    }

    pub fn stash_entry_files_exist(&self) -> bool {
        match fs::read_dir(&self.dir) {
            Ok(rd) => rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.starts_with(".unclaimed-") && n.ends_with(".enc")
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        }
    }

    fn mutate_manifest(&self, f: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let lock_path = self.dir.join(".unclaimed-manifest.lock");
        let _g = FileLock::acquire(&lock_path).map_err(|e| e.0)?;
        let (mut entries, verdict) = self.read_manifest_ex();
        if verdict == "unreadable" {
            return Err("the unclaimed manifest is unreadable; refusing to rewrite it from an empty read".into());
        }
        let path = self.manifest_path();
        if path.exists() && verdict == "corrupt" {
            let aside = path.with_file_name(format!(".unclaimed-manifest.json.corrupt-{}", oauth::now_s() as i64));
            let _ = fs::rename(&path, &aside);
        }
        f(&mut entries);
        fsutil::write_json_private_dir(&path, &json!({"schemaVersion": 1, "entries": Value::Object(entries)})).map_err(|e| e.to_string())
    }

    pub fn write_unclaimed(&self, credentials: &str, context: Map<String, Value>) -> Result<String, String> {
        use sha2::Digest;
        let ts = chrono::Utc::now().format("%Y%m%dT%H%M%S").to_string();
        let digest = format!("{:x}", sha2::Sha256::digest(credentials.as_bytes()));
        let id = format!("{ts}-{}-{:06x}", &digest[..12], fastrand::u32(..0x1000000));
        self.b64_write(&self.entry_path(&id), credentials).map_err(|e| e.to_string())?;
        let mut row = Map::new();
        row.insert("createdAt".into(), json!(oauth::utc_timestamp_now()));
        row.extend(context);
        let id2 = id.clone();
        self.mutate_manifest(move |entries| {
            entries.insert(id2, Value::Object(row));
        })?;
        Ok(id)
    }

    pub fn list_unclaimed(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.read_manifest_ex().0.keys().cloned().collect();
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if let Some(id) = n.strip_prefix(".unclaimed-").and_then(|r| r.strip_suffix(".enc")) {
                    if !ids.iter().any(|x| x == id) {
                        ids.push(id.to_string());
                    }
                }
            }
        }
        ids.sort();
        ids
    }

    /// `(credentials, unreadable)`.
    pub fn read_unclaimed(&self, id: &str) -> (String, bool) {
        match Self::b64_read(&self.entry_path(id)) {
            Ok(Some(s)) => (s, false),
            Ok(None) => (String::new(), false),
            Err(()) => (String::new(), true),
        }
    }

    pub fn remove_unclaimed(&self, id: &str) {
        if let Err(e) = fs::remove_file(self.entry_path(id)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn(format!("Failed to remove unclaimed credential {id}: {e}"));
            }
        }
    }
}
