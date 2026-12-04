//! Terminal output: the account list with usage bars (same glyphs and
//! palette as Python cswap), plus the small styling helpers.

use std::io::IsTerminal;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::jsonout::{self, compute_pace};
use crate::oauth::{self, num};
use crate::store::{UsageEntry, STALE_OK_S};
use crate::subscription;

const WARN_PCT: f64 = 70.0;
const CRIT_PCT: f64 = 90.0;
const BAR_MIN: usize = 10;
const BAR_MAX: usize = 30;

pub struct Palette {
    pub accent: (u8, u8, u8),
    pub muted: (u8, u8, u8),
    pub ok: (u8, u8, u8),
    pub warn: (u8, u8, u8),
    pub crit: (u8, u8, u8),
    pub track: (u8, u8, u8),
    pub background: (u8, u8, u8),
    pub info: (u8, u8, u8),
}

const DARK: Palette = Palette {
    accent: (0xd7, 0x87, 0x5f),
    muted: (0x8a, 0x8a, 0x8a),
    ok: (0x87, 0xaf, 0x87),
    warn: (0xd7, 0xaf, 0x5f),
    crit: (0xd7, 0x5f, 0x5f),
    track: (0x3a, 0x3a, 0x3a),
    background: (0x14, 0x14, 0x14),
    info: (0x87, 0xaf, 0xd7),
};

const LIGHT: Palette = Palette {
    accent: (0x95, 0x4c, 0x2a),
    muted: (0x63, 0x5d, 0x55),
    ok: (0x3d, 0x6b, 0x3d),
    warn: (0x79, 0x59, 0x11),
    crit: (0xad, 0x31, 0x28),
    track: (0xce, 0xc7, 0xba),
    background: (0xfa, 0xf7, 0xf2),
    info: (0x2f, 0x5f, 0x8f),
};

static COLORS: OnceLock<bool> = OnceLock::new();
static THEME_LIGHT: OnceLock<bool> = OnceLock::new();

pub fn colors() -> bool {
    *COLORS.get_or_init(|| {
        if std::env::var_os("NO_COLOR").is_some() {
            return false;
        }
        if std::env::var_os("FORCE_COLOR").is_some() {
            return true;
        }
        std::io::stdout().is_terminal() && std::env::var("TERM").map(|t| t != "dumb").unwrap_or(true)
    })
}

pub fn set_theme(setting: &str) {
    let light = match setting {
        "light" => true,
        "dark" => false,
        _ => std::env::var("COLORFGBG").ok().and_then(|v| v.rsplit(';').next().and_then(|b| b.parse::<u8>().ok())).map(|b| b == 7 || b == 15).unwrap_or(false),
    };
    let _ = THEME_LIGHT.set(light);
}

pub fn pal() -> &'static Palette {
    if *THEME_LIGHT.get().unwrap_or(&false) {
        &LIGHT
    } else {
        &DARK
    }
}

fn wrap(code: &str, s: &str) -> String {
    if colors() && !s.is_empty() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

pub fn fg(c: (u8, u8, u8), s: &str) -> String {
    wrap(&format!("38;2;{};{};{}", c.0, c.1, c.2), s)
}
pub fn bold(s: &str) -> String {
    wrap("1", s)
}
pub fn dim(s: &str) -> String {
    wrap("2", s)
}
pub fn accent(s: &str) -> String {
    fg(pal().accent, s)
}
pub fn muted(s: &str) -> String {
    fg(pal().muted, s)
}
pub fn bold_accent(s: &str) -> String {
    let c = pal().accent;
    wrap(&format!("1;38;2;{};{};{}", c.0, c.1, c.2), s)
}
pub fn warn_text(s: &str) -> String {
    fg(pal().warn, s)
}
pub fn crit_text(s: &str) -> String {
    fg(pal().crit, s)
}
pub fn ok_text(s: &str) -> String {
    fg(pal().ok, s)
}

pub fn warning(msg: &str) {
    eprintln!("{}", warn_text(msg));
}

pub fn severity(pct: Option<f64>) -> (u8, u8, u8) {
    match pct {
        None => pal().muted,
        Some(p) if p >= CRIT_PCT => pal().crit,
        Some(p) if p >= WARN_PCT => pal().warn,
        Some(_) => pal().ok,
    }
}

pub fn columns() -> usize {
    terminal_size::terminal_size().map(|(w, _)| w.0 as usize).unwrap_or(100)
}

// ---- usage rows -------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum RowKind {
    Spend,
    Window,
    Passed,
    Rejected,
}

