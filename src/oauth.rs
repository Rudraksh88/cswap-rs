//! OAuth token refresh, the usage endpoint, and the window arithmetic every
//! view and decision shares. Port of claude_swap/oauth.py.

use chrono::{DateTime, Local, TimeZone, Utc};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::http::{self, HttpReply};
use crate::log;
use crate::pyjson;

pub const OAUTH_BETA_HEADER: &str = "oauth-2025-04-20";
pub const OAUTH_EXPIRY_BUFFER_MS: f64 = 5.0 * 60.0 * 1000.0;
const OAUTH_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";

/// Debug builds only: `CSWAP_TEST_BASE=http://127.0.0.1:PORT` points every
/// endpoint at a mock server. Release builds always use the real hosts.
fn endpoint(real: &'static str) -> String {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("CSWAP_TEST_BASE") {
        let path = real.splitn(4, '/').nth(3).unwrap_or("");
        return format!("{}/{path}", base.trim_end_matches('/'));
    }
    real.to_string()
}

pub fn token_url() -> String {
    endpoint(OAUTH_TOKEN_URL)
}
pub fn usage_url() -> String {
    endpoint(USAGE_URL)
}
pub fn profile_url() -> String {
    endpoint(PROFILE_URL)
}
pub const SETUP_TOKEN_SCOPES: &[&str] = &["user:inference"];
pub const LOGIN_DUE_WITHIN_S: f64 = 7.0 * 86400.0;
pub const USAGE_SOURCE_HEADERS: &str = "headers";
pub const FIVE_HOUR_LABEL: &str = "5h";
pub const REJECTED_LABEL: &str = "rejected";

const OAUTH_ERROR_CODES: &[&str] =
    &["invalid_request", "invalid_client", "invalid_grant", "unauthorized_client", "unsupported_grant_type", "invalid_scope"];

/// Refresh failures that will not resolve by retrying this pass.
pub const DETERMINISTIC_REFRESH_ERRORS: &[&str] =
    &["store-unmirrored", "invalid_client", "consume-busy", "stash-unreadable", "live-login"];

// ---------------------------------------------------------------- time ----

pub fn now_s() -> f64 {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    d.as_secs_f64()
}

pub fn now_ms() -> f64 {
    (now_s() * 1000.0).floor()
}

pub fn parse_iso(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    let fixed = s.replacen(' ', "T", 1);
    DateTime::parse_from_rfc3339(&fixed).ok().map(|d| d.with_timezone(&Utc))
}

pub fn parse_reset_ts(v: Option<&Value>) -> Option<f64> {
    let s = v?.as_str()?;
    if s.is_empty() {
        return None;
    }
    parse_iso(s).map(|d| d.timestamp_micros() as f64 / 1e6)
}

pub fn iso_from_epoch(ts: f64) -> String {
    let dt = Utc.timestamp_micros((ts * 1e6) as i64).single().unwrap_or_else(Utc::now);
    // Python datetime.isoformat(): microseconds only when non-zero.
    if dt.timestamp_subsec_micros() == 0 {
        dt.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
    } else {
        dt.format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
    }
}

