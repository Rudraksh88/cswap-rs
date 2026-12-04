//! `settings.json` (+ `settings.local.json` overlay) in the backup root.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::fsutil;

pub const SCHEMA_VERSION: i64 = 1;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Float,
    Int,
    Bool,
    Choice,
    Str,
}

pub struct Spec {
    pub section: &'static str,
    pub key: &'static str,
    pub kind: Kind,
    pub lo: f64,
    pub hi: f64,
    pub choices: &'static [&'static str],
    pub default: Value,
    pub help: &'static str,
}

impl Spec {
    pub fn dotted(&self) -> String {
        format!("{}.{}", self.section, self.key)
    }
}

pub fn specs() -> Vec<Spec> {
    let s = |section, key, kind, lo, hi, choices, default, help| Spec { section, key, kind, lo, hi, choices, default, help };
    vec![
        s("autoswitch", "threshold", Kind::Float, 40.0, 99.9, &[][..], json!(90.0), "Switch when the 5h window (or any window, if no weekly line) reaches this pct"),
        s("autoswitch", "weeklyThreshold", Kind::Float, 50.0, 99.9, &[][..], Value::Null, "Switch line for the 7d and per-model windows (unset: threshold)"),
        s("autoswitch", "intervalSeconds", Kind::Float, 15.0, 3600.0, &[][..], json!(60.0), "Poll interval for the cswap auto loop, in seconds"),
        s("autoswitch", "cooldownSeconds", Kind::Float, 0.0, 86400.0, &[][..], json!(300.0), "Minimum seconds between proactive switches"),
        s("autoswitch", "hysteresisPct", Kind::Float, 0.0, 50.0, &[][..], json!(10.0), "A target must beat the active account by this many pct of headroom"),
        s("autoswitch", "strategy", Kind::Choice, 0.0, 0.0, &["best", "weekly-first", "consume-first", "priority-consume-first"][..], json!("best"), "How auto-switch picks the target account"),
        s("autoswitch", "includeApiKeyAccounts", Kind::Bool, 0.0, 0.0, &[][..], json!(false), "Allow rotating onto managed API-key accounts (bill per token)"),
        s("autoswitch", "unhealthyTicks", Kind::Int, 1.0, 100.0, &[][..], json!(3), "Consecutive failed polls before an account is unhealthy"),
        s("autoswitch", "model", Kind::Str, 0.0, 0.0, &[][..], Value::Null, "Also switch on these models' weekly limits (e.g. Fable, Fable,Opus, or all)"),
        s("ui", "theme", Kind::Choice, 0.0, 0.0, &["dark", "light", "auto"][..], json!("auto"), "Color theme; auto follows the terminal background"),
        s("ui", "orgTag", Kind::Choice, 0.0, 0.0, &["auto", "on", "off"][..], json!("auto"), "Show the [org] tag beside accounts; auto only where accounts share an email"),
        s("run", "shareHistory", Kind::Bool, 0.0, 0.0, &[][..], json!(true), "cswap run shares one chat history across accounts"),
        s("updates", "check", Kind::Bool, 0.0, 0.0, &[][..], json!(true), "Check PyPI once a day and print a hint when a newer release exists"),
        s("usage", "headerProbe", Kind::Bool, 0.0, 0.0, &[][..], json!(false), "Read setup-token usage from a 1-token Haiku request's rate-limit headers (opt-in: uses quota)"),
        s("usage", "fableProbe", Kind::Bool, 0.0, 0.0, &[][..], json!(false), "With usage.headerProbe, also read Fable's weekly limit from a 1-token Fable request (opt-in: uses Fable quota)"),
        s("usage", "requestLog", Kind::Bool, 0.0, 0.0, &[][..], json!(false), "Log one line per usage request (slot, token tag, request id, cf-ray) to trace a 429 (opt-in)"),
    ]
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join("settings.json")
}

