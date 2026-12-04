//! `cache/usage.json`: last-good readings plus fetch/backoff state, shared
//! with Python cswap under the same `.usage.lock` protocol (port of
//! usage_store.py). Network I/O never happens under the lock.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::fsutil;
use crate::lock::FileLock;
use crate::oauth::{self, num};
use crate::poll::{self, EDGE_BACKOFF_S, EXHAUSTED_INTERVAL_S, JITTER_FRAC, RECENT_429_WINDOW_S, RESET_SLACK_S, SERVE_TTL_S};

pub const SCHEMA_VERSION: i64 = 2;
pub const STALE_OK_S: f64 = 300.0;
pub const CLAIM_TTL_S: f64 = 90.0;
pub const LEGACY_CLAIM_TTL_S: f64 = 10.0;
pub const TRUST_MAX_AGE_S: f64 = 3600.0;
pub const RATE_LIMIT_TRUST_MAX_AGE_S: f64 = 7200.0;
pub const BACKOFF_BASE_S: f64 = 30.0;
pub const BACKOFF_CAP_S: f64 = 600.0;
pub const BACKOFF_MAX_SHIFT: i64 = 32;
pub const RETRY_AFTER_MARGIN_S: f64 = 900.0;
pub const RETRY_AFTER_FLOOR_CAP_S: f64 = 4500.0;
pub const AUTH_DEAD_STRIKES: i64 = 1;
pub const PERMANENT_AUTH_ERRORS: &[&str] = &["invalid_grant", "no_refresh_token"];

pub type Identity = (String, String);
pub type Identities = BTreeMap<String, Identity>;
pub type Row = Map<String, Value>;

fn live_claim(claim_until: Option<f64>, last_attempt_at: Option<f64>, now: f64) -> bool {
    match claim_until {
        Some(c) => now < c,
        None => last_attempt_at.map(|l| now - l < LEGACY_CLAIM_TTL_S).unwrap_or(false),
    }
}

fn int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        _ => 0,
    }
}

#[derive(Debug, Clone, Default)]
pub struct FetchRecord {
    pub usage: Option<Map<String, Value>>,
    pub error: Option<String>,
    pub retry_after_s: Option<f64>,
    pub sentinel: Option<String>,
    pub struck_fp: Option<String>,
    pub rejected_fp: Option<String>,
}