pub fn iso_z_seconds(ts: f64) -> String {
    Utc.timestamp_opt(ts as i64, 0).single().unwrap_or_else(Utc::now).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn utc_timestamp_now() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn format_countdown(seconds: f64) -> String {
    let total = if seconds.is_finite() { seconds.max(0.0) as i64 } else { 0 };
    let days = total / 86400;
    let hours = (total % 86400) / 3600;
    let minutes = (total % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

pub fn reset_clock_string(reset: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let r = reset.with_timezone(&Local);
    let n = now.with_timezone(&Local);
    if r.date_naive() == n.date_naive() {
        r.format("%H:%M").to_string()
    } else {
        format!("{} {} {}", r.format("%b"), r.format("%-d"), r.format("%H:%M"))
    }
}

pub fn format_reset(resets_at: &str) -> Option<(String, String)> {
    let reset = parse_iso(resets_at)?;
    let now = Utc::now();
    let secs = (reset - now).num_milliseconds() as f64 / 1000.0;
    Some((format_countdown(secs), reset_clock_string(reset, now)))
}

/// `(countdown, clock)` recomputed from `resets_at`, else the stored strings.
pub fn fresh_reset_strings(window: &Map<String, Value>) -> Option<(String, String)> {
    if let Some(s) = window.get("resets_at").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if let Some(cell) = format_reset(s) {
            return Some(cell);
        }
    }
    let clock = window.get("clock")?.as_str()?.to_string();
    let countdown = window.get("countdown").and_then(Value::as_str).unwrap_or("?").to_string();
    Some((countdown, clock))
}

pub fn window_reset_passed(window: &Map<String, Value>, now: f64) -> bool {
    match window.get("resets_at").and_then(Value::as_str).filter(|s| !s.is_empty()).and_then(parse_iso) {
        Some(dt) => (dt.timestamp_micros() as f64 / 1e6) <= now,
        None => false,
    }
}

pub fn format_age(epoch_s: f64) -> String {
    let elapsed = (now_s() as i64) - epoch_s as i64;
    if elapsed < 60 {
        "just now".into()
    } else if elapsed < 3600 {
        format!("{}m ago", elapsed / 60)
    } else if elapsed < 86400 {
        format!("{}h ago", elapsed / 3600)
    } else {
        format!("{}d ago", elapsed / 86400)
    }
}

// --------------------------------------------------------- credentials ----

pub fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        _ => None,
    }
}

pub fn extract_oauth_data(credentials: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(credentials).ok()? {
        Value::Object(mut m) => match m.remove("claudeAiOauth") {
            Some(Value::Object(o)) => Some(o),
            _ => None,
        },
        _ => None,
    }
}

pub fn extract_access_token(credentials: &str) -> Option<String> {
    extract_oauth_data(credentials)?.get("accessToken")?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn sha_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Lineage identity: refresh-token hash, else full-content hash.
pub fn credential_fingerprint(credentials: &str) -> Option<String> {
    if credentials.is_empty() {
        return None;
    }
    if let Some(rt) = extract_oauth_data(credentials).and_then(|o| o.get("refreshToken").and_then(Value::as_str).map(str::to_string)) {
        if !rt.is_empty() {
            return Some(format!("sha256:{}", sha_hex(rt.as_bytes())));
        }
    }
    Some(format!("sha256-full:{}", sha_hex(credentials.as_bytes())))
}

pub fn fp(credentials: &str) -> String {
    credential_fingerprint(credentials).unwrap_or_default()
}

pub fn fp_head(fingerprint: Option<&str>) -> String {
    fingerprint.unwrap_or("").chars().take(19).collect()
}

pub fn access_token_fingerprint(credentials: &str) -> Option<String> {
    let token = extract_access_token(credentials)?;
    Some(format!("sha256-at:{}", sha_hex(token.as_bytes())))
}

pub fn login_account_ids(credentials: &str) -> Option<(String, String)> {
    let data = extract_oauth_data(credentials)?;
    let account = data.get("accountUuid")?.as_str()?.trim().to_string();
    if account.is_empty() {
        return None;
    }
    let org = data.get("organizationUuid").and_then(Value::as_str).map(|s| s.trim().to_string()).unwrap_or_default();
    Some((account, org))
}

fn refresh_token_expires_at_ms(credentials: &str) -> Option<f64> {
    let v = num(extract_oauth_data(credentials)?.get("refreshTokenExpiresAt"))?;
    (v > 0.0).then_some(v)
}

pub fn login_expires_at_iso(credentials: &str) -> Option<String> {
    let ms = refresh_token_expires_at_ms(credentials)?;
    Some(Utc.timestamp_millis_opt(ms as i64).single()?.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

pub fn login_expires_at_epoch(credentials: &str) -> Option<f64> {
    refresh_token_expires_at_ms(credentials).map(|ms| ms / 1000.0)
}

pub fn login_time_left(expires_at: Option<f64>, quarantined: bool) -> Option<f64> {
    if quarantined {
        return None;
    }
    let remaining = expires_at? - now_s();
    if remaining > LOGIN_DUE_WITHIN_S {
        return None;
    }
    Some(remaining.max(0.0))
}

pub fn login_expiry_clock(expires_at: f64) -> String {
    let dt = Utc.timestamp_millis_opt((expires_at * 1000.0) as i64).single().unwrap_or_else(Utc::now);
    reset_clock_string(dt, Utc::now())
}

pub fn is_oauth_token_expired(expires_at: Option<&Value>) -> bool {
    match num(expires_at) {
        Some(exp) => now_ms() + OAUTH_EXPIRY_BUFFER_MS >= exp.trunc(),
        None => false,
    }
}

pub fn is_setup_token(oauth: Option<&Map<String, Value>>) -> bool {
    let Some(o) = oauth else { return false };
    if o.get("refreshToken").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false) {
        return false;
    }
    match o.get("scopes").and_then(Value::as_array) {
        Some(scopes) => {
            let mut set: Vec<&str> = scopes.iter().filter_map(Value::as_str).collect();
            set.sort();
            set.dedup();
            set == SETUP_TOKEN_SCOPES
        }
        None => false,
    }
}

pub fn has_token_pair(credentials: &str) -> bool {
    match extract_oauth_data(credentials) {
        Some(o) => {
            o.get("accessToken").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false)
                && o.get("refreshToken").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false)
        }
        None => false,
    }
}

