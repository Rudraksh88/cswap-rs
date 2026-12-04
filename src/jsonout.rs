//! Machine-readable payloads, schema-compatible with Python cswap
//! (`schemaVersion: 1`; additive fields only).

use serde_json::{json, Map, Value};

use crate::oauth::{self, num};
use crate::store::{Decision, UsageEntry};
use crate::subscription;

pub const SCHEMA_VERSION: i64 = 1;

pub const NO_CREDENTIALS: &str = "no credentials";
pub const TOKEN_EXPIRED: &str = "token expired";
pub const API_KEY: &str = "api key";
pub const KEYCHAIN_UNAVAILABLE: &str = "keychain unavailable";
pub const RELOGIN_REQUIRED: &str = "re-login needed";
pub const FOREIGN_CREDENTIAL: &str = "foreign credential";

// ---- pace ---------------------------------------------------------------

const WEEKLY_PERIOD_S: f64 = 7.0 * 86400.0;
const SUPPRESS_AFTER_RESET_S: f64 = 24.0 * 3600.0;
const AHEAD_THRESHOLD_PCT: f64 = 15.0;

pub struct Pace {
    pub expected_pct: f64,
    pub actual_pct: f64,
    pub elapsed_s: f64,
    pub ahead: bool,
}

pub fn compute_pace(window: &Map<String, Value>, fetched_at: Option<f64>) -> Option<Pace> {
    let fetched_at = fetched_at?;
    let pct = num(window.get("pct"))?;
    let next_reset = oauth::parse_reset_ts(window.get("resets_at"))?;
    let remaining = (next_reset - fetched_at).rem_euclid(WEEKLY_PERIOD_S);
    let elapsed = if remaining == 0.0 { 0.0 } else { WEEKLY_PERIOD_S - remaining };
    if elapsed < SUPPRESS_AFTER_RESET_S {
        return None;
    }
    let expected = (elapsed / WEEKLY_PERIOD_S * 100.0).min(100.0);
    Some(Pace { expected_pct: expected, actual_pct: pct, elapsed_s: elapsed, ahead: pct - expected >= AHEAD_THRESHOLD_PCT })
}

fn projected_exhaustion(p: &Pace, fetched_at: f64) -> Option<f64> {
    if p.elapsed_s <= 0.0 || p.actual_pct <= 0.0 {
        return None;
    }
    let rate = p.actual_pct / p.elapsed_s;
    let remaining = 100.0 - p.actual_pct;
    if remaining <= 0.0 {
        return Some(fetched_at);
    }
    Some(fetched_at + remaining / rate)
}

fn will_last(p: &Pace) -> Option<bool> {
    if p.actual_pct <= 0.0 {
        return Some(true);
    }
    if p.elapsed_s <= 0.0 {
        return None;
    }
    let rate = p.actual_pct / p.elapsed_s;
    Some(p.actual_pct + rate * (WEEKLY_PERIOD_S - p.elapsed_s) <= 100.0)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

// ---- usage ----------------------------------------------------------------

fn window_json(entry: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("pct".into(), entry.get("pct").cloned().unwrap_or(Value::Null));
    if let Some(r) = entry.get("resets_at") {
        out.insert("resetsAt".into(), r.clone());
    }
    if let Some((c, k)) = oauth::fresh_reset_strings(entry) {
        out.insert("countdown".into(), json!(c));
        out.insert("clock".into(), json!(k));
    }
    out
}

fn weekly_json(entry: &Map<String, Value>, fetched_at: Option<f64>) -> Map<String, Value> {
    let mut out = window_json(entry);
    if let (Some(p), Some(f)) = (compute_pace(entry, fetched_at), fetched_at) {
        out.insert("expectedPct".into(), json!(round1(p.expected_pct)));
        out.insert("aheadOfPace".into(), json!(p.ahead));
        if let Some(eta) = projected_exhaustion(&p, f) {
            out.insert("projectedExhaustionAt".into(), json!(oauth::iso_z_seconds(eta)));
        }
        if let Some(w) = will_last(&p) {
            out.insert("willLastToReset".into(), json!(w));
        }
    }
    out
}

pub fn usage_to_json(usage: &Map<String, Value>, fetched_at: Option<f64>) -> Value {
    let mut out = Map::new();
    if let Some(w) = usage.get("five_hour").and_then(Value::as_object) {
        out.insert("fiveHour".into(), Value::Object(window_json(w)));
    }
    if let Some(w) = usage.get("seven_day").and_then(Value::as_object) {
        out.insert("sevenDay".into(), Value::Object(weekly_json(w, fetched_at)));
    }
    if let Some(s) = usage.get("spend").and_then(Value::as_object) {
        let mut o = Map::new();
        for k in ["used", "limit", "pct", "currency"] {
            o.insert(k.into(), s.get(k).cloned().unwrap_or(Value::Null));
        }
        if let Some(r) = s.get("resets_at") {
            o.insert("resetsAt".into(), r.clone());
        }
        if let Some((c, k)) = oauth::fresh_reset_strings(s) {
            o.insert("countdown".into(), json!(c));
            o.insert("clock".into(), json!(k));
        }
        out.insert("spend".into(), Value::Object(o));
    }
    if let Some(scoped) = usage.get("scoped").and_then(Value::as_array) {
        let rows: Vec<Value> = scoped
            .iter()
            .filter_map(Value::as_object)
            .map(|w| {
                let mut o = weekly_json(w, fetched_at);
                o.insert("name".into(), w.get("name").cloned().unwrap_or(Value::Null));
                if let Some(p) = w.get("probe_after") {
                    o.insert("probeAfter".into(), p.clone());
                }
                Value::Object(o)
            })
            .collect();
        out.insert("scoped".into(), Value::Array(rows));
    }
    if usage.get("source").and_then(Value::as_str) == Some(oauth::USAGE_SOURCE_HEADERS) {
        out.insert("source".into(), json!(oauth::USAGE_SOURCE_HEADERS));
    }
    if let Some(r) = usage.get("rejected").and_then(Value::as_object) {
        out.insert("rejected".into(), json!({"retryAfterS": r.get("retry_after_s"), "resetsAt": r.get("resets_at")}));
    }
    Value::Object(out)
}

pub fn usage_fields(decision: &Decision, fetched_at: Option<f64>) -> (&'static str, Value) {
    match decision {
        Decision::Usage(u) => ("ok", usage_to_json(u, fetched_at)),
        Decision::Sentinel(s) => (
            match s.as_str() {
                TOKEN_EXPIRED => "token_expired",
                API_KEY => "api_key",
                KEYCHAIN_UNAVAILABLE => "keychain_unavailable",
                RELOGIN_REQUIRED => "relogin_required",
                FOREIGN_CREDENTIAL => "foreign_credential",
                _ => "no_credentials",
            },
            Value::Null,
        ),
        Decision::Unknown => ("unavailable", Value::Null),
    }
}

pub fn account_ref(number: Option<i64>, email: &str) -> Value {
    json!({"number": number, "email": email})
}

fn freshness(fetched_at: Option<f64>, age_s: Option<f64>) -> Map<String, Value> {
    let mut m = Map::new();
    if let Some(f) = fetched_at {
        m.insert("usageFetchedAt".into(), json!(oauth::iso_z_seconds(f)));
        if let Some(a) = age_s {
            m.insert("usageAgeSeconds".into(), json!(round1(a)));
        }
    }
    m
}

pub fn plan_fields(record: &Map<String, Value>) -> Value {
    let plan = record.get("plan").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut f = Map::new();
    f.insert("label".into(), json!(subscription::plan_label(&plan)));
    f.insert("tier".into(), plan.get("tier").cloned().unwrap_or(Value::Null));
    for k in ["organizationType", "billingType", "subscriptionStatus"] {
        if let Some(v) = plan.get(k) {
            f.insert(k.into(), v.clone());
        }
    }
    if let Some(n) = plan.get("planDisplayName").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        f.insert("planDisplayName".into(), json!(n));
    }
    f.insert("expired".into(), json!(subscription::is_expired(&plan)));
    f.insert("fetchedAt".into(), json!(oauth::iso_z_seconds(num(record.get("fetchedAt")).unwrap_or(0.0))));
    Value::Object(f)
}

