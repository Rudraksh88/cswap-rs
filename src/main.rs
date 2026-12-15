//! cswap — fast Rust port of claude-swap's core. Commands this port does not
//! cover (run, auto, tui, export/import, ...) and setups it does not handle
//! (session-mode profiles, custom config dirs, header probes) are handed to
//! the Python cswap unchanged, so every command keeps working.

mod creds;
mod dns;
mod fsutil;
mod http;
mod jsonout;
mod lock;
mod log;
mod oauth;
mod ops;
mod paths;
mod poll;
mod procs;
mod pyjson;
mod render;
mod settings;
mod signin;
mod store;
mod subscription;
mod switcher;

use std::collections::HashSet;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{exit, Command};

use serde_json::Value;

use render::{accent, bold, dim, muted};
use switcher::{CsError, Switcher};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn python_cswap() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("CSWAP_PYTHON") {
        return Some(PathBuf::from(p));
    }
    let h = paths::home();
    [
        h.join(".local/share/uv/tools/claude-swap/bin/cswap"),
        h.join(".local/pipx/venvs/claude-swap/bin/cswap"),
        h.join(".local/share/pipx/venvs/claude-swap/bin/cswap"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Hand the whole invocation to Python cswap. Never returns.
fn delegate(argv: &[String], why: &str) -> ! {
    let Some(py) = python_cswap() else {
        eprintln!("cswap: '{}' needs the Python claude-swap ({why}), which is not installed.\nInstall it with: uv tool install claude-swap", argv.join(" "));
        exit(1);
    };
    if std::env::var_os("CSWAP_RS_DELEGATED").is_some() {
        eprintln!("cswap: delegation loop detected ({}); set CSWAP_PYTHON to the Python cswap", py.display());
        exit(1);
    }
    if log::debug_enabled() {
        eprintln!("DEBUG: delegating to {} ({why})", py.display());
    }
    let err = Command::new(&py).args(argv).env("CSWAP_RS_DELEGATED", "1").exec();
    eprintln!("cswap: could not run {}: {err}", py.display());
    exit(1);
}

/// Setups where only the Python implementation is correct.
fn environment_needs_python(backup: &PathBuf) -> Option<&'static str> {
    if std::env::var_os("CLAUDE_CONFIG_DIR").map(|v| !v.is_empty()).unwrap_or(false) {
        return Some("CLAUDE_CONFIG_DIR is set");
    }
    if std::env::var_os("CLAUDE_SECURESTORAGE_CONFIG_DIR").is_some() {
        return Some("CLAUDE_SECURESTORAGE_CONFIG_DIR is set");
    }
    if paths::legacy_backup_root().exists() {
        return Some("legacy ~/.claude-swap-backup needs migrating");
    }
    if std::fs::read_dir(backup.join("sessions")).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Some("session-mode profiles exist");
    }
    if settings::get(backup, "usage.headerProbe").as_bool() == Some(true) {
        return Some("usage.headerProbe is enabled");
    }
    None
}

struct Args {
    positional: Vec<String>,
    json: bool,
    debug: bool,
    token_status: bool,
    no_fetch: bool,
    force: bool,
    yes: bool,
    unset: bool,
    sso: bool,
    browser: bool,
    strategy: Option<String>,
    model: Option<String>,
    slot: Option<String>,
    email: Option<String>,
    alias: Option<String>,
    unknown: Vec<String>,
}

fn parse(rest: &[String]) -> Args {
    let mut a = Args {
        positional: vec![],
        json: false,
        debug: false,
        token_status: false,
        no_fetch: false,
        force: false,
        yes: false,
        unset: false,
        sso: false,
        browser: false,
        strategy: None,
        model: None,
        slot: None,
        email: None,
        alias: None,
        unknown: vec![],
    };
    let mut it = rest.iter().peekable();
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let value = |it: &mut std::iter::Peekable<std::slice::Iter<String>>| inline.clone().or_else(|| it.next().cloned());
        match flag.as_str() {
            "--json" => a.json = true,
            "--debug" => a.debug = true,
            "--token-status" => a.token_status = true,
            "--no-fetch" | "--cached" => a.no_fetch = true,
            "--force" => a.force = true,
            "-y" | "--yes" => a.yes = true,
            "--unset" => a.unset = true,
            "--sso" => a.sso = true,
            "--browser" => a.browser = true,
            "--strategy" => a.strategy = value(&mut it),
            "--model" => a.model = value(&mut it),
            "--slot" => a.slot = value(&mut it),
            "--email" => a.email = value(&mut it),
            "--alias" => a.alias = value(&mut it),
            f if f.starts_with('-') && f.len() > 1 && !f.chars().skip(1).all(|c| c.is_ascii_digit()) => a.unknown.push(arg.clone()),
            _ => a.positional.push(arg.clone()),
        }
    }
    a
}