pub fn build_token_status(credentials: &str) -> Option<String> {
    let oauth = extract_oauth_data(credentials)?;
    let has_rt = oauth.get("refreshToken").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
    let rt = if has_rt { "yes" } else { "no" };
    let Some(exp) = num(oauth.get("expiresAt")) else {
        return Some(format!("oauth: unknown expiry, refresh token {rt}"));
    };
    let state = if is_oauth_token_expired(oauth.get("expiresAt")) { "expired" } else { "fresh" };
    let dt = Utc.timestamp_millis_opt(exp as i64).single()?;
    let (countdown, clock) = format_reset(&dt.to_rfc3339())?;
    Some(format!("oauth: {state}, refresh token {rt}, expires {clock} in {countdown}"))
}

// -------------------------------------------------------------- refresh ----

#[derive(Debug, Clone, Default)]
pub struct RefreshOutcome {
    pub credentials: Option<String>,
    pub error: Option<String>,
    pub token_account: Option<Value>,
    pub consumed_fp: Option<String>,
    pub stashed: bool,
}

impl RefreshOutcome {
    pub fn err(e: &str) -> Self {
        RefreshOutcome { error: Some(e.to_string()), ..Default::default() }
    }
}

fn parse_token_account(resp: &Map<String, Value>) -> Option<Value> {
    let account = resp.get("account")?.as_object()?;
    let uuid = account.get("uuid")?.as_str()?.trim().to_string();
    if uuid.is_empty() {
        return None;
    }
    let email = account.get("email_address").and_then(Value::as_str);
    let org = resp.get("organization").and_then(Value::as_object).and_then(|o| o.get("uuid")).and_then(Value::as_str);
    Some(json!({"uuid": uuid, "email": email, "organizationUuid": org}))
}

fn warn_grant_fate_unknown(credentials: &str, what: &str) {
    log::warn(format!(
        "OAuth refresh for {} got no usable reply ({what}). The refresh token on disk may now be spent; if the next refresh fails with invalid_grant, re-run `cswap --add-account` after logging in.",
        fp_head(credential_fingerprint(credentials).as_deref())
    ));
}