#[derive(Clone)]
pub struct UsageRow {
    label: String,
    kind: RowKind,
    pct: Option<f64>,
    reset: Option<(String, String)>,
    resets_in_s: Option<f64>,
    marker: String,
    amounts: Option<String>,
}

fn pace_marker(w: &Map<String, Value>, fetched_at: Option<f64>) -> String {
    match compute_pace(w, fetched_at) {
        Some(p) if p.ahead => "  (ahead of pace)".into(),
        _ => String::new(),
    }
}

pub fn build_rows(usage: &Map<String, Value>, fetched_at: Option<f64>) -> Vec<UsageRow> {
    let now = oauth::now_s();
    let resets_in = |w: &Map<String, Value>| oauth::parse_reset_ts(w.get("resets_at")).map(|t| t - now);
    let mut rows = Vec::new();
    if let Some(s) = usage.get("spend").and_then(Value::as_object) {
        rows.push(UsageRow {
            label: "$$".into(),
            kind: RowKind::Spend,
            pct: num(s.get("pct")),
            reset: oauth::fresh_reset_strings(s),
            resets_in_s: resets_in(s),
            marker: String::new(),
            amounts: Some(format!("${:.2} / ${:.2}", num(s.get("used")).unwrap_or(0.0), num(s.get("limit")).unwrap_or(0.0))),
        });
    }
    let mut push_window = |label: String, w: &Map<String, Value>, marker: String| {
        if oauth::window_reset_passed(w, now) {
            rows.push(UsageRow { label, kind: RowKind::Passed, pct: None, reset: oauth::fresh_reset_strings(w), resets_in_s: None, marker: String::new(), amounts: None });
        } else {
            rows.push(UsageRow { label, kind: RowKind::Window, pct: num(w.get("pct")), reset: oauth::fresh_reset_strings(w), resets_in_s: resets_in(w), marker, amounts: None });
        }
    };
    if let Some(w) = usage.get("five_hour").and_then(Value::as_object) {
        push_window("5h".into(), w, String::new());
    }
    if let Some(w) = usage.get("seven_day").and_then(Value::as_object) {
        push_window("7d".into(), w, pace_marker(w, fetched_at));
    }
    for w in usage.get("scoped").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let marker = if num(w.get("pct")).unwrap_or(0.0) >= 100.0 { "  (!)".into() } else { pace_marker(w, fetched_at) };
        push_window(w.get("name").and_then(Value::as_str).unwrap_or("?").to_string(), w, marker);
    }
    if let Some(r) = usage.get("rejected").and_then(Value::as_object) {
        rows.push(UsageRow { label: "probe".into(), kind: RowKind::Rejected, pct: Some(100.0), reset: oauth::fresh_reset_strings(r), resets_in_s: resets_in(r), marker: String::new(), amounts: None });
    }
    rows
}

fn pct_text(row: &UsageRow) -> String {
    match row.pct {
        None => "   ?".into(),
        Some(p) => format!("{:>3.0}%", p),
    }
}

