//! Subscription plan per account (`cache/subscription_plans.json`, 6 h TTL).

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::fsutil;
use crate::http;
use crate::lock::FileLock;
use crate::oauth::{self, num};

pub const PLAN_TTL_S: f64 = 6.0 * 3600.0;
const FAILURE_RETRY_S: f64 = 15.0 * 60.0;
const MAX_RETRY_S: f64 = 24.0 * 3600.0;
const FREE_TIER: &str = "default_claude_ai";

pub struct PlanFetch {
    pub plan: Option<Map<String, Value>>,
    pub account_uuid: String,
    pub organization_uuid: String,
    pub retry_after_s: Option<f64>,
}

pub fn fetch_plan(access_token: &str) -> PlanFetch {
    let empty = |ra| PlanFetch { plan: None, account_uuid: String::new(), organization_uuid: String::new(), retry_after_s: ra };
    let reply = match http::get(&oauth::profile_url(), access_token, &[("Content-Type", "application/json")], 5.0) {
        Ok(r) => r,
        Err(_) => return empty(None),
    };
    if !reply.ok() {
        return empty(reply.retry_after());
    }
    let Some(data) = reply.json() else { return empty(None) };
    let Some(org) = data.get("organization").and_then(Value::as_object) else { return empty(None) };
    let Some(tier) = org.get("rate_limit_tier").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return empty(None) };
    let mut plan = Map::new();
    plan.insert("tier".into(), json!(tier));
    for (src, key) in [
        ("organization_type", "organizationType"),
        ("billing_type", "billingType"),
        ("subscription_status", "subscriptionStatus"),
        ("plan_display_name", "planDisplayName"),
    ] {
        if let Some(v) = org.get(src).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            plan.insert(key.into(), json!(v));
        }
    }
    plan.entry("planDisplayName").or_insert(Value::Null);
    PlanFetch {
        plan: Some(plan),
        account_uuid: data.pointer("/account/uuid").and_then(Value::as_str).unwrap_or("").to_string(),
        organization_uuid: org.get("uuid").and_then(Value::as_str).unwrap_or("").to_string(),
        retry_after_s: None,
    }
}

pub fn matches_slot(f: &PlanFetch, account_uuid: &str, org_uuid: &str) -> bool {
    let expected: Vec<(&str, &str)> =
        [(account_uuid, f.account_uuid.as_str()), (org_uuid, f.organization_uuid.as_str())].into_iter().filter(|(r, _)| !r.is_empty()).collect();
    !expected.is_empty() && expected.iter().all(|(r, s)| r == s)
}

pub fn plan_label(plan: &Map<String, Value>) -> String {
    let org_label = match plan.get("organizationType").and_then(Value::as_str) {
        Some("claude_team") => Some("Team"),
        Some("claude_enterprise") => Some("Enterprise"),
        Some("claude_pro") => Some("Pro"),
        _ => None,
    };
    if let Some(l) = org_label {
        return l.into();
    }
    let tier = plan.get("tier").and_then(Value::as_str).unwrap_or("");
    let label = match tier {
        "default_claude_ai" => "Free",
        "default_claude_max_5x" => "Max 5x",
        "default_claude_max_20x" => "Max 20x",
        other => other,
    };
    if let Some(name) = plan.get("planDisplayName").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if !label.starts_with(name) {
            return name.to_string();
        }
    }
    label.to_string()
}

pub fn is_expired(plan: &Map<String, Value>) -> bool {
    plan.get("subscriptionStatus").and_then(Value::as_str) == Some("canceled") && plan.get("tier").and_then(Value::as_str) == Some(FREE_TIER)
}

pub fn identity_key(email: &str, org: &str) -> String {
    format!("{email}\n{org}")
}

pub fn usable_access_token(credentials: &str) -> Option<String> {
    let blob = oauth::extract_oauth_data(credentials)?;
    let token = blob.get("accessToken")?.as_str().filter(|s| !s.is_empty())?.to_string();
    (!oauth::is_oauth_token_expired(blob.get("expiresAt"))).then_some(token)
}

pub fn valid_record(r: Option<&Value>) -> bool {
    let Some(r) = r.and_then(Value::as_object) else { return false };
    r.get("plan").and_then(|p| p.get("tier")).map(Value::is_string).unwrap_or(false) && num(r.get("fetchedAt")).is_some()
}

pub fn is_due(r: Option<&Value>, now: f64) -> bool {
    if let Some(retry_at) = r.and_then(|r| num(r.get("retryAt"))) {
        if now < retry_at && retry_at <= now + MAX_RETRY_S {
            return false;
        }
    }
    if !valid_record(r) {
        return true;
    }
    let r = r.unwrap();
    if r.get("plan").and_then(Value::as_object).map(|p| !p.contains_key("planDisplayName")).unwrap_or(true) {
        return true;
    }
    let fetched = num(r.get("fetchedAt")).unwrap();
    fetched > now || now - fetched >= PLAN_TTL_S
}

pub fn next_retry_at(now: f64, retry_after_s: Option<f64>) -> f64 {
    now + FAILURE_RETRY_S.max(retry_after_s.unwrap_or(0.0)).min(MAX_RETRY_S)
}

fn past_stamp(r: &Map<String, Value>, key: &str, now: f64) -> Option<f64> {
    num(r.get(key)).filter(|v| *v <= now)
}

fn merge(existing: Option<&Value>, update: &Map<String, Value>, now: f64) -> Value {
    let current = existing.and_then(Value::as_object).cloned().unwrap_or_default();
    let fetched = if valid_record(existing) { past_stamp(&current, "fetchedAt", now) } else { None };
    let attempted = past_stamp(&current, "attemptedAt", now);
    if update.contains_key("plan") {
        let up_fetched = num(update.get("fetchedAt")).unwrap_or(0.0);
        if fetched.map(|f| f > up_fetched).unwrap_or(false) {
            return Value::Object(current);
        }
        if let Some(a) = attempted.filter(|a| *a > up_fetched) {
            let mut out = update.clone();
            out.insert("retryAt".into(), current.get("retryAt").cloned().unwrap_or(Value::Null));
            out.insert("attemptedAt".into(), json!(a));
            return Value::Object(out);
        }
        return Value::Object(update.clone());
    }
    let up_attempted = num(update.get("attemptedAt")).unwrap_or(0.0);
    if fetched.map(|f| f >= up_attempted).unwrap_or(false) || attempted.map(|a| a > up_attempted).unwrap_or(false) {
        return Value::Object(current);
    }
    let mut out = current;
    out.extend(update.clone());
    Value::Object(out)
}

pub struct PlanStore {
    pub path: PathBuf,
}

impl PlanStore {
    pub fn load(&self) -> Map<String, Value> {
        fsutil::read_json_object(&self.path).unwrap_or_default()
    }

    pub fn save(&self, updates: &Map<String, Value>) {
        if let Some(p) = self.path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let lock = self.path.with_file_name(format!("{}.lock", self.path.file_name().unwrap().to_string_lossy()));
        let Ok(_g) = FileLock::acquire(&lock) else { return };
        let now = oauth::now_s();
        let mut merged = self.load();
        for (k, u) in updates {
            let m = merge(merged.get(k), u.as_object().unwrap(), now);
            merged.insert(k.clone(), m);
        }
        if let Err(e) = fsutil::write_json_private_dir(&self.path, &Value::Object(merged)) {
            crate::log::debug(format!("Could not save subscription plans: {e}"));
        }
    }
}