/// POST the refresh grant. Classification mirrors oauth.try_refresh_oauth_credentials.
pub fn try_refresh(credentials: &str, timeout_s: f64) -> RefreshOutcome {
    if std::env::var_os("CSWAP_TEST_NO_REFRESH").is_some() {
        // Test sandboxes hold copies of real refresh tokens: spending one
        // there would kill the real login.
        log::info("Refresh suppressed (CSWAP_TEST_NO_REFRESH)");
        return RefreshOutcome::err("transient");
    }
    let mut data = match serde_json::from_str::<Value>(credentials) {
        Ok(Value::Object(m)) => m,
        _ => return RefreshOutcome::err("transient"),
    };
    let mut oauth = match data.get("claudeAiOauth") {
        Some(Value::Object(o)) => o.clone(),
        _ => return RefreshOutcome::err("no_refresh_token"),
    };
    let Some(rt) = oauth.get("refreshToken").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) else {
        return RefreshOutcome::err("no_refresh_token");
    };
    let body = json!({"grant_type": "refresh_token", "refresh_token": rt, "client_id": OAUTH_CLIENT_ID});
    let reply = match http::post_json(&token_url(), &body, &[], timeout_s) {
        Ok(r) => r,
        Err(e) => {
            if e.never_sent {
                log::debug(format!("OAuth refresh not sent: {}", e.kind));
            } else if e.kind == "timeout" {
                warn_grant_fate_unknown(credentials, "timeout");
            } else {
                log::info(format!(
                    "OAuth refresh for {} failed while connecting or sending ({}); whether the request reached the server is unknown.",
                    fp_head(credential_fingerprint(credentials).as_deref()),
                    e.kind
                ));
            }
            return RefreshOutcome::err("transient");
        }
    };
    if !reply.ok() {
        let mut err: Option<String> = None;
        if matches!(reply.status, 400 | 401 | 403) {
            err = reply.json().and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string));
        }
        let known = err.as_deref().map(|e| OAUTH_ERROR_CODES.contains(&e)).unwrap_or(false);
        log::debug(format!(
            "OAuth refresh failed: HTTP {}, error {}",
            reply.status,
            if known { err.clone().unwrap() } else { "unrecognised".into() }
        ));
        if let Some(e) = err.as_deref() {
            if e == "invalid_grant" || e == "invalid_client" {
                return RefreshOutcome::err(e);
            }
        }
        if reply.status >= 500 {
            warn_grant_fate_unknown(credentials, &format!("HTTP {}", reply.status));
        }
        return RefreshOutcome::err("transient");
    }
    let Some(Value::Object(resp)) = reply.json() else {
        warn_grant_fate_unknown(credentials, "JSONDecodeError");
        return RefreshOutcome::err("transient");
    };
    let (Some(access), Some(expires_in)) = (resp.get("access_token").and_then(Value::as_str), num(resp.get("expires_in"))) else {
        warn_grant_fate_unknown(credentials, "KeyError");
        return RefreshOutcome::err("transient");
    };
    oauth.insert("accessToken".into(), json!(access));
    oauth.insert("expiresAt".into(), json!((now_ms() + expires_in * 1000.0) as i64));
    if let Some(new_rt) = resp.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        oauth.insert("refreshToken".into(), json!(new_rt));
    }
    if let Some(scope) = resp.get("scope").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let scopes: Vec<Value> = scope.split_whitespace().map(|s| json!(s)).collect();
        oauth.insert("scopes".into(), Value::Array(scopes));
    }
    data.insert("claudeAiOauth".into(), Value::Object(oauth));
    RefreshOutcome {
        credentials: Some(pyjson::dumps(&Value::Object(data))),
        error: None,
        token_account: parse_token_account(&resp),
        consumed_fp: None,
        stashed: false,
    }
}

/// `GET /api/oauth/profile` → `{"uuid", "email", "organizationUuid"}`.
pub fn fetch_oauth_profile(access_token: &str) -> Option<Map<String, Value>> {
    let reply = match http::get(&profile_url(), access_token, &[("Content-Type", "application/json")], 5.0) {
        Ok(r) => r,
        Err(e) => {
            log::debug(format!("OAuth profile fetch failed: {}", e.detail));
            return None;
        }
    };
    if !reply.ok() {
        if reply.status == 401 {
            log::warn("OAuth profile returned 401 while resolving credential ownership; proceeding without identity (pre-fix behavior).");
        } else {
            log::debug(format!("OAuth profile fetch failed: HTTP {}", reply.status));
        }
        return None;
    }
    let data = reply.json()?;
    let account = data.get("account")?.as_object()?;
    let uuid = account.get("uuid")?.as_str()?.trim().to_string();
    if uuid.is_empty() {
        return None;
    }
    let mut out = Map::new();
    out.insert("uuid".into(), json!(uuid));
    out.insert("email".into(), account.get("email").filter(|v| v.is_string()).cloned().unwrap_or(Value::Null));
    out.insert(
        "organizationUuid".into(),
        data.get("organization").and_then(|o| o.get("uuid")).filter(|v| v.is_string()).cloned().unwrap_or(Value::Null),
    );
    Some(out)
}

// ---------------------------------------------------------------- usage ----

#[derive(Debug, Clone)]
pub struct UsageError {
    pub kind: String,
    pub retry_after: Option<f64>,
    pub status: Option<u16>,
}