/// Normalise legacy flag spellings (`--list`, `--switch-to N`, ...) to verbs.
fn verb_of(argv: &[String]) -> (String, Vec<String>) {
    let legacy = [
        ("--list", "list"),
        ("--status", "status"),
        ("--switch", "switch"),
        ("--switch-to", "switch"),
        ("--add-account", "add"),
        ("--remove-account", "remove"),
        ("--disable-account", "disable"),
        ("--enable-account", "enable"),
        ("--login", "login"),
    ];
    for (i, a) in argv.iter().enumerate() {
        if let Some((_, verb)) = legacy.iter().find(|(f, _)| f == a) {
            let mut rest: Vec<String> = argv[..i].to_vec();
            rest.extend_from_slice(&argv[i + 1..]);
            return (verb.to_string(), rest);
        }
    }
    match argv.iter().position(|a| !a.starts_with('-')) {
        Some(i) => {
            let mut rest: Vec<String> = argv[..i].to_vec();
            rest.extend_from_slice(&argv[i + 1..]);
            let verb = match argv[i].as_str() {
                "ls" => "list",
                "rm" => "remove",
                "update" => "upgrade",
                v => v,
            };
            (verb.to_string(), rest)
        }
        None => (String::new(), argv.to_vec()),
    }
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn help() {
    println!(
        "{}\n\n{}\n  cswap list [--json] [--no-fetch]   list accounts with 5h/7d usage\n  cswap status [--json]              show the current account\n  cswap switch                       rotate to the next account\n  cswap switch <num|email|alias>     switch to a specific account (--force rewrites the live login)\n  cswap switch --strategy best|next-available [--model NAMES]\n  cswap add [--slot N] [--alias A]   save the account Claude Code is signed in as\n  cswap login [num|email] [--email E] [--sso] [--browser] [--alias A]\n  cswap remove <num|email> [-y]      remove an account\n  cswap disable|enable <num|email>   hold an account out of / back into rotation\n  cswap threshold [<num> <pct>|--unset]   per-account switch-away line\n  cswap priority [<num> <tier>|--unset]   per-account priority\n  cswap alias [<num> <name>|--unset]       short names usable anywhere\n  cswap swap <a> <b>                 exchange two accounts' slots\n  cswap move <a> <slot>              move an account to a slot\n  cswap config [list|get|set|unset|path]\n\n{}\n  run, map, unmap, auto, tui/watch, export, import, import-usage, add-token,\n  unclaimed, purge, upgrade, menubar (and bare `cswap`) run the Python cswap.\n  `claude-swap` always runs the Python version.",
        bold(&format!("cswap {VERSION} — fast multi-account switcher for Claude Code (Rust port)")),
        bold("Commands:"),
        bold("Handled by Python claude-swap:")
    );
}

fn config_command(sw: &Switcher, args: &Args) -> Result<(), CsError> {
    let root = &sw.backup_dir;
    let action = args.positional.first().map(String::as_str).unwrap_or("list");
    match action {
        "path" => println!("{}", settings::write_path(root).display()),
        "get" => {
            let key = args.positional.get(1).ok_or_else(|| cserr!("ConfigError", "usage: cswap config get KEY"))?;
            if !settings::specs().iter().any(|s| s.dotted() == *key) {
                return Err(cserr!("ConfigError", "{}", settings::unknown_key(key)));
            }
            let v = settings::get(root, key);
            if args.json {
                print_json(&serde_json::json!({"key": key, "value": v}));
            } else {
                println!("{}", settings::format_value(&v));
            }
        }
        "set" => {
            let (Some(key), Some(val)) = (args.positional.get(1), args.positional.get(2)) else {
                return Err(cserr!("ConfigError", "usage: cswap config set KEY VALUE"));
            };
            let v = settings::set(root, key, val).map_err(|e| cserr!("ConfigError", "{e}"))?;
            println!("{} {key} = {}", accent("Set"), settings::format_value(&v));
        }
        "unset" => {
            let key = args.positional.get(1).ok_or_else(|| cserr!("ConfigError", "usage: cswap config unset KEY"))?;
            if settings::unset(root, key).map_err(|e| cserr!("ConfigError", "{e}"))? {
                println!("{} {key} (back to the default)", accent("Unset"));
            } else {
                println!("{}", dim(&format!("{key} was not set")));
            }
        }
        "list" => {
            let raw = settings::read_raw(root);
            let specs = settings::specs();
            if args.json {
                let rows: Vec<Value> = specs.iter().map(|s| serde_json::json!({"key": s.dotted(), "value": settings::effective(&raw, s), "set": settings::is_set(&raw, s), "default": s.default})).collect();
                print_json(&serde_json::json!({"settings": rows}));
            } else {
                for s in &specs {
                    let v = settings::format_value(&settings::effective(&raw, s));
                    let tag = if settings::is_set(&raw, s) { String::new() } else { format!(" {}", dim("(default)")) };
                    println!("  {:<34}{v}{tag}", muted(&s.dotted()));
                }
                println!("{}", dim(&format!("  file: {}", settings::write_path(root).display())));
            }
        }
        other => return Err(cserr!("ConfigError", "unknown config action '{other}' (list, get, set, unset, path)")),
    }
    Ok(())
}

fn run(sw: &Switcher, verb: &str, args: &Args, argv: &[String]) -> Result<(), CsError> {
    let p = |i: usize| args.positional.get(i).map(String::as_str);
    match verb {
        "list" => {
            let empty = HashSet::new();
            let fetch = args.no_fetch.then_some(&empty);
            if let Some(v) = sw.list_accounts(args.token_status, args.json, fetch)? {
                print_json(&v);
            }
        }
        "status" => {
            if let Some(v) = sw.status(args.json)? {
                print_json(&v);
            }
        }
        "switch" => {
            let data = sw.seq_or_empty();
            let api_key_involved = switcher::accounts(&data).values().any(|a| a.get("kind").and_then(Value::as_str) == Some("api_key"))
                || creds::read_active().map(|c| creds::looks_like_api_key(&c)).unwrap_or(false);
            if api_key_involved {
                delegate(argv, "API-key accounts are managed");
            }
            let models = match &args.model {
                Some(m) => settings::parse_model_names(Some(m)),
                None => settings::poll_inputs(&sw.backup_dir).models,
            };
            let result = match p(0) {
                Some(target) => sw.switch_to(target, args.json, args.force)?,
                None => sw.switch(args.strategy.as_deref(), args.json, models)?,
            };
            if let Some(v) = result {
                print_json(&v);
            }
        }
        "add" => {
            let slot = args.slot.as_deref().map(|s| s.parse::<i64>().map_err(|_| cserr!("ValidationError", "--slot expects a number"))).transpose()?;
            sw.add_account(slot, args.yes, args.alias.as_deref())?;
        }
        "login" => sw.login_account(p(0).filter(|s| !s.is_empty()), args.email.as_deref(), args.sso, args.alias.as_deref(), args.browser)?,
        "remove" => sw.remove_account(p(0).ok_or_else(|| cserr!("ValidationError", "usage: cswap remove <num|email>"))?, args.yes)?,
        "disable" | "enable" => sw.set_disabled(p(0).ok_or_else(|| cserr!("ValidationError", "usage: cswap {verb} <num|email>"))?, verb == "disable")?,
        "alias" => match (p(0), p(1)) {
            (None, _) => {
                let rows = sw.list_aliases();
                if rows.is_empty() {
                    println!("{}", dim("No aliases set. Add one with: cswap alias <num|email> <name>"));
                }
                for (n, al, e) in rows {
                    println!("  {n}: {} ({e})", accent(&al));
                }
            }
            (Some(id), _) if args.unset => {
                let n = sw.unset_alias(id)?;
                println!("{} alias for Account-{n}", accent("Removed"));
            }
            (Some(id), Some(name)) => {
                let (n, al) = sw.set_alias(id, name)?;
                println!("{} Account-{n} alias to {}", accent("Set"), accent(&al));
            }
            (Some(_), None) => return Err(cserr!("ValidationError", "usage: cswap alias <num|email> <name>  (or --unset)")),
        },
        "threshold" | "priority" => match p(0) {
            None => {
                let data = sw.seq_or_empty();
                if verb == "threshold" {
                    let pi = settings::poll_inputs(&sw.backup_dir);
                    println!("Global default: {}%", settings::format_value(&serde_json::json!(pi.threshold)));
                }
                for n in switcher::sequence(&data) {
                    let k = n.to_string();
                    let e = switcher::acct_str(&data, &k, "email");
                    if verb == "threshold" {
                        if let Some(t) = Switcher::threshold_of(&data, &k) {
                            println!("  {k}: {}% ({e})", settings::format_value(&serde_json::json!(t)));
                        }
                    } else {
                        let pr = switcher::num_of(&data, &k, "priority").unwrap_or(0.0) as i64;
                        println!("  {k}: {pr} ({e})");
                    }
                }
            }
            Some(id) => {
                let value = if args.unset { None } else { Some(p(1).ok_or_else(|| cserr!("ValidationError", "usage: cswap {verb} <num|email> <value>  (or --unset)"))?) };
                if verb == "threshold" {
                    sw.set_threshold(id, value)?
                } else {
                    sw.set_priority(id, value)?
                }
            }
        },
        "swap" => {
            let (Some(a), Some(b)) = (p(0), p(1)) else { return Err(cserr!("ValidationError", "usage: cswap swap <a> <b>")) };
            let (x, y) = sw.swap_accounts(a, b)?;
            println!("{} slots {x} and {y}", accent("Swapped"));
        }
        "move" => {
            let (Some(a), Some(t)) = (p(0), p(1)) else { return Err(cserr!("ValidationError", "usage: cswap move <a> <slot>")) };
            let (src, dst, swapped) = sw.move_account(a, t)?;
            if src == dst {
                println!("{}", dim(&format!("Account is already in slot {dst}.")));
            } else if swapped {
                println!("{} slots {src} and {dst}", accent("Swapped"));
            } else {
                println!("{} slot {src} → {dst}", accent("Moved"));
            }
        }
        "config" => config_command(sw, args)?,
        _ => unreachable!(),
    }
    Ok(())
}

fn restore_symlink_after_upgrade() {
    // `uv tool upgrade` re-points ~/.local/bin/cswap at the Python entry
    // point; put the Rust binary back.
    let link = paths::home().join(".local/bin/cswap");
    let Ok(me) = std::env::current_exe() else { return };
    let points_at_me = std::fs::read_link(&link).map(|t| t == me).unwrap_or(false);
    if !points_at_me && (std::fs::symlink_metadata(&link).is_ok()) {
        let _ = std::fs::remove_file(&link);
        let _ = std::os::unix::fs::symlink(&me, &link);
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--version") {
        println!("cswap {VERSION} (Rust)");
        return;
    }
    if argv.first().map(String::as_str) == Some("debug-resolve") {
        for host in &argv[1..] {
            let t = std::time::Instant::now();
            match dns::resolve(host) {
                Ok(a) => println!("{host}: {:?} in {:.0?}", a.iter().map(|x| x.ip()).collect::<Vec<_>>(), t.elapsed()),
                Err(e) => println!("{host}: error {e} after {:.0?}", t.elapsed()),
            }
        }
        return;
    }
    let (verb, rest) = verb_of(&argv);
    let args = parse(&rest);
    if verb == "help" || argv.iter().any(|a| a == "-h" || a == "--help") && matches!(verb.as_str(), "" | "help") {
        help();
        return;
    }
    const PORTED: &[&str] = &["list", "status", "switch", "add", "login", "remove", "disable", "enable", "alias", "threshold", "priority", "swap", "move", "config"];
    if !PORTED.contains(&verb.as_str()) || argv.iter().any(|a| a == "-h" || a == "--help") {
        if verb == "upgrade" {
            if let Some(py) = python_cswap() {
                let status = Command::new(py).args(&argv).env("CSWAP_RS_DELEGATED", "1").status();
                restore_symlink_after_upgrade();
                println!("{}", dim("The Rust cswap updates separately: run ./install.sh in your cswap-rs checkout"));
                exit(status.map(|s| s.code().unwrap_or(1)).unwrap_or(1));
            }
        }
        delegate(&argv, "command not in the Rust port");
    }
    if !args.unknown.is_empty() {
        delegate(&argv, "option not in the Rust port");
    }
    let sw = Switcher::new();
    if let Some(why) = environment_needs_python(&sw.backup_dir) {
        delegate(&argv, why);
    }
    if unsafe { libc::geteuid() } == 0 && std::env::var_os("container").is_none() && !std::path::Path::new("/.dockerenv").exists() {
        eprintln!("{}", render::crit_text("Error: Do not run this script as root (unless running in a container)"));
        exit(1);
    }
    log::init(sw.backup_dir.clone(), args.debug);
    render::set_theme(settings::get(&sw.backup_dir, "ui.theme").as_str().unwrap_or("auto"));
    if let Err(e) = run(&sw, &verb, &args, &argv) {
        if args.json {
            print_json(&jsonout::error_envelope(e.kind, &e.msg));
        } else {
            eprintln!("{}", render::crit_text(&format!("Error: {}", e.msg)));
        }
        exit(1);
    }
}