pub fn write_path(root: &Path) -> PathBuf {
    let local = root.join("settings.local.json");
    if std::fs::symlink_metadata(&local).is_ok() {
        local
    } else {
        settings_path(root)
    }
}

fn read_file(path: &Path) -> Map<String, Value> {
    match std::fs::read_to_string(path) {
        Ok(t) => {
            let t = t.trim();
            let t = if t.is_empty() { "{}" } else { t };
            match serde_json::from_str::<Value>(t) {
                Ok(Value::Object(m)) => m,
                _ => {
                    crate::log::warn(format!("Could not read {}; using defaults", path.display()));
                    Map::new()
                }
            }
        }
        Err(_) => Map::new(),
    }
}

pub fn read_raw(root: &Path) -> Map<String, Value> {
    let mut base = read_file(&settings_path(root));
    for (k, v) in read_file(&root.join("settings.local.json")) {
        match (base.get_mut(&k), v) {
            (Some(Value::Object(old)), Value::Object(new)) => old.extend(new),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
    base
}

fn bool_word(s: &str) -> Option<bool> {
    match s.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Effective (validated/clamped) value of one setting.
pub fn effective(raw: &Map<String, Value>, spec: &Spec) -> Value {
    let v = raw.get(spec.section).and_then(|s| s.get(spec.key));
    let Some(v) = v else { return spec.default.clone() };
    match spec.kind {
        Kind::Float | Kind::Int => match v {
            Value::Number(n) => match n.as_f64().filter(|f| f.is_finite()) {
                Some(f) => {
                    let c = f.clamp(spec.lo, spec.hi);
                    if spec.kind == Kind::Int {
                        json!(c as i64)
                    } else {
                        json!(c)
                    }
                }
                None => spec.default.clone(),
            },
            _ => spec.default.clone(),
        },
        Kind::Bool => match v {
            Value::Bool(b) => json!(b),
            Value::String(s) if spec.section == "autoswitch" => bool_word(s).map(Value::Bool).unwrap_or(spec.default.clone()),
            _ if spec.section == "autoswitch" => json!(!matches!(v, Value::Null | Value::Bool(false)) && v != &json!(0)),
            _ => spec.default.clone(),
        },
        Kind::Choice => match v.as_str() {
            Some(s) if spec.choices.contains(&s) => v.clone(),
            _ => spec.default.clone(),
        },
        Kind::Str => match v.as_str() {
            Some(s) if !s.is_empty() => v.clone(),
            _ => spec.default.clone(),
        },
    }
}

pub fn get(root: &Path, dotted: &str) -> Value {
    let raw = read_raw(root);
    specs().into_iter().find(|s| s.dotted() == dotted).map(|s| effective(&raw, &s)).unwrap_or(Value::Null)
}

pub struct PollInputs {
    pub threshold: f64,
    pub weekly_threshold: Option<f64>,
    pub models: Vec<String>,
}

pub fn parse_model_names(value: Option<&str>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for part in value.unwrap_or("").split(',') {
        let name = part.trim();
        if !name.is_empty() && !seen.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            seen.push(name.to_string());
        }
    }
    seen
}

pub fn poll_inputs(root: &Path) -> PollInputs {
    let raw = read_raw(root);
    let all = specs();
    let find = |k: &str| all.iter().find(|s| s.dotted() == k).unwrap();
    PollInputs {
        threshold: effective(&raw, find("autoswitch.threshold")).as_f64().unwrap_or(90.0),
        weekly_threshold: effective(&raw, find("autoswitch.weeklyThreshold")).as_f64(),
        models: parse_model_names(effective(&raw, find("autoswitch.model")).as_str()),
    }
}

pub fn format_value(v: &Value) -> String {
    match v {
        Value::Null => "(none)".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && n.is_f64() => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn parse_value(spec: &Spec, raw: &str) -> Result<Value, String> {
    let dotted = spec.dotted();
    match spec.kind {
        Kind::Bool => bool_word(raw).map(Value::Bool).ok_or(format!("{dotted} expects true or false (or 1/0, yes/no), got '{raw}'")),
        Kind::Choice => {
            if spec.choices.contains(&raw) {
                Ok(json!(raw))
            } else {
                Err(format!("{dotted} must be one of: {}", spec.choices.join(", ")))
            }
        }
        Kind::Str => {
            let v = raw.trim();
            if v.is_empty() {
                Err(format!("{dotted} expects a non-empty value; use 'cswap config unset {dotted}' to clear it"))
            } else {
                Ok(json!(v))
            }
        }
        Kind::Int | Kind::Float => {
            let parsed: Option<f64> = if spec.kind == Kind::Int { raw.trim().parse::<i64>().ok().map(|i| i as f64) } else { raw.trim().parse::<f64>().ok() };
            let Some(v) = parsed else {
                let noun = if spec.kind == Kind::Int { "an integer" } else { "a number" };
                return Err(format!("{dotted} expects {noun}, got '{raw}'"));
            };
            if !(spec.lo <= v && v <= spec.hi) {
                return Err(format!("{dotted} must be between {} and {}", format_value(&json!(spec.lo)), format_value(&json!(spec.hi))));
            }
            Ok(if spec.kind == Kind::Int { json!(v as i64) } else { json!(v) })
        }
    }
}

fn read_for_write(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("could not read {}: {e}", path.display())),
        Ok(t) => {
            let t = t.trim();
            match serde_json::from_str::<Value>(if t.is_empty() { "{}" } else { t }) {
                Ok(Value::Object(m)) => Ok(m),
                Ok(_) => Err(format!("{} is not a JSON object; fix or delete it before changing settings", path.display())),
                Err(e) => Err(format!("{} is not valid JSON ({e}); fix or delete it before changing settings", path.display())),
            }
        }
    }
}

pub fn set(root: &Path, dotted: &str, raw_value: &str) -> Result<Value, String> {
    let all = specs();
    let spec = all.iter().find(|s| s.dotted() == dotted).ok_or_else(|| unknown_key(dotted))?;
    let value = parse_value(spec, raw_value)?;
    let path = write_path(root);
    let mut raw = read_for_write(&path)?;
    let schema = raw.get("schemaVersion").cloned().unwrap_or(json!(SCHEMA_VERSION));
    raw.insert("schemaVersion".into(), schema);
    let mut section = raw.get(spec.section).and_then(Value::as_object).cloned().unwrap_or_default();
    section.insert(spec.key.into(), value.clone());
    raw.insert(spec.section.into(), Value::Object(section));
    fsutil::write_json_private_dir(&path, &Value::Object(raw)).map_err(|e| e.to_string())?;
    Ok(value)
}

pub fn unset(root: &Path, dotted: &str) -> Result<bool, String> {
    let all = specs();
    let spec = all.iter().find(|s| s.dotted() == dotted).ok_or_else(|| unknown_key(dotted))?;
    let path = write_path(root);
    let mut raw = read_for_write(&path)?;
    let Some(Value::Object(section)) = raw.get_mut(spec.section) else { return Ok(false) };
    if section.remove(spec.key).is_none() {
        return Ok(false);
    }
    let empty = section.is_empty();
    if empty {
        raw.remove(spec.section);
    }
    let schema = raw.get("schemaVersion").cloned().unwrap_or(json!(SCHEMA_VERSION));
    raw.insert("schemaVersion".into(), schema);
    fsutil::write_json_private_dir(&path, &Value::Object(raw)).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn unknown_key(dotted: &str) -> String {
    let keys: Vec<String> = specs().iter().map(Spec::dotted).collect();
    format!("unknown setting '{dotted}'\nValid keys: {}", keys.join(", "))
}

pub fn is_set(raw: &Map<String, Value>, spec: &Spec) -> bool {
    raw.get(spec.section).and_then(Value::as_object).map(|s| s.contains_key(spec.key)).unwrap_or(false)
}
