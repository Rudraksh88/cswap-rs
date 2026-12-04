//! Account orchestration, part 1: the registry, live-login attribution and
//! the usage collector with its two refresh paths (the consume gate for
//! stored logins, the locked refresh for the live one). Port of the
//! corresponding parts of claude_swap/switcher.py.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::creds::{self, looks_like_api_key};
use crate::fsutil;
use crate::jsonout as J;
use crate::lock::{claude_config_lock, claude_credentials_lock, FileLock};
use crate::log;
use crate::oauth::{self, fp, num, RefreshOutcome};
use crate::paths;
use crate::poll;
use crate::settings;
use crate::store::{FetchRecord, Identities, UsageEntry, UsageStore};
use crate::subscription::{self, PlanStore};

const FETCH_STAGGER_S: f64 = 0.25;
const DEMOTING_STASH_REASONS: &[&str] =
    &["consume-gate-persist-failed", "consume-gate-persist-lock-failed", "consume-gate-unpersisted", "consume-gate-store-unreadable"];

#[derive(Debug)]
pub struct CsError {
    pub kind: &'static str,
    pub msg: String,
}

impl std::fmt::Display for CsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

#[macro_export]
macro_rules! cserr {
    ($kind:expr, $($arg:tt)*) => { $crate::switcher::CsError { kind: $kind, msg: format!($($arg)*) } };
}

impl From<crate::lock::LockError> for CsError {
    fn from(e: crate::lock::LockError) -> Self {
        CsError { kind: "LockError", msg: e.0 }
    }
}

pub type R<T> = Result<T, CsError>;

/// One managed account as a collect pass sees it.
#[derive(Clone, Debug)]
pub struct Info {
    pub num: i64,
    pub email: String,
    pub org_name: String,
    pub org_uuid: String,
    pub active: bool,
    pub creds: String,
    pub alias: String,
    /// Active row only: the live store could not be read.
    pub active_unreadable: bool,
}

impl Info {
    pub fn key(&self) -> String {
        self.num.to_string()
    }
}

pub struct Switcher {
    pub backup_dir: PathBuf,
    pub sequence_file: PathBuf,
    pub configs_dir: PathBuf,
    pub credentials_dir: PathBuf,
    pub lock_file: PathBuf,
    pub usage: UsageStore,
    pub store: creds::Store,
    probe_verdicts: Mutex<HashMap<String, bool>>,
    provenance_warned: Mutex<HashSet<String>>,
}

pub type Data = Map<String, Value>;

pub fn accounts(data: &Data) -> Map<String, Value> {
    data.get("accounts").and_then(Value::as_object).cloned().unwrap_or_default()
}

