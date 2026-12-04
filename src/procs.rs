//! Running Claude Code instances, from `~/.claude/sessions/*.json` and
//! `~/.claude/ide/*.lock` (port of process_detection.py, Linux path).

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::paths;

pub struct Session {
    pub pid: i64,
    pub cwd: String,
    pub entrypoint: String,
}

pub struct Ide {
    pub name: String,
    pub folders: Vec<String>,
}

pub fn pid_alive(pid: i64) -> bool {
    if pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn start_ticks(pid: i64) -> Option<String> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = text.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    fields.get(19).filter(|f| f.chars().all(|c| c.is_ascii_digit())).map(|s| s.to_string())
}

fn pid_matches(pid: i64, proc_start: Option<&str>) -> bool {
    match proc_start {
        Some(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => start_ticks(pid).map(|t| t == s).unwrap_or(true),
        _ => true,
    }
}

/// `(live sessions, unreadable record count)`.
pub fn scan_sessions(claude_dir: &Path) -> (Vec<Session>, usize) {
    let dir = claude_dir.join("sessions");
    let rd = match fs::read_dir(&dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (vec![], 0),
        Err(_) => return (vec![], 1),
    };
    let mut out = Vec::new();
    let mut unreadable = 0;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(data) = fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            unreadable += 1;
            continue;
        };
        let Some(pid) = data.get("pid").and_then(Value::as_i64) else {
            unreadable += 1;
            continue;
        };
        if !pid_alive(pid) || !pid_matches(pid, data.get("procStart").and_then(Value::as_str)) {
            continue;
        }
        out.push(Session {
            pid,
            cwd: data.get("cwd").and_then(Value::as_str).unwrap_or("").to_string(),
            entrypoint: data.get("entrypoint").and_then(Value::as_str).unwrap_or("").to_string(),
        });
    }
    (out, unreadable)
}

pub fn ide_instances(claude_dir: &Path) -> Vec<Ide> {
    let Ok(rd) = fs::read_dir(claude_dir.join("ide")) else { return vec![] };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("lock") {
            continue;
        }
        let Some(data) = fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        let Some(pid) = data.get("pid").and_then(Value::as_i64) else { continue };
        if !pid_alive(pid) {
            continue;
        }
        let name = data.get("ideName").and_then(Value::as_str).unwrap_or("Unknown IDE");
        out.push(Ide {
            name: if name == "Visual Studio Code" { "VS Code".into() } else { name.into() },
            folders: data.get("workspaceFolders").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
        });
    }
    out
}

pub fn entrypoint_label(e: &str) -> String {
    match e {
        "cli" => "CLI",
        "claude-vscode" => "VS Code",
        "claude-desktop" => "Desktop",
        "sdk-cli" | "sdk-ts" | "sdk-py" => "SDK",
        "mcp" => "MCP",
        "local-agent" => "Agent",
        "remote" => "Remote",
        other => other,
    }
    .to_string()
}

/// Grouped `(label, cwd) -> (sessions, ide)`, most active first.
pub fn instance_groups() -> Vec<(String, String, usize, usize)> {
    let dir = paths::claude_config_home();
    let (sessions, _) = scan_sessions(&dir);
    let mut groups: Vec<(String, String, usize, usize)> = Vec::new();
    let mut bump = |label: String, cwd: String, s: usize, i: usize| {
        if let Some(g) = groups.iter_mut().find(|g| g.0 == label && g.1 == cwd) {
            g.2 += s;
            g.3 += i;
        } else {
            groups.push((label, cwd, s, i));
        }
    };
    for s in sessions {
        bump(entrypoint_label(&s.entrypoint), paths::abbreviate(&s.cwd), 1, 0);
    }
    for ide in ide_instances(&dir) {
        for f in ide.folders {
            bump(ide.name.clone(), paths::abbreviate(&f), 0, 1);
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.2 + g.3));
    groups
}