fn tail_plain(row: &UsageRow) -> String {
    match row.kind {
        RowKind::Rejected => match &row.reset {
            None => "rejected".into(),
            Some((c, k)) => format!("rejected   until {k:<12}  in {c}"),
        },
        RowKind::Passed => format!("{}   {:<6} {}", pct_text(row), "reset", row.reset.as_ref().map(|r| r.1.as_str()).unwrap_or("")),
        RowKind::Spend => match &row.reset {
            None => format!("{}   {}", pct_text(row), row.amounts.clone().unwrap_or_default()),
            Some((_, k)) => format!("{}   resets {k:<12}  {}", pct_text(row), row.amounts.clone().unwrap_or_default()),
        },
        RowKind::Window => match &row.reset {
            None => format!("{}{}", pct_text(row), row.marker),
            Some((c, k)) => format!("{}   resets {k:<12}  in {c}{}", pct_text(row), row.marker),
        },
    }
}

fn tail_styled(row: &UsageRow, stale: bool) -> String {
    let p = pal();
    if row.kind == RowKind::Rejected {
        let mut s = crit_text("rejected");
        if let Some((c, k)) = &row.reset {
            s += &muted(&format!("   until {k:<12}  "));
            s += &dim(&format!("in {c}"));
        }
        return s;
    }
    let pct_s = if row.pct.is_some() {
        let t = fg(severity(row.pct), &pct_text(row));
        if stale {
            dim(&t)
        } else {
            t
        }
    } else {
        muted(&pct_text(row))
    };
    let mut s = pct_s;
    if row.kind == RowKind::Passed {
        s += &muted(&format!("   {:<6} {}", "reset", row.reset.as_ref().map(|r| r.1.as_str()).unwrap_or("")));
        return s;
    }
    match &row.reset {
        Some((c, k)) => {
            s += &muted(&format!("   resets {k:<12}  "));
            if row.kind == RowKind::Spend {
                s += &muted(row.amounts.as_deref().unwrap_or(""));
                return s;
            }
            let relief = if row.label == "5h" { 3600.0 } else { 86400.0 };
            let soon = row.pct.map(|p| p >= WARN_PCT).unwrap_or(false) && row.resets_in_s.map(|r| r <= relief).unwrap_or(false);
            let cd = format!("in {c}");
            s += &if soon { fg(p.ok, &cd) } else { dim(&cd) };
        }
        None if row.kind == RowKind::Spend => {
            s += &muted(&format!("   {}", row.amounts.as_deref().unwrap_or("")));
            return s;
        }
        None => {}
    }
    if !row.marker.is_empty() {
        s += &fg(if row.marker.contains("(!)") { p.crit } else { p.warn }, &row.marker);
    }
    s
}

fn bar(pct: Option<f64>, width: usize, stale: bool, tick: Option<f64>) -> String {
    let p = pal();
    let Some(pct) = pct else { return fg(p.track, &"─".repeat(width)) };
    let cells = pct.clamp(0.0, 100.0) / 100.0 * width as f64;
    let full = cells as usize;
    let half = cells - full as f64 >= 0.5 && full < width;
    let tick_at = tick.map(|t| ((t / 100.0 * width as f64).round() as usize).min(width - 1));
    let color = severity(Some(pct));
    let paint = |s: &str| if stale { dim(&fg(color, s)) } else { fg(color, s) };
    let mut out = String::new();
    for i in 0..width {
        if Some(i) == tick_at {
            out += &fg(p.warn, "┃");
        } else if i < full {
            out += &paint("━");
        } else if i == full && half {
            out += &paint("╸");
        } else {
            out += &fg(p.track, "─");
        }
    }
    out
}

pub struct Layout {
    pub bar_width: usize,
    pub label_width: usize,
    pub threshold: Option<f64>,
    pub weekly_threshold: Option<f64>,
}

fn tree(lines: Vec<String>) -> Vec<String> {
    let n = lines.len();
    lines.into_iter().enumerate().map(|(i, l)| format!("{} {l}", dim(if i + 1 == n { "└" } else { "├" }))).collect()
}