pub struct RowInput<'a> {
    pub number: i64,
    pub email: &'a str,
    pub org_name: &'a str,
    pub org_uuid: &'a str,
    pub active: bool,
    pub entry: &'a UsageEntry,
    pub now: f64,
    pub alias: &'a str,
    pub disabled: bool,
    pub threshold: Option<f64>,
    pub login_expires_at: Option<String>,
    pub plan: Option<&'a Map<String, Value>>,
}

pub fn account_row(r: RowInput) -> Value {
    let decision = r.entry.decision();
    let (status, usage) = usage_fields(&decision, r.entry.fetched_at);
    let mut row = Map::new();
    row.insert("number".into(), json!(r.number));
    row.insert("email".into(), json!(r.email));
    row.insert("organizationName".into(), json!(r.org_name));
    row.insert("organizationUuid".into(), json!(r.org_uuid));
    row.insert("isOrganization".into(), json!(!r.org_uuid.is_empty()));
    row.insert("active".into(), json!(r.active));
    row.insert("usageStatus".into(), json!(status));
    let has_usage = !usage.is_null();
    row.insert("usage".into(), usage);
    if !r.alias.is_empty() {
        row.insert("alias".into(), json!(r.alias));
    }
    if r.disabled {
        row.insert("disabled".into(), json!(true));
    }
    if let Some(t) = r.threshold {
        row.insert("threshold".into(), json!(t));
    }
    if let Some(l) = r.login_expires_at {
        row.insert("loginExpiresAt".into(), json!(l));
    }
    if let Some(p) = r.plan {
        row.insert("plan".into(), plan_fields(p));
    }
    if has_usage {
        row.extend(freshness(r.entry.fetched_at, r.entry.age_s));
    } else {
        if let (Some(lg), Some(_)) = (&r.entry.last_good, r.entry.fetched_at) {
            let fr = freshness(r.entry.fetched_at, r.entry.age_s);
            row.insert("lastGoodUsage".into(), usage_to_json(lg, r.entry.fetched_at));
            row.insert("lastGoodFetchedAt".into(), fr["usageFetchedAt"].clone());
            if let Some(a) = fr.get("usageAgeSeconds") {
                row.insert("lastGoodAgeSeconds".into(), a.clone());
            }
        }
        if status == "unavailable" {
            if let Some(e) = &r.entry.last_error {
                row.insert("usageError".into(), json!(e));
                if let Some(b) = r.entry.backoff_until.filter(|b| r.now < *b) {
                    row.insert("usageRetryAt".into(), json!(oauth::iso_z_seconds(b)));
                }
            }
        }
    }
    Value::Object(row)
}

pub fn error_envelope(kind: &str, message: &str) -> Value {
    json!({"schemaVersion": SCHEMA_VERSION, "error": {"type": kind, "message": message}})
}