impl FetchRecord {
    pub fn sentinel(s: &str) -> Self {
        FetchRecord { sentinel: Some(s.into()), ..Default::default() }
    }
    pub fn error(e: &str) -> Self {
        FetchRecord { error: Some(e.into()), ..Default::default() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UsageEntry {
    pub sentinel: Option<String>,
    pub last_good: Option<Map<String, Value>>,
    pub fetched_at: Option<f64>,
    pub age_s: Option<f64>,
    pub last_attempt_at: Option<f64>,
    pub consecutive_failures: i64,
    pub last_error: Option<String>,
    pub backoff_until: Option<f64>,
    pub next_poll_at: Option<f64>,
    pub poll_interval_s: Option<f64>,
    pub last_429_at: Option<f64>,
    pub auth_dead_strikes: i64,
    pub struck_fingerprint: Option<String>,
    pub rejected_fingerprint: Option<String>,
    pub trust_extended: bool,
    pub claim_until: Option<f64>,
    pub held_until: Option<f64>,
}

/// What switch decisions run on: a sentinel, a trusted reading, or unknown.
#[derive(Debug, Clone)]
pub enum Decision {
    Sentinel(String),
    Usage(Map<String, Value>),
    Unknown,
}

impl Decision {
    pub fn usage(&self) -> Option<&Map<String, Value>> {
        match self {
            Decision::Usage(u) => Some(u),
            _ => None,
        }
    }
}

impl UsageEntry {
    pub fn in_backoff(&self, now: f64) -> bool {
        self.backoff_until.map(|b| now < b).unwrap_or(false)
    }
    pub fn held(&self, now: f64) -> bool {
        self.held_until.map(|h| now < h).unwrap_or(false)
    }
    pub fn recent_429(&self, now: f64) -> bool {
        let Some(mut anchor) = self.last_429_at else { return false };
        if self.last_error.as_deref() == Some("http-429") {
            if let Some(b) = self.backoff_until.filter(|b| *b > anchor) {
                anchor = b;
            }
        }
        now < anchor + RECENT_429_WINDOW_S
    }
    pub fn token_dead(&self, stored_fp: Option<&str>) -> bool {
        if self.auth_dead_strikes < AUTH_DEAD_STRIKES {
            return false;
        }
        if let (Some(s), Some(struck)) = (stored_fp, self.struck_fingerprint.as_deref()) {
            if s != struck {
                return false;
            }
        }
        true
    }
    pub fn decision(&self) -> Decision {
        if let Some(s) = &self.sentinel {
            return Decision::Sentinel(s.clone());
        }
        match (&self.last_good, self.age_s) {
            (Some(u), Some(age)) if age <= STALE_OK_S || self.trust_extended => Decision::Usage(u.clone()),
            _ => Decision::Unknown,
        }
    }
    pub fn with_sentinel(mut self, s: Option<String>) -> Self {
        if s.is_some() {
            self.sentinel = s;
        }
        self
    }
}

fn plan_oversleeps(next_poll_at: Option<f64>, poll_interval_s: Option<f64>, now: f64) -> bool {
    let Some(next) = next_poll_at else { return false };
    let interval = poll_interval_s.unwrap_or(EXHAUSTED_INTERVAL_S).max(EXHAUSTED_INTERVAL_S);
    next > now + interval * (1.0 + JITTER_FRAC) + RESET_SLACK_S
}

fn rate_limited_trust_ok(last_good: Option<&Map<String, Value>>, age_s: Option<f64>, now: f64, models: &[String]) -> bool {
    let Some(age) = age_s else { return false };
    let ceiling = now + (RATE_LIMIT_TRUST_MAX_AGE_S - age);
    match poll::earliest_reset(last_good, models) {
        Some(soonest) => now < soonest.min(ceiling),
        None => now < ceiling,
    }
}

fn rejection_backoff_until(usage: Option<&Map<String, Value>>, now: f64) -> Option<f64> {
    let ra = num(usage?.get("rejected")?.get("retry_after_s"))?;
    (ra > 0.0).then(|| now + ra.min(RETRY_AFTER_FLOOR_CAP_S))
}

pub fn failure_backoff_s(consecutive_failures: i64, retry_after_s: Option<f64>, rate_limited: bool) -> f64 {
    let shift = (consecutive_failures - 1).clamp(0, BACKOFF_MAX_SHIFT);
    let computed = (BACKOFF_BASE_S * 2f64.powi(shift as i32)).min(BACKOFF_CAP_S);
    let Some(ra) = retry_after_s else { return computed };
    if ra == 0.0 {
        if !rate_limited {
            return computed;
        }
        return computed.max(EDGE_BACKOFF_S).min(BACKOFF_CAP_S);
    }
    let mut asked = ra;
    if ra > BACKOFF_CAP_S && rate_limited {
        asked = ra + RETRY_AFTER_MARGIN_S;
    }
    asked = asked.min(if rate_limited { RETRY_AFTER_FLOOR_CAP_S } else { TRUST_MAX_AGE_S });
    asked.max(computed)
}

fn row_eligible(row: &Row, now: f64, respect_plans: bool, repair_overslept: bool, struck_ok: bool) -> bool {
    if !struck_ok && int(row.get("authDeadStrikes")) >= AUTH_DEAD_STRIKES {
        return false;
    }
    if num(row.get("backoffUntil")).map(|b| now < b).unwrap_or(false) {
        return false;
    }
    if num(row.get("heldUntil")).map(|h| now < h).unwrap_or(false) {
        return false;
    }
    if live_claim(num(row.get("claimUntil")), num(row.get("lastAttemptAt")), now) {
        return false;
    }
    let fetched_at = num(row.get("fetchedAt"));
    let stale = fetched_at.map(|f| now - f > SERVE_TTL_S).unwrap_or(true);
    let next_poll_at = num(row.get("nextPollAt"));
    let poll_due = next_poll_at.map(|n| now >= n).unwrap_or(false);
    let overslept = repair_overslept && plan_oversleeps(next_poll_at, num(row.get("pollIntervalS")), now);
    if respect_plans {
        return stale && (poll_due || next_poll_at.is_none() || overslept);
    }
    if repair_overslept {
        return poll_due || (stale && (next_poll_at.is_none() || overslept));
    }
    poll_due || stale
}

pub struct UsageStore {
    path: PathBuf,
    lock_path: PathBuf,
}

impl UsageStore {
    pub fn new(cache_dir: &Path) -> Self {
        UsageStore { path: cache_dir.join("usage.json"), lock_path: cache_dir.join(".usage.lock") }
    }

    fn read_rows(&self) -> Map<String, Value> {
        let Some(raw) = fsutil::read_json_object(&self.path) else { return Map::new() };
        if raw.get("schemaVersion").and_then(Value::as_i64) != Some(SCHEMA_VERSION) {
            return Map::new();
        }
        match raw.get("accounts") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        }
    }

    fn write_rows(&self, rows: Map<String, Value>) {
        let doc = json!({"schemaVersion": SCHEMA_VERSION, "accounts": Value::Object(rows)});
        if let Err(e) = fsutil::write_json_private_dir(&self.path, &doc) {
            crate::log::warn(format!("Could not write usage store: {e}"));
        }
    }

    fn lock(&self) -> Option<FileLock> {
        FileLock::acquire(&self.lock_path).ok()
    }

    fn matches(row: Option<&Value>, id: &Identity) -> bool {
        match row.and_then(Value::as_object) {
            Some(r) => {
                r.get("email").and_then(Value::as_str) == Some(id.0.as_str())
                    && r.get("organizationUuid").and_then(Value::as_str).unwrap_or("") == id.1
            }
            None => false,
        }
    }

    fn fresh_row(id: &Identity) -> Value {
        json!({"email": id.0, "organizationUuid": id.1})
    }

    pub fn entries(&self, identities: &Identities, models: &[String]) -> HashMap<String, UsageEntry> {
        let now = oauth::now_s();
        let rows = self.read_rows();
        let mut out = HashMap::new();
        for (num_key, id) in identities {
            let row = rows.get(num_key);
            if !Self::matches(row, id) {
                out.insert(num_key.clone(), UsageEntry::default());
                continue;
            }
            let row = row.unwrap().as_object().unwrap();
            let fetched_at = num(row.get("fetchedAt"));
            let last_good = row.get("lastGood").and_then(Value::as_object).cloned();
            let age_s = fetched_at.map(|f| now - f);
            let failures = int(row.get("consecutiveFailures"));
            let next_poll_at = num(row.get("nextPollAt"));
            let last_attempt_at = num(row.get("lastAttemptAt"));
            let claim_until = num(row.get("claimUntil"));
            let held_until = num(row.get("heldUntil"));
            let within = if row.get("lastError").and_then(Value::as_str) == Some("http-429") {
                rate_limited_trust_ok(last_good.as_ref(), age_s, now, models)
            } else {
                age_s.map(|a| a <= TRUST_MAX_AGE_S).unwrap_or(false)
            };
            let claimed = live_claim(claim_until, last_attempt_at, now);
            let held = held_until.map(|h| now < h).unwrap_or(false);
            let trust_extended = within && (failures > 0 || next_poll_at.map(|n| now < n).unwrap_or(false) || claimed || held);
            out.insert(
                num_key.clone(),
                UsageEntry {
                    sentinel: None,
                    last_good,
                    fetched_at,
                    age_s,
                    last_attempt_at,
                    consecutive_failures: failures,
                    last_error: row.get("lastError").and_then(Value::as_str).map(str::to_string),
                    backoff_until: num(row.get("backoffUntil")),
                    next_poll_at,
                    poll_interval_s: num(row.get("pollIntervalS")),
                    last_429_at: num(row.get("last429At")),
                    auth_dead_strikes: int(row.get("authDeadStrikes")),
                    struck_fingerprint: row.get("struckFingerprint").and_then(Value::as_str).map(str::to_string),
                    rejected_fingerprint: row.get("rejectedFingerprint").and_then(Value::as_str).map(str::to_string),
                    trust_extended,
                    claim_until,
                    held_until,
                },
            );
        }
        out
    }

    fn mutate(&self, identities: &Identities, nums: &[String], mut f: impl FnMut(&str, &mut Row)) {
        let Some(_g) = self.lock() else { return };
        let mut rows = self.read_rows();
        for n in nums {
            let Some(id) = identities.get(n) else { continue };
            if !Self::matches(rows.get(n), id) {
                rows.insert(n.clone(), Self::fresh_row(id));
            }
            if let Some(Value::Object(row)) = rows.get_mut(n) {
                f(n, row);
            }
        }
        self.write_rows(rows);
    }

    /// Claim the eligible subset for fetching; returns slot -> claim id.
    pub fn reserve(&self, nums: &[String], identities: &Identities, respect_plans: bool, repair_overslept: bool, struck_ok: &HashSet<String>) -> HashMap<String, String> {
        let mut won = HashMap::new();
        if nums.is_empty() {
            return won;
        }
        let now = oauth::now_s();
        let Some(_g) = self.lock() else { return won };
        let mut rows = self.read_rows();
        for n in nums {
            let id = &identities[n];
            if !Self::matches(rows.get(n), id) {
                rows.insert(n.clone(), Self::fresh_row(id));
            } else if !row_eligible(rows[n].as_object().unwrap(), now, respect_plans, repair_overslept, struck_ok.contains(n)) {
                continue;
            }
            let claim_id = format!("{:016x}{:016x}", fastrand::u64(..), fastrand::u64(..));
            let row = rows.get_mut(n).unwrap().as_object_mut().unwrap();
            row.insert("lastAttemptAt".into(), json!(now));
            row.insert("claimId".into(), json!(claim_id));
            row.insert("claimUntil".into(), json!(now + CLAIM_TTL_S));
            won.insert(n.clone(), claim_id);
        }
        if !won.is_empty() {
            self.write_rows(rows);
        }
        won
    }

    pub fn record(
        &self,
        outcomes: &HashMap<String, FetchRecord>,
        identities: &Identities,
        claims: Option<&HashMap<String, String>>,
        plans: &HashMap<String, (f64, f64)>,
    ) -> HashSet<String> {
        let mut accepted = HashSet::new();
        if outcomes.is_empty() {
            return accepted;
        }
        let now = oauth::now_s();
        let Some(_g) = self.lock() else { return accepted };
        let mut rows = self.read_rows();
        for (n, rec) in outcomes {
            let id = &identities[n];
            if let Some(claims) = claims {
                let Some(expected) = claims.get(n) else { continue };
                if !Self::matches(rows.get(n), id) || rows[n].get("claimId").and_then(Value::as_str) != Some(expected.as_str()) {
                    continue;
                }
            } else {
                let held = rows.get(n).and_then(Value::as_object).map(|r| {
                    !r.get("claimId").map(Value::is_null).unwrap_or(true) && now < num(r.get("claimUntil")).unwrap_or(0.0)
                });
                if held == Some(true) {
                    continue;
                }
                if !Self::matches(rows.get(n), id) {
                    rows.insert(n.clone(), Self::fresh_row(id));
                }
            }
            let row = rows.get_mut(n).unwrap().as_object_mut().unwrap();
            accepted.insert(n.clone());
            row.insert("claimId".into(), Value::Null);
            row.insert("claimUntil".into(), json!(0.0));
            if rec.sentinel.is_some() {
                if let Some(r) = &rec.rejected_fp {
                    row.insert("rejectedFingerprint".into(), json!(r));
                }
                continue;
            }
            row.insert("lastAttemptAt".into(), json!(now));
            match &rec.error {
                None => {
                    row.insert("lastGood".into(), rec.usage.clone().map(Value::Object).unwrap_or(Value::Null));
                    row.insert("fetchedAt".into(), json!(now));
                    if let Some((next, interval)) = plans.get(n) {
                        row.insert("nextPollAt".into(), json!(next));
                        row.insert("pollIntervalS".into(), json!(interval));
                    }
                    row.insert("consecutiveFailures".into(), json!(0));
                    row.insert("lastError".into(), Value::Null);
                    row.insert("backoffUntil".into(), rejection_backoff_until(rec.usage.as_ref(), now).map(|v| json!(v)).unwrap_or(Value::Null));
                    row.insert("rejectedFingerprint".into(), Value::Null);
                    row.insert("authDeadStrikes".into(), json!(0));
                }
                Some(err) => {
                    let failures = int(row.get("consecutiveFailures")) + 1;
                    row.insert("consecutiveFailures".into(), json!(failures));
                    row.insert("lastError".into(), json!(err));
                    if err == "http-429" {
                        row.insert("last429At".into(), json!(now));
                    }
                    row.insert("backoffUntil".into(), json!(now + failure_backoff_s(failures, rec.retry_after_s, err == "http-429")));
                    if PERMANENT_AUTH_ERRORS.contains(&err.as_str()) {
                        row.insert("authDeadStrikes".into(), json!(int(row.get("authDeadStrikes")) + 1));
                        row.insert("struckFingerprint".into(), rec.struck_fp.clone().map(Value::String).unwrap_or(Value::Null));
                    }
                }
            }
        }
        if !accepted.is_empty() {
            self.write_rows(rows);
        }
        accepted
    }

    pub fn set_poll_plan(&self, plans: &HashMap<String, (f64, f64)>, identities: &Identities) {
        let nums: Vec<String> = plans.keys().cloned().collect();
        self.mutate(identities, &nums, |n, row| {
            let (next, interval) = plans[n];
            row.insert("nextPollAt".into(), json!(next));
            row.insert("pollIntervalS".into(), json!(interval));
        });
    }

    /// `claims`: `None` clears unconditionally; `Some(map)` only rows whose
    /// claim matches (or unclaimed struck rows when the slot is absent).
    pub fn clear_dead_token(&self, nums: &[String], identities: &Identities, claims: Option<&HashMap<String, String>>) -> HashSet<String> {
        let now = oauth::now_s();
        let mut cleared = HashSet::new();
        self.mutate(identities, nums, |n, row| {
            match claims {
                None => {
                    row.insert("claimId".into(), Value::Null);
                    row.insert("claimUntil".into(), json!(0.0));
                }
                Some(c) => {
                    if let Some(id) = c.get(n) {
                        if row.get("claimId").and_then(Value::as_str) != Some(id.as_str()) {
                            return;
                        }
                    } else if int(row.get("authDeadStrikes")) == 0 || live_claim(num(row.get("claimUntil")), num(row.get("lastAttemptAt")), now) {
                        return;
                    }
                }
            }
            cleared.insert(n.to_string());
            row.insert("authDeadStrikes".into(), json!(0));
            row.insert("struckFingerprint".into(), Value::Null);
            row.insert("consecutiveFailures".into(), json!(0));
            row.insert("lastError".into(), Value::Null);
            row.insert("backoffUntil".into(), Value::Null);
        });
        cleared
    }
}