pub const SENTINEL_NOTES: &[(&str, &str)] = &[
    (jsonout::TOKEN_EXPIRED, "token expired — refresh deferred this pass; retries automatically"),
    (jsonout::FOREIGN_CREDENTIAL, "live credential belongs to another account — a switch repairs it"),
    (jsonout::API_KEY, "API key (no quota)"),
    (jsonout::KEYCHAIN_UNAVAILABLE, "keychain unavailable — locked or in use; try again"),
    (jsonout::RELOGIN_REQUIRED, "re-login needed — refresh token dead; run: cswap login"),
];

pub fn error_note(e: &str) -> String {
    match e {
        "store-unmirrored" => "CLAUDE_SECURESTORAGE_CONFIG_DIR set — unset it or run from a normal shell",
        "invalid_client" => "cswap's OAuth client was rejected — systemic, not this account",
        "consume-busy" => "another cswap surface holds the slot — retries next pass",
        "stash-unreadable" => "this slot's stashed successor is unreadable — fix the file, then retry; `cswap unclaimed` inspects it",
        "live-login" => "the live login is this account's, so Claude Code renews it — switch to this account to realign",
        "oauth_not_allowed_for_organization" => "this account's organization does not allow OAuth sign-in (a lapsed plan or an org policy), so its usage cannot be read — renewing the plan restores it",
        "tls-cert" => "the TLS certificate was refused — trust the proxy CA in the OS store or via SSL_CERT_FILE; otherwise check for a captive portal or a wrong system clock",
        "setup-token" => "setup-tokens cannot read the usage endpoint — `cswap config set usage.headerProbe true` reads it from a 1-token request",
        other => other,
    }
    .to_string()
}

pub fn sentinel_note(s: &str, num: i64) -> String {
    let note = SENTINEL_NOTES.iter().find(|(k, _)| *k == s).map(|(_, v)| v.to_string()).unwrap_or_else(|| s.to_string());
    if s == jsonout::RELOGIN_REQUIRED {
        format!("{note} {num}")
    } else {
        note
    }
}

fn last_seen_note(e: &UsageEntry) -> Option<String> {
    let (lg, f) = (e.last_good.as_ref()?, e.fetched_at?);
    let h = oauth::account_headroom(Some(lg), &[])?;
    Some(format!("last seen {:.0}% used · {}", 100.0 - h, oauth::format_age(f)))
}

fn login_row(login_expires_at: Option<f64>, quarantined: bool) -> Option<(String, String, bool)> {
    let left = oauth::login_time_left(login_expires_at, quarantined)?;
    let clock = oauth::login_expiry_clock(login_expires_at?);
    if left <= 0.0 {
        Some(("login".into(), format!("{:4}  expired {clock:<12}  re-login needed", ""), true))
    } else {
        Some(("login".into(), format!("{:4}  expires {clock:<12}  in {}", "", oauth::format_countdown(left)), false))
    }
}

fn age_head(e: &UsageEntry, has_rows: bool) -> (Option<String>, Option<String>) {
    let (Some(age), Some(f)) = (e.age_s, e.fetched_at) else { return (None, None) };
    if !has_rows || age <= crate::poll::SERVE_TTL_S {
        return (None, None);
    }
    let a = oauth::format_age(f);
    if let Some(err) = &e.last_error {
        return (Some(format!("last read {a} ({})", error_note(err))), None);
    }
    if matches!(e.decision(), crate::store::Decision::Unknown) {
        return (Some(format!("last read {a}")), None);
    }
    (None, Some(format!(" · {a}")))
}

pub fn row_widths(e: &UsageEntry, login_expires_at: Option<f64>) -> (Vec<usize>, Vec<usize>) {
    if e.sentinel.is_some() || e.last_good.is_none() {
        return (vec![], vec![]);
    }
    let rows = build_rows(e.last_good.as_ref().unwrap(), e.fetched_at);
    let labels: Vec<usize> = rows.iter().map(|r| r.label.chars().count()).collect();
    let mut tails: Vec<usize> = rows.iter().map(|r| tail_plain(r).chars().count()).collect();
    let (_, suffix) = age_head(e, !rows.is_empty());
    if let (Some(s), Some(last)) = (suffix, tails.last_mut()) {
        *last += s.chars().count();
    }
    let mut labels = labels;
    if let Some((l, body, _)) = login_row(login_expires_at, false) {
        labels.push(l.len());
        tails.push(body.chars().count());
    }
    (labels, tails)
}