fn classify_reply(reply: &HttpReply) -> UsageError {
    let retry_after = reply.retry_after();
    if reply.status == 403 {
        let code = reply
            .json()
            .and_then(|v| v.pointer("/error/details/error_code").and_then(Value::as_str).map(str::to_string));
        if code.as_deref() == Some("oauth_not_allowed_for_organization") {
            return UsageError { kind: code.unwrap(), retry_after, status: Some(403) };
        }
    }
    UsageError { kind: format!("http-{}", reply.status), retry_after, status: Some(reply.status) }
}

pub fn request_usage_data(access_token: &str, request_log: bool, slot: &str) -> Result<Value, UsageError> {
    let result = http::get(&usage_url(), access_token, &[("anthropic-beta", OAUTH_BETA_HEADER)], 5.0);
    let (outcome, headers) = match &result {
        Ok(r) if r.ok() => ("http-200".to_string(), Some(r)),
        Ok(r) => (format!("http-{}", r.status), Some(r)),
        Err(e) => (e.kind.to_string(), None),
    };
    if request_log {
        let tag: String = sha_hex(access_token.as_bytes()).chars().take(12).collect();
        let mut line = format!("Usage request: {outcome} token {tag} slot {slot} pid {} (cswap)", std::process::id());
        if let Some(r) = headers {
            for name in ["request-id", "x-request-id", "cf-ray"] {
                if let Some(v) = r.header(name) {
                    let safe: String = v.chars().filter(|c| c.is_ascii_alphanumeric() || " ._:-".contains(*c)).take(64).collect();
                    line.push_str(&format!(" {name} {}", safe.trim()));
                }
            }
        }
        log::info(line);
    }
    match result {
        Ok(r) if r.ok() => r.json().ok_or(UsageError { kind: "bad-response".into(), retry_after: None, status: None }),
        Ok(r) => Err(classify_reply(&r)),
        Err(e) => Err(UsageError { kind: e.kind.to_string(), retry_after: None, status: None }),
    }
}

fn log_usage_failure(context: &str, kind: &str, retry_after: Option<f64>) {
    let mut cause = match retry_after {
        Some(r) => format!("{kind}, retry-after {r:.0}s"),
        None => kind.to_string(),
    };
    if kind == "http-429" {
        cause.push_str(" (usage-endpoint budget reached; backing off)");
    }
    let where_ = if context.is_empty() { String::new() } else { format!(" {context}") };
    log::warn(format!("Usage fetch failed{where_}: {cause}"));
}

fn window_entry(key: &str, window: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let Some(pct) = window.get("utilization") else { return Err(format!("{key}.utilization is missing")) };
    let pct = match pct {
        Value::Null => Value::Null,
        Value::Number(n) if n.as_f64().map(|f| f.is_finite() && f >= 0.0).unwrap_or(false) => pct.clone(),
        _ => return Err(format!("{key}.utilization must be null or a finite non-negative number")),
    };
    let mut entry = Map::new();
    entry.insert("pct".into(), pct);
    if let Some(r) = window.get("resets_at").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        entry.insert("resets_at".into(), json!(r));
        if let Some((c, k)) = format_reset(r) {
            entry.insert("countdown".into(), json!(c));
            entry.insert("clock".into(), json!(k));
        }
    }
    Ok(entry)
}