pub fn acct_str(data: &Data, num: &str, key: &str) -> String {
    data.get("accounts").and_then(|a| a.get(num)).and_then(|a| a.get(key)).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn sequence(data: &Data) -> Vec<i64> {
    data.get("sequence").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default()
}

impl Switcher {
    pub fn new() -> Self {
        let backup_dir = paths::backup_root();
        Switcher {
            sequence_file: backup_dir.join("sequence.json"),
            configs_dir: backup_dir.join("configs"),
            credentials_dir: backup_dir.join("credentials"),
            lock_file: backup_dir.join(".lock"),
            usage: UsageStore::new(&backup_dir.join("cache")),
            store: creds::Store::new(backup_dir.join("credentials")),
            backup_dir,
            probe_verdicts: Mutex::new(HashMap::new()),
            provenance_warned: Mutex::new(HashSet::new()),
        }
    }

    // ---- registry ----------------------------------------------------------

    /// Strict read: an unparseable registry is an error, never "empty".
    pub fn seq(&self) -> R<Option<Data>> {
        if !self.sequence_file.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&self.sequence_file)
            .map_err(|e| cserr!("ConfigError", "{} exists but could not be read ({e}). Fix what is blocking the read, then retry.", self.sequence_file.display()))?;
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(Some(m)),
            Ok(_) => Err(cserr!("ConfigError", "{} is not a JSON object. Repair or move it, then retry.", self.sequence_file.display())),
            Err(e) => Err(cserr!("ConfigError", "{} exists but could not be parsed ({e}). Repair or move it, then retry — refusing to overwrite it unread.", self.sequence_file.display())),
        }
    }

    pub fn seq_or_empty(&self) -> Data {
        self.seq().ok().flatten().unwrap_or_default()
    }

    pub fn write_seq(&self, data: &Data) -> R<()> {
        fsutil::write_json(&self.sequence_file, &Value::Object(data.clone())).map_err(|e| cserr!("ConfigError", "Could not write {}: {e}", self.sequence_file.display()))
    }

    pub fn setup_directories(&self) {
        for d in [&self.backup_dir, &self.configs_dir, &self.credentials_dir] {
            let _ = fsutil::mkdir_private(d);
        }
    }

    pub fn init_sequence_file(&self) -> R<()> {
        if !self.sequence_file.exists() {
            let data = json!({"activeAccountNumber": null, "lastUpdated": oauth::utc_timestamp_now(), "sequence": [], "accounts": {}});
            self.write_seq(data.as_object().unwrap())?;
        }
        Ok(())
    }

    pub fn config_path(&self, num: &str, email: &str) -> PathBuf {
        self.configs_dir.join(format!(".claude-config-{num}-{email}.json"))
    }

    pub fn read_account_config(&self, num: &str, email: &str) -> String {
        fs::read_to_string(self.config_path(num, email)).unwrap_or_default()
    }

    pub fn write_account_config(&self, num: &str, email: &str, config: &str) -> R<()> {
        fsutil::atomic_write(&self.config_path(num, email), config.as_bytes()).map_err(|e| cserr!("ConfigError", "Could not write config backup: {e}"))
    }

    pub fn write_account_credentials(&self, num: &str, email: &str, credentials: &str) -> R<()> {
        self.store.write(num, email, credentials).map_err(|e| cserr!("CredentialWriteError", "Failed to write credentials file: {e}"))
    }

    pub fn session_dir(&self, num: &str, email: &str) -> PathBuf {
        let slug: String = email.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
        self.backup_dir.join("sessions").join(format!("{num}-{slug}"))
    }

    pub fn find_account_slot(data: &Data, email: &str, org: &str) -> Option<String> {
        accounts(data).iter().find_map(|(n, a)| {
            (a.get("email").and_then(Value::as_str) == Some(email) && a.get("organizationUuid").and_then(Value::as_str).unwrap_or("") == org).then(|| n.clone())
        })
    }

    pub fn account_identity(&self, num: &str) -> (String, String, String) {
        let data = self.seq_or_empty();
        (acct_str(&data, num, "email"), acct_str(&data, num, "organizationUuid"), acct_str(&data, num, "uuid").trim().to_string())
    }

    pub fn disabled(data: &Data, num: &str) -> bool {
        data.get("accounts").and_then(|a| a.get(num)).and_then(|a| a.get("disabled")).map(|v| v.as_bool().unwrap_or(!v.is_null())).unwrap_or(false)
    }

    pub fn threshold_of(data: &Data, num: &str) -> Option<f64> {
        let v = num_of(data, num, "threshold")?;
        (40.0..=99.9).contains(&v).then_some(v)
    }

    pub fn account_kind(data: &Data, num: &str) -> &'static str {
        if acct_str(data, num, "kind") == "api_key" {
            "api_key"
        } else {
            "oauth"
        }
    }

    pub fn account_is_switchable(&self, data: &Data, num: &str) -> bool {
        let email = acct_str(data, num, "email");
        if !accounts(data).contains_key(num) {
            return false;
        }
        !self.store.read(num, &email).is_empty() && !self.read_account_config(num, &email).is_empty()
    }

    pub fn find_by_alias(data: &Data, alias: &str) -> Option<String> {
        if alias.is_empty() {
            return None;
        }
        let key = alias.to_lowercase();
        accounts(data).iter().find_map(|(n, a)| (a.get("alias").and_then(Value::as_str).map(str::to_lowercase).as_deref() == Some(key.as_str())).then(|| n.clone()))
    }

    pub fn resolve_identifier(data: &Data, identifier: &str) -> R<Option<String>> {
        if !identifier.is_empty() && identifier.chars().all(|c| c.is_ascii_digit()) {
            return Ok(Some(identifier.trim_start_matches('0').to_string()).map(|s| if s.is_empty() { "0".into() } else { s }));
        }
        if let Some(n) = Self::find_by_alias(data, identifier) {
            return Ok(Some(n));
        }
        let matches: Vec<String> = accounts(data).iter().filter(|(_, a)| a.get("email").and_then(Value::as_str) == Some(identifier)).map(|(n, _)| n.clone()).collect();
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches[0].clone())),
            _ => {
                let details: Vec<String> = matches
                    .iter()
                    .map(|n| format!("{n} [{}]", Some(acct_str(data, n, "organizationName")).filter(|s| !s.is_empty()).unwrap_or("personal".into())))
                    .collect();
                Err(cserr!("ConfigError", "Email '{identifier}' is ambiguous — matches accounts: {}. Use account number instead (e.g., cswap switch 1).", details.join(", ")))
            }
        }
    }

    pub fn resolve_account(&self, identifier: &str) -> R<(String, String, String)> {
        let data = self.seq()?.unwrap_or_default();
        let num = Self::resolve_identifier(&data, identifier)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {identifier}"))?;
        if !accounts(&data).contains_key(&num) {
            return Err(cserr!("AccountNotFoundError", "Account-{num} does not exist"));
        }
        Ok((num.clone(), acct_str(&data, &num, "email"), acct_str(&data, &num, "organizationUuid")))
    }

    // ---- the live login ------------------------------------------------------

    pub fn current_identity_triple(&self) -> Option<(String, String, String)> {
        let path = paths::global_config_path();
        if !path.exists() {
            return None;
        }
        let cfg = fsutil::read_json_object(&path)?;
        let oa = cfg.get("oauthAccount")?.as_object()?;
        let email = oa.get("emailAddress").and_then(Value::as_str).filter(|s| !s.is_empty())?.to_string();
        Some((email, oa.get("organizationUuid").and_then(Value::as_str).unwrap_or("").to_string(), oa.get("accountUuid").and_then(Value::as_str).unwrap_or("").to_string()))
    }

    pub fn current_identity(&self) -> Option<(String, String)> {
        self.current_identity_triple().map(|t| (t.0, t.1))
    }

    fn live_identity_matches(&self, email: &str, org: &str) -> bool {
        self.current_identity() == Some((email.to_string(), org.to_string()))
    }

    fn login_ids_fit_slot(account: &Value, account_uuid: &str, org_uuid: &str) -> Option<bool> {
        let own = account.get("uuid").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if own.is_empty() {
            return None;
        }
        if own != account_uuid {
            return Some(false);
        }
        let own_org = account.get("organizationUuid").and_then(Value::as_str).unwrap_or("");
        Some(org_uuid.is_empty() || own_org.is_empty() || org_uuid == own_org)
    }

    fn slot_for_login_ids(data: &Data, account_uuid: &str, org_uuid: &str) -> Option<String> {
        let accts = accounts(data);
        let mut fits: Vec<String> = accts.iter().filter(|(_, a)| Self::login_ids_fit_slot(a, account_uuid, org_uuid) == Some(true)).map(|(n, _)| n.clone()).collect();
        if fits.len() > 1 {
            fits.retain(|n| !org_uuid.is_empty() && acct_str(data, n, "organizationUuid") == org_uuid);
        }
        (fits.len() == 1).then(|| fits.remove(0))
    }

    /// Which slot the live login belongs to, and the live credential read
    /// (`Some(None)` = read attempted, unreadable).
    pub fn active_slot(&self, data: &Data, identity: &(String, String)) -> (Option<String>, Option<Option<String>>) {
        let label_slot = Self::find_account_slot(data, &identity.0, &identity.1);
        let accts = accounts(data);
        if accts.is_empty() {
            return (label_slot, None);
        }
        let active = creds::read_active();
        let Some(live) = active.clone().filter(|s| !s.is_empty()) else { return (label_slot, Some(active)) };
        let mut ruled_out: HashSet<String> = HashSet::new();
        if let Some((acc, org)) = oauth::login_account_ids(&live) {
            if let Some(owner) = Self::slot_for_login_ids(data, &acc, &org) {
                return (Some(owner), Some(active));
            }
            ruled_out = accts.iter().filter(|(_, a)| Self::login_ids_fit_slot(a, &acc, &org) == Some(false)).map(|(n, _)| n.clone()).collect();
        }
        let live_fp = fp(&live);
        let holds = |n: &str| {
            let backup = self.store.read(n, &acct_str(data, n, "email"));
            !backup.is_empty() && (backup == live || fp(&backup) == live_fp)
        };
        if let Some(ls) = &label_slot {
            if !ruled_out.contains(ls) && holds(ls) {
                return (label_slot.clone(), Some(active));
            }
        }
        let holders: Vec<String> = accts.keys().filter(|n| Some(*n) != label_slot.as_ref() && !ruled_out.contains(*n) && holds(n)).cloned().collect();
        if holders.len() == 1 {
            return (Some(holders[0].clone()), Some(active));
        }
        let ls = label_slot.filter(|l| !ruled_out.contains(l));
        (ls, Some(active))
    }

    pub fn current_account_number(&self) -> Option<String> {
        let identity = self.current_identity()?;
        self.active_slot(&self.seq_or_empty(), &identity).0
    }

    pub fn build_accounts_info(&self) -> R<Vec<Info>> {
        let data = self.seq()?.unwrap_or_default();
        let identity = self.current_identity();
        let (active_num, mut active) = match &identity {
            Some(id) => self.active_slot(&data, id),
            None => (None, None),
        };
        let mut out = Vec::new();
        for n in sequence(&data) {
            let key = n.to_string();
            let is_active = Some(&key) == active_num.as_ref();
            let email = Some(acct_str(&data, &key, "email")).filter(|s| !s.is_empty()).unwrap_or("unknown".into());
            let (creds, unreadable) = if is_active {
                let a = active.get_or_insert_with(creds::read_active).clone();
                (a.clone().unwrap_or_default(), a.is_none())
            } else {
                (self.store.read(&key, &email), false)
            };
            out.push(Info {
                num: n,
                email,
                org_name: acct_str(&data, &key, "organizationName"),
                org_uuid: acct_str(&data, &key, "organizationUuid"),
                active: is_active,
                creds,
                alias: acct_str(&data, &key, "alias"),
                active_unreadable: unreadable,
            });
        }
        Ok(out)
    }

    // ---- usage collection --------------------------------------------------

    fn lineage_key(&self, num: &str, email: &str, fingerprint: &str) -> String {
        let (e, o, u) = self.account_identity(num);
        [num, email, &e, &o, &u, fingerprint].join("\u{1f}")
    }

    pub(crate) fn verdict(&self, num: &str, email: &str, creds: &str) -> Option<bool> {
        let key = self.lineage_key(num, email, &fp(creds));
        self.probe_verdicts.lock().unwrap().get(&key).copied()
    }

    fn set_verdict(&self, num: &str, email: &str, creds: &str, v: bool) {
        let key = self.lineage_key(num, email, &fp(creds));
        self.probe_verdicts.lock().unwrap().insert(key, v);
    }

    fn warn_once(&self, key: String, msg: String) {
        if self.provenance_warned.lock().unwrap().insert(key) {
            log::warn(msg);
        }
    }

    fn unwarn(&self, key: &str) {
        self.provenance_warned.lock().unwrap().remove(key);
    }

    fn static_sentinel(&self, i: &Info) -> Option<&'static str> {
        if looks_like_api_key(&i.creds) {
            return Some(J::API_KEY);
        }
        if i.creds.is_empty() || oauth::extract_access_token(&i.creds).is_none() {
            if i.active && i.active_unreadable {
                return Some(J::KEYCHAIN_UNAVAILABLE);
            }
            if !i.active && self.store.read_ex(&i.key(), &i.email).1 {
                return Some(J::KEYCHAIN_UNAVAILABLE);
            }
            return Some(J::NO_CREDENTIALS);
        }
        None
    }

    fn entry_token_dead(&self, e: &UsageEntry, i: &Info, stored: &str) -> bool {
        if !e.token_dead(None) {
            return false;
        }
        if e.token_dead(oauth::credential_fingerprint(stored).as_deref()) {
            return true;
        }
        let (backup, unreadable) = self.store.read_ex(&i.key(), &i.email);
        if unreadable {
            return true;
        }
        !backup.is_empty() && e.token_dead(oauth::credential_fingerprint(&backup).as_deref())
    }

    fn active_login_replaced(&self, e: &UsageEntry, i: &Info) -> bool {
        if !i.active {
            return false;
        }
        let Some(live) = oauth::extract_oauth_data(&i.creds) else { return false };
        if !oauth::has_token_pair(&i.creds) || num(live.get("expiresAt")).is_none() || oauth::is_oauth_token_expired(live.get("expiresAt")) {
            return false;
        }
        !e.token_dead(oauth::credential_fingerprint(&i.creds).as_deref())
    }

    fn save_active_login(&self, i: &Info, claim_id: &str) -> bool {
        let key = i.key();
        self.resync_rotated_backup(&key, &i.email, &i.org_uuid, &i.creds);
        let (backup, unreadable) = self.store.read_ex(&key, &i.email);
        if unreadable || backup.is_empty() || fp(&backup) != fp(&i.creds) {
            return false;
        }
        let ids: Identities = [(key.clone(), (i.email.clone(), i.org_uuid.clone()))].into_iter().collect();
        let claims: HashMap<String, String> = [(key.clone(), claim_id.to_string())].into_iter().collect();
        self.usage.clear_dead_token(&[key.clone()], &ids, Some(&claims)).contains(&key)
    }

    /// The store-backed collect pass. `fetch = None` makes every account a
    /// candidate that is due by its poll plan; `Some(set)` forces those.
    pub fn collect_usage_entries(&self, infos: &[Info], fetch: Option<&HashSet<String>>, scheduled: bool) -> HashMap<String, UsageEntry> {
        let identities: Identities = infos.iter().map(|i| (i.key(), (i.email.clone(), i.org_uuid.clone()))).collect();
        let by_num: BTreeMap<String, &Info> = infos.iter().map(|i| (i.key(), i)).collect();
        let pi = settings::poll_inputs(&self.backup_dir);
        let mut sentinels: HashMap<String, String> = HashMap::new();
        for (n, i) in &by_num {
            if let Some(s) = self.static_sentinel(i) {
                sentinels.insert(n.clone(), s.into());
            }
        }
        let mut entries = self.usage.entries(&identities, &pi.models);
        let mut relogged: HashSet<String> = HashSet::new();
        for (n, i) in &by_num {
            if sentinels.contains_key(n) {
                continue;
            }
            let e = &entries[n];
            if self.entry_token_dead(e, i, &i.creds) {
                if self.active_login_replaced(e, i) {
                    relogged.insert(n.clone());
                } else {
                    sentinels.insert(n.clone(), J::RELOGIN_REQUIRED.into());
                }
            } else if e.auth_dead_strikes > 0 && e.token_dead(None) {
                let one: Identities = [(n.clone(), identities[n].clone())].into_iter().collect();
                self.usage.clear_dead_token(&[n.clone()], &one, Some(&HashMap::new()));
                entries = self.usage.entries(&identities, &pi.models);
            }
        }
        let requested: Vec<String> = by_num.keys().filter(|n| !sentinels.contains_key(*n) && fetch.map(|f| f.contains(*n)).unwrap_or(true)).cloned().collect();
        let claims = match fetch {
            None => self.usage.reserve(&requested, &identities, true, true, &relogged),
            Some(_) => self.usage.reserve(&requested, &identities, false, scheduled, &relogged),
        };
        let now = oauth::now_s();
        for (n, i) in &by_num {
            if sentinels.contains_key(n) || !i.active || claims.contains_key(n) || entries[n].held(now) {
                continue;
            }
            if let Some(o) = oauth::extract_oauth_data(&i.creds) {
                if oauth::is_oauth_token_expired(o.get("expiresAt")) {
                    sentinels.insert(n.clone(), J::TOKEN_EXPIRED.into());
                }
            }
        }
        let mut accepted: HashSet<String> = HashSet::new();
        if !claims.is_empty() {
            let pre = entries.clone();
            let claimed: Vec<&Info> = by_num.iter().filter(|(n, _)| claims.contains_key(*n)).map(|(_, i)| *i).collect();
            let records = self.run_usage_fetches(&claimed, &pre, &relogged, &claims);
            let plans = self.plans_after_fetch(&records, &pre, &by_num, &pi);
            accepted = self.usage.record(&records, &identities, Some(&claims), &plans);
            for (n, r) in &records {
                if accepted.contains(n) {
                    if let Some(s) = &r.sentinel {
                        sentinels.insert(n.clone(), s.clone());
                    }
                }
            }
            entries = self.usage.entries(&identities, &pi.models);
            for n in &accepted {
                let i = by_num[n];
                if self.entry_token_dead(&entries[n], i, &i.creds) {
                    sentinels.insert(n.clone(), J::RELOGIN_REQUIRED.into());
                }
            }
        }
        for n in relogged.difference(&accepted) {
            sentinels.insert(n.clone(), J::RELOGIN_REQUIRED.into());
        }
        by_num.keys().map(|n| (n.clone(), entries[n].clone().with_sentinel(sentinels.get(n).cloned()))).collect()
    }

    fn run_usage_fetches(&self, infos: &[&Info], pre: &HashMap<String, UsageEntry>, relogged: &HashSet<String>, claims: &HashMap<String, String>) -> HashMap<String, FetchRecord> {
        let request_log = settings::get(&self.backup_dir, "usage.requestLog").as_bool().unwrap_or(false);
        thread::scope(|scope| {
            let handles: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(idx, info)| {
                    let info = (*info).clone();
                    scope.spawn(move || {
                        if idx > 0 {
                            thread::sleep(Duration::from_secs_f64(idx as f64 * FETCH_STAGGER_S));
                        }
                        let key = info.key();
                        if relogged.contains(&key) && !self.save_active_login(&info, &claims[&key]) {
                            log::info(format!("Account {key}'s new login was not taken up this pass (ownership unverified, a store busy, or the row taken over by another collector); the next attempt waits for the backoff."));
                            return (key, FetchRecord::error("login-unverified"));
                        }
                        let rejected = pre.get(&key).and_then(|e| e.rejected_fingerprint.clone());
                        let rec = self.fetch_account_usage(&info, rejected.as_deref(), request_log);
                        (key, rec)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("usage fetch thread")).collect()
        })
    }

    fn plans_after_fetch(&self, records: &HashMap<String, FetchRecord>, pre: &HashMap<String, UsageEntry>, by_num: &BTreeMap<String, &Info>, pi: &settings::PollInputs) -> HashMap<String, (f64, f64)> {
        let now = oauth::now_s();
        let mut plans = HashMap::new();
        for (n, r) in records {
            if r.sentinel.is_some() || r.error.is_some() {
                continue;
            }
            let before = pre.get(n);
            plans.insert(
                n.clone(),
                poll::plan_after_fetch(poll::PlanInputs {
                    prev_interval_s: before.and_then(|b| b.poll_interval_s),
                    prev_usage: before.and_then(|b| b.last_good.as_ref()),
                    new_usage: r.usage.as_ref(),
                    is_active: by_num.get(n).map(|i| i.active).unwrap_or(false),
                    threshold: pi.threshold,
                    weekly_threshold: pi.weekly_threshold,
                    models: &pi.models,
                    recent_429: before.map(|b| b.recent_429(now)).unwrap_or(false),
                    now,
                }),
            );
        }
        plans
    }

    fn fetch_account_usage(&self, i: &Info, rejected_fp: Option<&str>, request_log: bool) -> FetchRecord {
        let key = i.key();
        if i.active {
            return self.fetch_active_usage(&key, &i.email, &i.creds, &i.org_uuid, request_log);
        }
        let _ = rejected_fp;
        let gate = |snapshot: &str| self.consume_backup_grant(&key, &i.email, snapshot);
        let o = oauth::try_fetch_usage_for_account(&key, &i.creds, false, Some(&gate), request_log);
        FetchRecord { usage: o.usage, error: o.error, retry_after_s: o.retry_after_s, struck_fp: o.struck_fp, ..Default::default() }
    }

    // ---- consume gate (stored logins) ----------------------------------------

    fn live_login_holds(&self, credentials: &str) -> Option<bool> {
        let rt = oauth::extract_oauth_data(credentials).and_then(|o| o.get("refreshToken").and_then(Value::as_str).map(|s| !s.is_empty())).unwrap_or(false);
        if !rt {
            return Some(false);
        }
        let live = creds::read_active()?;
        Some(!live.is_empty() && fp(&live) == fp(credentials))
    }

    pub fn adopt_stashed_successor(&self, num: &str, email: &str, current: &str) -> R<Option<String>> {
        let Some(cur_fp) = oauth::credential_fingerprint(current) else { return Ok(None) };
        let (manifest, verdict) = self.store.read_manifest_ex();
        if verdict == "unreadable" || (verdict == "corrupt" && self.store.stash_entry_files_exist()) {
            return Err(cserr!("CredentialReadError", "the unclaimed manifest is {verdict} and stashed entry files exist; deferring account {num}'s adoption (`cswap unclaimed` lists them, `--purge` drops one)"));
        }
        let mut deferred: Option<String> = None;
        for (id, meta) in &manifest {
            if meta.get("configSlot").and_then(Value::as_str) != Some(num) {
                continue;
            }
            if meta.get("consumedFp").and_then(Value::as_str) != Some(cur_fp.as_str()) {
                if meta.get("reason").and_then(Value::as_str) == Some("consume-gate-cas-conflict") {
                    self.store.remove_unclaimed(id);
                    log::info(format!("Retired account {num}'s CAS-conflict stash entry: its generation was superseded by the writer that won the race, so no pass can ever adopt it."));
                } else {
                    let (c, unreadable) = self.store.read_unclaimed(id);
                    if c.is_empty() && !unreadable {
                        self.store.remove_unclaimed(id);
                        log::info(format!("Retired account {num}'s byte-less stash entry: its credential is gone and its generation has passed, so no pass could ever adopt it."));
                    }
                }
                continue;
            }
            let (c, unreadable) = self.store.read_unclaimed(id);
            if unreadable {
                deferred.get_or_insert(id.clone());
                continue;
            }
            if c.is_empty() {
                self.store.remove_unclaimed(id);
                continue;
            }
            self.write_account_credentials(num, email, &c)?;
            self.store.remove_unclaimed(id);
            log::info(format!(
                "Adopted account {num}'s stashed successor ({}): the stored generation was already consumed by the gate pass that stashed it.",
                meta.get("reason").and_then(Value::as_str).unwrap_or("unknown")
            ));
            return Ok(Some(c));
        }
        if let Some(id) = deferred {
            return Err(cserr!("CredentialReadError", "stash entry {id} for account {num} is unreadable; deferring adoption rather than discarding its generation"));
        }
        Ok(None)
    }

    /// Refresh a stored (non-live) login: re-read the freshest copy under the
    /// slot lock, never consume a superseded snapshot, persist by CAS.
    pub fn consume_backup_grant(&self, num: &str, email: &str, snapshot: &str) -> RefreshOutcome {
        let consume_path = self.credentials_dir.join(format!(".consume-{num}.lock"));
        let Ok(Some(_consume)) = FileLock::try_acquire(&consume_path, FileLock::DEFAULT_TIMEOUT) else {
            log::info(format!("Another consume is in flight for account {num}; deferring to the next pass."));
            return RefreshOutcome::err("consume-busy");
        };
        let pre = (|| -> Result<(String, String), RefreshOutcome> {
            let _g = FileLock::acquire(&self.lock_file).map_err(|_| {
                log::info(format!("Slot lock held elsewhere; deferring account {num}'s backup refresh to the next pass."));
                RefreshOutcome::err("transient")
            })?;
            let (mut current, unreadable) = self.store.read_ex(num, email);
            if unreadable {
                return Err(RefreshOutcome::err("transient"));
            }
            match self.adopt_stashed_successor(num, email, &current) {
                Ok(Some(adopted)) => current = adopted,
                Ok(None) => {}
                Err(_) => return Err(RefreshOutcome::err("stash-unreadable")),
            }
            if current.is_empty() {
                log::info(format!("Account {num}'s stored credential is gone; deferring the refresh rather than consuming a grant for a slot that no longer exists."));
                return Err(RefreshOutcome::err("transient"));
            }
            let consumed = fp(&current);
            Ok((current, consumed))
        })();
        let (refresh_input, consumed_fp) = match pre {
            Ok(v) => v,
            Err(o) => return o,
        };
        let input_oauth = oauth::extract_oauth_data(&refresh_input).unwrap_or_default();
        let input_at = input_oauth.get("accessToken").and_then(Value::as_str).unwrap_or("");
        let snap_at = oauth::extract_access_token(snapshot).unwrap_or_default();
        if !input_at.is_empty() && !snap_at.is_empty() && input_at != snap_at && !oauth::is_oauth_token_expired(input_oauth.get("expiresAt")) {
            return RefreshOutcome { credentials: Some(refresh_input), consumed_fp: Some(consumed_fp), ..Default::default() };
        }
        match self.live_login_holds(&refresh_input) {
            None => {
                log::info(format!("Live credential unreadable; deferring account {num}'s backup refresh to the next pass."));
                return RefreshOutcome::err("transient");
            }
            Some(true) => {
                log::info(format!("Account {num}'s stored login is the live login; leaving its renewal to Claude Code."));
                return RefreshOutcome { error: Some("live-login".into()), consumed_fp: Some(consumed_fp), ..Default::default() };
            }
            Some(false) => {}
        }
        log::info(format!("Refresh starting for account {num} ({}).", oauth::fp_head(Some(&consumed_fp))));
        let mut result = oauth::try_refresh(&refresh_input, 10.0);
        let Some(successor) = result.credentials.clone().filter(|_| result.error.is_none()) else {
            log::info(format!("Refresh for account {num} ended without a successor ({}).", result.error.clone().unwrap_or("empty reply".into())));
            result.consumed_fp = Some(consumed_fp);
            return result;
        };
        let mut stashed_reason = String::new();
        let stash = |reason: &str, note: String, stashed_reason: &mut String| -> R<()> {
            let mut ctx = Map::new();
            ctx.insert("reason".into(), json!(reason));
            ctx.insert("configSlot".into(), json!(num));
            ctx.insert("consumedFp".into(), json!(consumed_fp));
            ctx.insert("fingerprint".into(), json!(fp(&successor)));
            self.store.write_unclaimed(&successor, ctx).map_err(|e| cserr!("CredentialWriteError", "{e}"))?;
            *stashed_reason = reason.to_string();
            log::warn(note);
            Ok(())
        };
        let mut outcome_creds = successor.clone();
        let persisted: R<()> = (|| {
            match FileLock::acquire(&self.lock_file) {
                Err(_) => stash("consume-gate-persist-lock-failed", format!("Slot lock unavailable after consuming account {num}'s grant; successor stashed for the next pass."), &mut stashed_reason),
                Ok(_g) => {
                    let (store_now, store_unreadable) = self.store.read_ex(num, email);
                    if store_unreadable {
                        stash("consume-gate-store-unreadable", format!("Account {num}'s stored credential was unreadable after a refresh POST; successor stashed, nothing rewritten."), &mut stashed_reason)
                    } else if store_now.is_empty() {
                        stash("consume-gate-slot-removed", format!("Account {num}'s stored credential disappeared during a refresh POST; successor stashed, nothing rewritten."), &mut stashed_reason)
                    } else if fp(&store_now) != consumed_fp {
                        outcome_creds = store_now;
                        stash("consume-gate-cas-conflict", format!("Backup lineage for account {num} moved during a refresh POST; successor stashed, adopting the newer store credential."), &mut stashed_reason)
                    } else {
                        self.write_account_credentials(num, email, &successor)?;
                        log::info(format!("Refresh for account {num} saved its successor ({}).", oauth::fp_head(oauth::credential_fingerprint(&successor).as_deref())));
                        Ok(())
                    }
                }
            }
        })();
        if persisted.is_err() {
            log::warn(format!("Persisting account {num}'s refreshed credential failed; stashing instead."));
            if stash("consume-gate-persist-failed", format!("Persist failed after consuming account {num}'s grant; successor stashed for the next pass."), &mut stashed_reason).is_err() {
                stashed_reason = "consume-gate-unpersisted".into();
                log::error(format!("Account {num}'s consumed successor could not be persisted or stashed — it survives only for this pass. Fix the storage failure, then `cswap login {num}` if the slot strikes."));
            }
        }
        if DEMOTING_STASH_REASONS.contains(&stashed_reason.as_str()) {
            return RefreshOutcome {
                credentials: Some(outcome_creds),
                error: Some("transient".into()),
                token_account: result.token_account,
                consumed_fp: Some(consumed_fp),
                stashed: stashed_reason != "consume-gate-unpersisted",
            };
        }
        RefreshOutcome { credentials: Some(outcome_creds), error: None, token_account: result.token_account, consumed_fp: Some(consumed_fp), stashed: false }
    }

    // ---- the live login's usage and refresh ---------------------------------

    pub fn backfill_account_uuid(&self, num: &str, uuid: &str, expected_email: &str, expected_org: &str) {
        if uuid.is_empty() {
            return;
        }
        let Ok(_g) = FileLock::acquire(&self.lock_file) else { return };
        let Ok(Some(mut data)) = self.seq() else { return };
        let ok = {
            let Some(a) = data.get_mut("accounts").and_then(|a| a.get_mut(num)).and_then(Value::as_object_mut) else { return };
            if a.get("uuid").and_then(Value::as_str).unwrap_or("").trim().is_empty()
                && a.get("email").and_then(Value::as_str) == Some(expected_email)
                && a.get("organizationUuid").and_then(Value::as_str).unwrap_or("") == expected_org
            {
                a.insert("uuid".into(), json!(uuid));
                true
            } else {
                false
            }
        };
        if ok {
            data.insert("lastUpdated".into(), json!(oauth::utc_timestamp_now()));
            let _ = self.write_seq(&data);
        }
    }

    pub fn resolved_matches_slot(&self, num: &str, resolved: &Map<String, Value>) -> Option<bool> {
        let (own_email, own_org, own_uuid) = self.account_identity(num);
        let r_uuid = resolved.get("uuid").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let r_email = resolved.get("email").and_then(Value::as_str).unwrap_or("");
        let r_org = resolved.get("organizationUuid").and_then(Value::as_str);
        if !r_uuid.is_empty() && !own_uuid.is_empty() {
            return Some(r_uuid == own_uuid && (r_org.map(|o| o.is_empty()).unwrap_or(true) || own_org.is_empty() || r_org == Some(own_org.as_str())));
        }
        if !r_email.is_empty() && r_email == own_email {
            let org = r_org?;
            if org == own_org {
                self.backfill_account_uuid(num, &r_uuid, r_email, org);
                return Some(true);
            }
            return Some(false);
        }
        if !r_email.is_empty() && r_org.is_some() {
            return Some(false);
        }
        None
    }

    fn resync_rotated_backup(&self, num: &str, email: &str, org: &str, creds: &str) {
        if !oauth::has_token_pair(creds) {
            return;
        }
        let backup = self.store.read(num, email);
        if !backup.is_empty() && fp(creds) == fp(&backup) {
            return;
        }
        match self.verdict(num, email, creds) {
            Some(false) => return,
            Some(true) => {}
            None => {
                let Some(resolved) = oauth::fetch_oauth_profile(&oauth::extract_access_token(creds).unwrap_or_default()) else {
                    log::debug(format!("Ownership probe for account {num}'s drifted live credential failed; resync skipped this pass."));
                    return;
                };
                let Some(m) = self.resolved_matches_slot(num, &resolved) else { return };
                self.set_verdict(num, email, creds, m);
                if !m {
                    self.warn_once(format!("{num}\u{1f}{email}\u{1f}resync"), format!("Live credential resolves to a different account than Account-{num}'s identity; backup left untouched (foreign credential under a stale config)."));
                    return;
                }
                self.unwarn(&format!("{num}\u{1f}{email}\u{1f}resync"));
            }
        }
        let Ok(_g) = FileLock::acquire(&self.lock_file) else { return };
        let Ok(_c) = claude_credentials_lock() else { return };
        if !self.live_identity_matches(email, org) || self.verdict(num, email, creds) != Some(true) {
            return;
        }
        let Some(live) = creds::read_active().filter(|l| !l.is_empty()) else { return };
        if !oauth::has_token_pair(&live) || fp(&live) != fp(creds) {
            return;
        }
        match self.write_account_credentials(num, email, &live) {
            Ok(()) => log::info(format!("Resynced account {num}'s backup to the rotated live credential (rotation completed outside a collect pass).")),
            Err(e) => log::warn(format!("Backup resync for account {num} failed: {e}")),
        }
    }

    pub fn prepare_for_activation(target: &str, live: Option<&str>) -> String {
        match live.and_then(creds::shared_credential_fields) {
            Some(shared) => creds::merge_shared_credential_fields(target, &shared),
            None => target.to_string(),
        }
    }

    fn fetch_active_usage(&self, num: &str, email: &str, creds: &str, org: &str, request_log: bool) -> FetchRecord {
        let Some(oauth_data) = oauth::extract_oauth_data(creds).filter(|o| o.get("accessToken").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false)) else {
            return FetchRecord::sentinel(J::NO_CREDENTIALS);
        };
        let defer = |r: Option<FetchRecord>| r.unwrap_or_else(|| FetchRecord::sentinel(J::TOKEN_EXPIRED));
        let mut force_refresh: Option<FetchRecord> = None;
        if !oauth::is_oauth_token_expired(oauth_data.get("expiresAt")) {
            let o = oauth::try_fetch_usage_for_account(num, creds, true, None, request_log);
            if o.error.as_deref() != Some("http-401") {
                if o.usage.is_some() {
                    self.resync_rotated_backup(num, email, org, creds);
                    if self.verdict(num, email, creds) == Some(false) {
                        return FetchRecord::sentinel(J::FOREIGN_CREDENTIAL);
                    }
                }
                return FetchRecord { usage: o.usage, error: o.error, retry_after_s: o.retry_after_s, ..Default::default() };
            }
            force_refresh = Some(FetchRecord { error: o.error, retry_after_s: o.retry_after_s, ..Default::default() });
        }
        let backup = self.store.read(num, email);
        let backup_fp = fp(&backup);
        let backup_oauth = oauth::extract_oauth_data(&backup);
        let backup_usable = oauth::has_token_pair(&backup);
        let attributable = creds == backup || fp(creds) == backup_fp;
        if !attributable && !backup_usable {
            self.warn_once(
                format!("{num}\u{1f}{email}\u{1f}unattributable"),
                format!("Active credential does not match Account-{num}'s stored backup and the backup is unusable; cannot refresh (provenance unknown)."),
            );
            return defer(force_refresh);
        }
        self.unwarn(&format!("{num}\u{1f}{email}\u{1f}unattributable"));

        let locked = (|| -> R<Result<String, FetchRecord>> {
            let _consume = FileLock::try_acquire(&self.credentials_dir.join(format!(".consume-{num}.lock")), FileLock::DEFAULT_TIMEOUT)
                .ok()
                .flatten()
                .ok_or_else(|| cserr!("LockError", "consume lock"))?;
            let _g = FileLock::acquire(&self.lock_file)?;
            let _c = claude_credentials_lock()?;
            let Some(live) = creds::read_active() else { return Ok(Err(defer(force_refresh.clone()))) };
            let live_oauth = if live.is_empty() { None } else { oauth::extract_oauth_data(&live) };
            if !self.live_identity_matches(email, org) {
                return Ok(Err(defer(force_refresh.clone())));
            }
            let live_fresh_pair = live_oauth.as_ref().map(|lo| !oauth::is_oauth_token_expired(lo.get("expiresAt"))).unwrap_or(false) && oauth::has_token_pair(&live);
            if live != creds && live_fresh_pair {
                let v = self.verdict(num, email, &live);
                if v == Some(false) {
                    return Ok(Err(FetchRecord::sentinel(J::FOREIGN_CREDENTIAL)));
                }
                if v == Some(true) || fp(&live) == backup_fp {
                    if self.write_account_credentials(num, email, &live).is_err() {
                        log::warn(format!("Backup resync after adopting a rotated credential failed for account {num}; the next expiry may refuse to refresh until a switch resyncs it."));
                    }
                } else {
                    log::debug(format!("Adopted a rotated live credential for account {num} without a lineage verdict; backup resync deferred."));
                }
                return Ok(Ok(live));
            }
            let live_rt = live_oauth.as_ref().and_then(|o| o.get("refreshToken")).and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
            let refresh_input = if live_oauth.is_some() && fp(&live) == backup_fp {
                if live_rt {
                    live.clone()
                } else if backup_usable {
                    backup.clone()
                } else {
                    creds.to_string()
                }
            } else if live.is_empty() {
                if backup_usable {
                    backup.clone()
                } else {
                    creds.to_string()
                }
            } else if live == creds {
                let live_exp = live_oauth.as_ref().and_then(|o| oauth::num(o.get("expiresAt"))).unwrap_or(0.0);
                let backup_exp = backup_oauth.as_ref().and_then(|o| oauth::num(o.get("expiresAt"))).unwrap_or(0.0);
                if live_rt && live_exp > backup_exp {
                    if self.verdict(num, email, &live) == Some(true) {
                        live.clone()
                    } else {
                        self.warn_once(
                            format!("{num}\u{1f}{email}\u{1f}expiry-unattributed"),
                            format!("Live credential is newer than Account-{num}'s backup but its ownership is unverified; refresh deferred to Claude Code's next use."),
                        );
                        return Ok(Err(defer(force_refresh.clone())));
                    }
                } else if backup_usable {
                    backup.clone()
                } else {
                    creds.to_string()
                }
            } else {
                return Ok(Err(defer(force_refresh.clone())));
            };
            let input_oauth = oauth::extract_oauth_data(&refresh_input);
            let restore = refresh_input == backup
                && backup_usable
                && force_refresh.is_none()
                && input_oauth.as_ref().map(|o| !oauth::is_oauth_token_expired(o.get("expiresAt"))).unwrap_or(false);
            let (working, posted) = if restore {
                (backup.clone(), false)
            } else {
                log::info(format!("Refresh starting for account {num} ({}).", oauth::fp_head(oauth::credential_fingerprint(&refresh_input).as_deref())));
                let result = oauth::try_refresh(&refresh_input, 6.0);
                if result.error.is_some() || result.credentials.is_none() {
                    log::info(format!("Refresh for account {num} ended without a successor ({}).", result.error.clone().unwrap_or("empty reply".into())));
                }
                let dead = matches!(result.error.as_deref(), Some("invalid_grant" | "no_refresh_token")) || (result.error.is_none() && result.credentials.is_none());
                if dead {
                    let source_now = if refresh_input == backup { self.store.read(num, email) } else { creds::read_active().unwrap_or_default() };
                    if !source_now.is_empty() && fp(&source_now) != fp(&refresh_input) {
                        return Ok(Err(FetchRecord::error("refresh-failed")));
                    }
                    return Ok(Err(FetchRecord {
                        error: Some(result.error.unwrap_or("invalid_grant".into())),
                        struck_fp: oauth::credential_fingerprint(&refresh_input),
                        ..Default::default()
                    }));
                }
                if result.error.is_some() {
                    return Ok(Err(FetchRecord::error("refresh-failed")));
                }
                let w = result.credentials.unwrap();
                self.set_verdict(num, email, &w, true);
                self.unwarn(&format!("{num}\u{1f}{email}\u{1f}expiry-unattributed"));
                (w, true)
            };
            let mut backup_ok = true;
            if !restore {
                if self.write_account_credentials(num, email, &working).is_err() {
                    backup_ok = false;
                    log::warn(format!("Backup write failed after a consumed refresh for account {num}; attempting the active store."));
                }
            }
            let live_write = if refresh_input != live { Self::prepare_for_activation(&working, Some(&live)) } else { working.clone() };
            let live_ok = match claude_config_lock() {
                Ok(_cfg) => creds::write_active(&live_write).is_ok(),
                Err(_) => false,
            };
            if !live_ok {
                log::warn(format!(
                    "Active-store write failed after a {} for account {num}{}.",
                    if restore { "backup restore" } else { "consumed refresh" },
                    if backup_ok { "" } else { "; the rotated credential was NOT persisted anywhere — re-login may be required" }
                ));
            }
            if posted && (backup_ok || live_ok) {
                log::info(format!("Refresh for account {num} saved its successor ({}).", oauth::fp_head(oauth::credential_fingerprint(&working).as_deref())));
            }
            if !live_ok {
                return Ok(Err(FetchRecord::sentinel(J::TOKEN_EXPIRED)));
            }
            Ok(Ok(working))
        })();
        let working = match locked {
            Ok(Ok(w)) => w,
            Ok(Err(rec)) => return rec,
            Err(e) => {
                log::info(format!("Credential locks held elsewhere ({e}); deferring the active-token refresh for account {num} to the next pass."));
                return defer(force_refresh);
            }
        };
        let o = oauth::try_fetch_usage_for_account(num, &working, true, None, request_log);
        FetchRecord { usage: o.usage, error: o.error, retry_after_s: o.retry_after_s, ..Default::default() }
    }

    // ---- subscription plans -----------------------------------------------------

    fn plan_store(&self) -> PlanStore {
        PlanStore { path: self.backup_dir.join("cache").join("subscription_plans.json") }
    }

    pub fn stored_plans(&self, infos: &[Info]) -> HashMap<String, Map<String, Value>> {
        let records = self.plan_store().load();
        infos
            .iter()
            .filter_map(|i| {
                let r = records.get(&subscription::identity_key(&i.email, &i.org_uuid));
                subscription::valid_record(r).then(|| (i.key(), r.unwrap().as_object().unwrap().clone()))
            })
            .collect()
    }

    pub fn collect_plans(&self, infos: &[Info]) -> HashMap<String, Map<String, Value>> {
        let store = self.plan_store();
        let records = store.load();
        let data = self.seq_or_empty();
        let due: Vec<(&Info, String)> = infos
            .iter()
            .filter(|i| subscription::is_due(records.get(&subscription::identity_key(&i.email, &i.org_uuid)), oauth::now_s()))
            .filter_map(|i| {
                let token = subscription::usable_access_token(&i.creds).or_else(|| if i.active { None } else { subscription::usable_access_token(&self.store.read(&i.key(), &i.email)) });
                token.map(|t| (i, t))
            })
            .collect();
        if !due.is_empty() {
            let updates: Map<String, Value> = thread::scope(|s| {
                let hs: Vec<_> = due
                    .iter()
                    .map(|(i, token)| {
                        let data = &data;
                        s.spawn(move || {
                            let started = oauth::now_s();
                            let f = subscription::fetch_plan(token);
                            let slot_uuid = acct_str(data, &i.key(), "uuid").trim().to_string();
                            let key = subscription::identity_key(&i.email, &i.org_uuid);
                            let v = match &f.plan {
                                Some(plan) if subscription::matches_slot(&f, &slot_uuid, &i.org_uuid) => json!({"plan": plan, "fetchedAt": started}),
                                _ => json!({"retryAt": subscription::next_retry_at(started, f.retry_after_s), "attemptedAt": started}),
                            };
                            (key, v)
                        })
                    })
                    .collect();
                hs.into_iter().filter_map(|h| h.join().ok()).collect()
            });
            store.save(&updates);
        }
        self.stored_plans(infos)
    }
}

pub fn num_of(data: &Data, n: &str, key: &str) -> Option<f64> {
    num(data.get("accounts").and_then(|a| a.get(n)).and_then(|a| a.get(key)))
}