pub fn make_layout(indent: usize, threshold: Option<f64>, weekly: Option<f64>, labels: &[usize], tails: &[usize]) -> Option<Layout> {
    if !std::io::stdout().is_terminal() {
        return None;
    }
    let label_width = labels.iter().copied().max().unwrap_or(0);
    let tail_width = tails.iter().copied().max().unwrap_or(0);
    let room = columns() as isize - indent as isize - 2 - (label_width as isize + 1) - 1 - 1 - tail_width as isize;
    if room < BAR_MIN as isize {
        return None;
    }
    Some(Layout { bar_width: (room as usize).clamp(BAR_MIN, BAR_MAX), label_width, threshold, weekly_threshold: weekly })
}

/// Lines under an account header (without the left indent).
pub fn entry_lines(e: &UsageEntry, login_expires_at: Option<f64>, num_: i64, layout: Option<&Layout>) -> Vec<String> {
    let p = pal();
    let quarantined = e.sentinel.as_deref() == Some(jsonout::RELOGIN_REQUIRED);
    let login = login_row(login_expires_at, quarantined);
    let login_compact = login.as_ref().map(|(l, body, expired)| {
        let t = format!("{:<w$} {body}", format!("{l}:"), w = l.len() + 1);
        if *expired {
            crit_text(&t)
        } else {
            muted(&t)
        }
    });
    if let Some(s) = &e.sentinel {
        let style = if quarantined { p.crit } else if s == jsonout::API_KEY { p.muted } else { p.warn };
        let mut out = vec![fg(style, &sentinel_note(s, num_))];
        let mut children = Vec::new();
        if s != jsonout::API_KEY {
            if let Some(ls) = last_seen_note(e) {
                children.push(muted(&ls));
            }
        }
        if let Some(l) = login_compact {
            children.push(l);
        }
        out.extend(tree(children));
        return out;
    }
    if let Some(lg) = &e.last_good {
        let rows = build_rows(lg, e.fetched_at);
        let stale = e.age_s.map(|a| a > STALE_OK_S).unwrap_or(false);
        let (head, suffix) = age_head(e, !rows.is_empty());
        let mut lines: Vec<String> = match layout {
            Some(l) => rows
                .iter()
                .map(|r| {
                    let tick = if r.label == "5h" || r.label == "$$" || l.weekly_threshold.is_none() { l.threshold } else { l.weekly_threshold };
                    format!("{} {} {}", muted(&format!("{:<w$}", format!("{}:", r.label), w = l.label_width + 1)), bar(r.pct, l.bar_width, stale, tick), tail_styled(r, stale))
                })
                .collect(),
            None => {
                let w = rows.iter().map(|r| r.label.len()).chain(login.iter().map(|x| x.0.len())).max().unwrap_or(0) + 1;
                rows.iter().map(|r| muted(&format!("{:<w$} {}", format!("{}:", r.label), tail_plain(r)))).collect()
            }
        };
        if let (Some(s), Some(last)) = (suffix, lines.last_mut()) {
            last.push_str(&dim(&s));
        }
        if let Some((l, body, expired)) = &login {
            let line = match layout {
                Some(lay) => format!("{} {}", muted(&format!("{:<w$}", format!("{l}:"), w = lay.label_width + 1)), {
                    let t = format!("{}{body}", " ".repeat(lay.bar_width + 1));
                    if *expired {
                        crit_text(&t)
                    } else {
                        muted(&t)
                    }
                }),
                None => login_compact.clone().unwrap_or_default(),
            };
            lines.push(line);
        }
        let mut out = Vec::new();
        if let Some(h) = head {
            out.push(warn_text(&h));
        }
        out.extend(tree(lines));
        return out;
    }
    let mut detail = "usage unavailable".to_string();
    if let Some(err) = &e.last_error {
        detail += &format!(" ({})", error_note(err));
    }
    let mut out = vec![warn_text(&detail)];
    if let Some(l) = login_compact {
        out.extend(tree(vec![l]));
    }
    out
}

