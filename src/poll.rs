//! Adaptive usage polling cadence (port of poll_policy.py).

use serde_json::{Map, Value};

use crate::oauth::{self, account_headroom, parse_reset_ts, relevant_windows};

pub const SERVE_TTL_S: f64 = 180.0;
pub const MIN_INTERVAL_S: f64 = 180.0;
pub const URGENT_INTERVAL_S: f64 = 60.0;
pub const ACTIVE_MAX_INTERVAL_S: f64 = 300.0;
pub const CANDIDATE_DEFAULT_INTERVAL_S: f64 = 300.0;
pub const CANDIDATE_MAX_INTERVAL_S: f64 = 600.0;
pub const EXHAUSTED_INTERVAL_S: f64 = 600.0;
pub const MOVEMENT_DELTA_PCT: f64 = 1.0;
pub const JITTER_FRAC: f64 = 0.1;
pub const EDGE_BACKOFF_S: f64 = 300.0;
pub const POST_429_MIN_INTERVAL_S: f64 = 360.0;
pub const RECENT_429_WINDOW_S: f64 = 3600.0;
pub const POST_429_BACKOFF_MULT: f64 = 1.5;
pub const POST_429_MAX_INTERVAL_S: f64 = 1800.0;
pub const ESCALATION_MARGIN_PCT: f64 = 15.0;
pub const RESET_SLACK_S: f64 = 60.0;

pub fn window_line(label: &str, threshold: f64, weekly_threshold: Option<f64>) -> f64 {
    match weekly_threshold {
        Some(w) if label != oauth::FIVE_HOUR_LABEL => w,
        _ => threshold,
    }
}

fn binding_pct(usage: Option<&Map<String, Value>>, models: &[String]) -> Option<f64> {
    account_headroom(usage, models).map(|h| 100.0 - h)
}

fn ts(s: &Option<String>) -> Option<f64> {
    s.as_ref().and_then(|x| parse_reset_ts(Some(&Value::String(x.clone()))))
}

pub fn limiting_reset_ts(usage: Option<&Map<String, Value>>, models: &[String]) -> Option<f64> {
    let mut latest: Option<f64> = None;
    for (_, pct, resets_at) in relevant_windows(usage, models) {
        if pct < 100.0 {
            continue;
        }
        if let Some(t) = ts(&resets_at) {
            latest = Some(latest.map_or(t, |l: f64| l.max(t)));
        }
    }
    latest
}

pub fn earliest_future_reset_ts(usage: Option<&Map<String, Value>>, now: f64, models: &[String]) -> Option<f64> {
    let mut earliest: Option<f64> = None;
    for (_, _, resets_at) in relevant_windows(usage, models) {
        if let Some(t) = ts(&resets_at).filter(|t| *t > now) {
            earliest = Some(earliest.map_or(t, |e: f64| e.min(t)));
        }
    }
    earliest
}

pub fn earliest_reset(usage: Option<&Map<String, Value>>, models: &[String]) -> Option<f64> {
    relevant_windows(usage, models).iter().filter_map(|w| ts(&w.2)).reduce(f64::min)
}

pub struct PlanInputs<'a> {
    pub prev_interval_s: Option<f64>,
    pub prev_usage: Option<&'a Map<String, Value>>,
    pub new_usage: Option<&'a Map<String, Value>>,
    pub is_active: bool,
    pub threshold: f64,
    pub weekly_threshold: Option<f64>,
    pub models: &'a [String],
    pub recent_429: bool,
    pub now: f64,
}

/// `(next_poll_at, interval)` after a successful fetch.
pub fn plan_after_fetch(p: PlanInputs) -> (f64, f64) {
    let default = if p.is_active { MIN_INTERVAL_S } else { CANDIDATE_DEFAULT_INTERVAL_S };
    let ceiling = if p.is_active { ACTIVE_MAX_INTERVAL_S } else { CANDIDATE_MAX_INTERVAL_S };
    let base = p.prev_interval_s.filter(|v| *v != 0.0).unwrap_or(default);
    let prev_pct = binding_pct(p.prev_usage, p.models);
    let new_pct = binding_pct(p.new_usage, p.models);
    let mut interval = match (prev_pct, new_pct) {
        (Some(a), Some(b)) if (b - a).abs() >= MOVEMENT_DELTA_PCT => MIN_INTERVAL_S.max(base / 2.0),
        (Some(_), Some(_)) => ceiling.min(MIN_INTERVAL_S.max(base * 1.5)),
        _ => default,
    };
    let prev_pcts: Vec<(String, f64)> = relevant_windows(p.prev_usage, p.models).into_iter().map(|w| (w.0, w.1)).collect();
    let rising_in_band = relevant_windows(p.new_usage, p.models).iter().any(|(label, pct, _)| {
        prev_pcts.iter().find(|(l, _)| l == label).map_or(false, |(_, prev)| {
            pct - prev >= MOVEMENT_DELTA_PCT && *pct >= window_line(label, p.threshold, p.weekly_threshold) - ESCALATION_MARGIN_PCT
        })
    });
    if p.is_active && rising_in_band && !p.recent_429 {
        interval = URGENT_INTERVAL_S;
    }
    if p.recent_429 {
        let increased = (base * POST_429_BACKOFF_MULT).max(POST_429_MIN_INTERVAL_S);
        interval = POST_429_MAX_INTERVAL_S.min(interval.max(increased));
    }
    let headroom = account_headroom(p.new_usage, p.models);
    let exhausted = headroom.map(|h| h <= 0.0).unwrap_or(false);
    if exhausted {
        interval = interval.max(EXHAUSTED_INTERVAL_S);
    }
    let mut next_poll = p.now + interval * (1.0 + JITTER_FRAC * (2.0 * fastrand::f64() - 1.0));
    if exhausted {
        if let Some(r) = limiting_reset_ts(p.new_usage, p.models).filter(|r| *r > p.now) {
            next_poll = next_poll.min(r + RESET_SLACK_S);
        }
    } else if let Some(r) = earliest_future_reset_ts(p.new_usage, p.now, p.models) {
        next_poll = next_poll.min(r + RESET_SLACK_S);
    }
    (next_poll, interval)
}