/// Normalise the raw usage API response (`build_usage_result`).
pub fn build_usage_result(data: &Value) -> Result<Option<Map<String, Value>>, String> {
    let Some(data) = data.as_object() else { return Err("response is not an object".into()) };
    let mut result = Map::new();
    for key in ["five_hour", "seven_day"] {
        match data.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Object(w)) if w.is_empty() => {}
            Some(Value::Object(w)) => {
                result.insert(key.into(), Value::Object(window_entry(key, w)?));
            }
            Some(_) => return Err(format!("{key} must be an object or null")),
        }
    }
    if let Some(eu) = data.get("extra_usage").and_then(Value::as_object) {
        if eu.get("is_enabled").and_then(Value::as_bool).unwrap_or(false) {
            if let (Some(used), Some(limit), Some(util)) = (num(eu.get("used_credits")), num(eu.get("monthly_limit")), num(eu.get("utilization"))) {
                let mut spend = Map::new();
                spend.insert("used".into(), json!(used / 100.0));
                spend.insert("limit".into(), json!(limit / 100.0));
                spend.insert("pct".into(), json!(util));
                spend.insert("currency".into(), eu.get("currency").cloned().unwrap_or(json!("USD")));
                if let Some(r) = eu.get("resets_at").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    spend.insert("resets_at".into(), json!(r));
                    if let Some((c, k)) = format_reset(r) {
                        spend.insert("countdown".into(), json!(c));
                        spend.insert("clock".into(), json!(k));
                    }
                }
                result.insert("spend".into(), Value::Object(spend));
            }
        }
    }
    if let Some(limits) = data.get("limits").and_then(Value::as_array) {
        let mut scoped = Vec::new();
        for lim in limits.iter().filter_map(Value::as_object) {
            let name = lim.get("scope").and_then(|s| s.get("model")).and_then(|m| m.get("display_name")).and_then(Value::as_str);
            let (Some(name), Some(pct)) = (name.filter(|n| !n.is_empty()), num(lim.get("percent"))) else { continue };
            let mut e = Map::new();
            e.insert("name".into(), json!(name));
            e.insert("pct".into(), json!(pct));
            if let Some(r) = lim.get("resets_at").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                e.insert("resets_at".into(), json!(r));
                if let Some((c, k)) = format_reset(r) {
                    e.insert("countdown".into(), json!(c));
                    e.insert("clock".into(), json!(k));
                }
            }
            if let Some(p) = lim.get("probe_after").and_then(Value::as_str) {
                e.insert("probe_after".into(), json!(p));
            }
            scoped.push(Value::Object(e));
        }
        if !scoped.is_empty() {
            result.insert("scoped".into(), Value::Array(scoped));
        }
    }
    Ok(if result.is_empty() { None } else { Some(result) })
}

fn header_reading_complete(usage: &Map<String, Value>, models: &[String]) -> bool {
    if !usage.get("seven_day").map(Value::is_object).unwrap_or(false) {
        return false;
    }
    if models.is_empty() {
        return true;
    }
    let wanted: Vec<String> = models.iter().map(|m| m.to_lowercase()).collect();
    if wanted.iter().any(|m| m == "all") {
        return false;
    }
    let have: Vec<String> = usage
        .get("scoped")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_lowercase)).collect())
        .unwrap_or_default();
    wanted.iter().all(|w| have.contains(w))
}

/// Every `(label, pct, resets_at)` window gating the account.
pub fn relevant_windows(usage: Option<&Map<String, Value>>, models: &[String]) -> Vec<(String, f64, Option<String>)> {
    let Some(usage) = usage else { return vec![] };
    let mut out = Vec::new();
    let from_headers = usage.get("source").and_then(Value::as_str) == Some(USAGE_SOURCE_HEADERS);
    if !from_headers || header_reading_complete(usage, models) {
        for (key, label) in [("five_hour", FIVE_HOUR_LABEL), ("seven_day", "7d")] {
            if let Some(w) = usage.get(key).and_then(Value::as_object) {
                if let Some(pct) = num(w.get("pct")) {
                    out.push((label.to_string(), pct, w.get("resets_at").and_then(Value::as_str).map(str::to_string)));
                }
            }
        }
        if !models.is_empty() {
            let wanted: Vec<String> = models.iter().map(|m| m.to_lowercase()).collect();
            let all = wanted.iter().any(|m| m == "all");
            for s in usage.get("scoped").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
                let (Some(pct), Some(name)) = (num(s.get("pct")), s.get("name").and_then(Value::as_str)) else { continue };
                if all || wanted.contains(&name.to_lowercase()) {
                    out.push((name.to_string(), pct, s.get("resets_at").and_then(Value::as_str).map(str::to_string)));
                }
            }
        }
    }
    if let Some(rej) = usage.get("rejected").and_then(Value::as_object) {
        out.push((REJECTED_LABEL.into(), 100.0, rej.get("resets_at").and_then(Value::as_str).map(str::to_string)));
    }
    out
}

pub fn account_headroom(usage: Option<&Map<String, Value>>, models: &[String]) -> Option<f64> {
    let pcts: Vec<f64> = relevant_windows(usage, models).into_iter().map(|w| w.1).collect();
    if pcts.is_empty() {
        return None;
    }
    Some(100.0 - pcts.into_iter().fold(f64::MIN, f64::max))
}

#[derive(Debug, Clone, Default)]
pub struct UsageOutcome {
    pub usage: Option<Map<String, Value>>,
    pub error: Option<String>,
    pub retry_after_s: Option<f64>,
    pub struck_fp: Option<String>,
}