pub fn plan_text(record: &Map<String, Value>) -> String {
    let plan = record.get("plan").and_then(Value::as_object).cloned().unwrap_or_default();
    let label = subscription::plan_label(&plan);
    let p = pal();
    let styled = if subscription::is_expired(&plan) {
        warn_text(&label)
    } else if label.starts_with("Ultra") {
        bold_accent(&label)
    } else if label.starts_with("Max") {
        accent(&label)
    } else if label == "Team" || label == "Enterprise" {
        fg(p.info, &label)
    } else {
        muted(&label)
    };
    let mut s = format!("{}{}", muted("  · "), styled);
    if let Some(f) = num(record.get("fetchedAt")) {
        if oauth::now_s() - f >= 2.0 * subscription::PLAN_TTL_S {
            s += &dim(&format!(" ({})", oauth::format_age(f)));
        }
    }
    s
}

pub struct Header<'a> {
    pub num: i64,
    pub email: &'a str,
    pub alias: &'a str,
    pub tag: Option<String>,
    pub active: bool,
    pub disabled: bool,
    pub plan: Option<&'a Map<String, Value>>,
}

pub fn header(h: Header) -> String {
    let p = pal();
    let mut s = dim(&format!("{:>3}  ", h.num));
    if !h.alias.is_empty() {
        s += &bold_accent(h.alias);
        s += &muted(&format!("  {}", h.email));
    } else {
        s += &bold(h.email);
    }
    if let Some(t) = h.tag {
        s += &dim(&format!("  [{t}]"));
    }
    if h.active {
        s += "  ";
        s += &if colors() {
            let (b, a) = (p.background, p.accent);
            format!("\x1b[1;38;2;{};{};{};48;2;{};{};{}m ACTIVE \x1b[0m", b.0, b.1, b.2, a.0, a.1, a.2)
        } else {
            "[ACTIVE]".into()
        };
    }
    if h.disabled {
        s += &muted("  (disabled)");
    }
    if let Some(plan) = h.plan {
        s += &plan_text(plan);
    }
    s
}

pub fn instance_lines(groups: &[(String, String, usize, usize)]) -> Vec<String> {
    if groups.is_empty() {
        return vec![];
    }
    let p = pal();
    let label_w = groups.iter().map(|g| g.0.chars().count()).max().unwrap_or(0);
    let path_w = groups.iter().map(|g| g.1.chars().count()).max().unwrap_or(0);
    let fits = groups.iter().all(|g| 2 + 2 + label_w + 2 + path_w + 2 + 14 <= columns() || g.1.is_empty());
    groups
        .iter()
        .map(|(label, cwd, sessions, ide)| {
            let tint = match label.as_str() {
                "CLI" => p.accent,
                "Desktop" => p.info,
                "SDK" | "MCP" | "Agent" | "Remote" => p.muted,
                _ => (0xaf, 0x87, 0xd7),
            };
            let mut counts = dim("(");
            if *sessions > 0 {
                counts += &accent(&sessions.to_string());
                counts += &dim(&format!(" session{}", if *sessions > 1 { "s" } else { "" }));
            }
            if *ide > 0 {
                counts += &dim(if *sessions > 0 { ", IDE" } else { "IDE" });
            }
            counts += &dim(")");
            let pad_path = if fits { path_w } else { 0 };
            format!(
                "  {} {}  {}{}  {counts}",
                fg(tint, "●"),
                fg(tint, &format!("{label:<label_w$}")),
                cwd,
                " ".repeat(pad_path.saturating_sub(cwd.chars().count())),
            )
        })
        .collect()
}