impl UsageOutcome {
    fn err(kind: &str) -> Self {
        UsageOutcome { error: Some(kind.into()), ..Default::default() }
    }
}

fn fetch_once(token: &str, context: &str, request_log: bool, slot: &str) -> Result<UsageOutcome, UsageError> {
    let data = request_usage_data(token, request_log, slot)?;
    match build_usage_result(&data) {
        Ok(usage) => Ok(UsageOutcome { usage, ..Default::default() }),
        Err(why) => {
            log::debug(format!("Usage fetch failure detail {context}: {why}"));
            log_usage_failure(context, "bad-response", None);
            Ok(UsageOutcome::err("bad-response"))
        }
    }
}

/// Fetch usage; refresh expired tokens for inactive accounts only, through
/// `refresh_via` (the consume gate) when given.
pub fn try_fetch_usage_for_account(
    account_num: &str,
    credentials: &str,
    is_active: bool,
    refresh_via: Option<&dyn Fn(&str) -> RefreshOutcome>,
    request_log: bool,
) -> UsageOutcome {
    let context = format!("for account {account_num}");
    let mut oauth = extract_oauth_data(credentials);
    let Some(mut access_token) = oauth.as_ref().and_then(|o| o.get("accessToken")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) else {
        return UsageOutcome::err("no-access-token");
    };
    if is_setup_token(oauth.as_ref()) {
        return UsageOutcome::err("setup-token");
    }
    let mut working = credentials.to_string();
    let has_rt = |o: &Option<Map<String, Value>>| o.as_ref().and_then(|o| o.get("refreshToken")).and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
    let refresh = |snap: &str| -> RefreshOutcome {
        match refresh_via {
            Some(f) => f(snap),
            None => try_refresh(snap, 10.0),
        }
    };

    if !is_active && has_rt(&oauth) && is_oauth_token_expired(oauth.as_ref().and_then(|o| o.get("expiresAt"))) {
        let r = refresh(&working);
        if let Some(c) = r.credentials {
            working = c;
            oauth = extract_oauth_data(&working).or(oauth);
            if let Some(t) = oauth.as_ref().and_then(|o| o.get("accessToken")).and_then(Value::as_str) {
                access_token = t.to_string();
            }
        } else if matches!(r.error.as_deref(), Some("invalid_grant" | "no_refresh_token")) {
            return UsageOutcome { error: r.error, struck_fp: r.consumed_fp.or_else(|| credential_fingerprint(&working)), ..Default::default() };
        } else if r.error.as_deref().map(|e| DETERMINISTIC_REFRESH_ERRORS.contains(&e)).unwrap_or(false) {
            return UsageOutcome { error: r.error, ..Default::default() };
        }
    }

    match fetch_once(&access_token, &context, request_log, account_num) {
        Ok(o) => o,
        Err(e) if e.status == Some(401) && !is_active && has_rt(&oauth) => {
            let r = refresh(&working);
            let Some(new_creds) = r.credentials else {
                log_usage_failure(&context, &e.kind, None);
                let dead = matches!(r.error.as_deref(), Some("invalid_grant" | "no_refresh_token"));
                let distinct = dead || r.error.as_deref().map(|x| DETERMINISTIC_REFRESH_ERRORS.contains(&x)).unwrap_or(false);
                return UsageOutcome {
                    error: Some(if distinct { r.error.clone().unwrap() } else { "refresh-failed".into() }),
                    struck_fp: if dead { r.consumed_fp.or_else(|| credential_fingerprint(&working)) } else { None },
                    ..Default::default()
                };
            };
            let Some(token) = extract_access_token(&new_creds) else { return UsageOutcome::err("refresh-failed") };
            match fetch_once(&token, &format!("{context} after refresh"), request_log, account_num) {
                Ok(o) => o,
                Err(e2) => {
                    log_usage_failure(&format!("{context} after refresh"), &e2.kind, e2.retry_after);
                    UsageOutcome { error: Some(e2.kind), retry_after_s: e2.retry_after, ..Default::default() }
                }
            }
        }
        Err(e) => {
            log_usage_failure(&context, &e.kind, e.retry_after);
            UsageOutcome { error: Some(e.kind), retry_after_s: e.retry_after, ..Default::default() }
        }
    }
}
