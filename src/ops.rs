//! Account orchestration, part 2: the commands (list, status, switch, add,
//! login, remove, alias, policies, swap/move).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, Write};

use serde_json::{json, Map, Value};

use crate::cserr;
use crate::creds::{self, looks_like_api_key};
use crate::fsutil;
use crate::jsonout::{self as J, account_ref};
use crate::lock::{claude_config_lock, claude_credentials_lock, FileLock};
use crate::log;
use crate::oauth::{self, fp};
use crate::paths;
use crate::poll;
use crate::procs;
use crate::render::{self as V, accent, bold, dim, muted, warning};
use crate::settings;
use crate::store::{Decision, Identities, UsageEntry};
use crate::switcher::{acct_str, accounts, sequence, CsError, Data, Info, Switcher, R};

pub fn prompt(question: &str) -> Option<String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

fn tag_text(mode: &str, emails: &[String], email: &str, org_name: &str) -> Option<String> {
    let shown = mode == "on" || (mode == "auto" && emails.iter().filter(|e| *e == email).count() > 1);
    shown.then(|| if org_name.is_empty() { "personal".to_string() } else { org_name.to_string() })
}

fn display_tag(org_name: &str) -> String {
    if org_name.is_empty() {
        "personal".into()
    } else {
        org_name.into()
    }
}

pub fn validate_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    let local_ok = !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let Some((host, tld)) = domain.rsplit_once('.') else { return false };
    let host_ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    local_ok && host_ok && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

pub fn normalize_alias(name: &str) -> R<String> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return Err(cserr!("ValidationError", "alias cannot be empty"));
    }
    if n.chars().all(|c| c.is_ascii_digit()) {
        return Err(cserr!("ValidationError", "alias '{name}' cannot be purely numeric (reserved for slot numbers)"));
    }
    if n.starts_with('-') {
        return Err(cserr!("ValidationError", "alias '{name}' cannot start with '-' (would be read as a command flag)"));
    }
    if !n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c)) {
        return Err(cserr!("ValidationError", "alias '{name}' may only contain letters, digits, '-', '_', and '.'"));
    }
    Ok(n)
}

fn stamp(data: &mut Data) {
    data.insert("lastUpdated".into(), json!(oauth::utc_timestamp_now()));
}

fn acct_mut<'a>(data: &'a mut Data, num: &str) -> Option<&'a mut Map<String, Value>> {
    data.get_mut("accounts")?.get_mut(num)?.as_object_mut()
}

impl Switcher {
    // ---- list / status ----------------------------------------------------------

    fn duplicate_warnings(&self, infos: &[Info]) -> Vec<String> {
        let data = self.seq_or_empty();
        let mut by_fp: HashMap<String, String> = HashMap::new();
        let mut by_id: HashMap<(String, String), String> = HashMap::new();
        let mut out = vec![];
        for i in infos {
            let n = i.key();
            if let Some(f) = (!i.creds.is_empty()).then(|| fp(&i.creds)) {
                if let Some(other) = by_fp.get(&f) {
                    out.push(format!("Account-{other} and Account-{n} hold the same credential ({}) — one slot's backup was overwritten. Sign the missing account in again: cswap login N", i.email));
                } else {
                    by_fp.insert(f, n.clone());
                }
            }
            let uuid = acct_str(&data, &n, "uuid").trim().to_string();
            if !uuid.is_empty() {
                let key = (uuid, i.org_uuid.clone());
                match by_id.get(&key) {
                    Some(other) if *other != n => out.push(format!("Account-{other} and Account-{n} both authenticate as {} — remove or re-login one of them.", i.email)),
                    Some(_) => {}
                    None => {
                        by_id.insert(key, n.clone());
                    }
                }
            }
        }
        out
    }

    fn lockstep_warnings(&self, infos: &[Info], entries: &HashMap<String, UsageEntry>) -> Vec<String> {
        let mut rows: Vec<(String, f64, f64, f64, f64)> = vec![];
        let mut out = vec![];
        for i in infos {
            let Some(e) = entries.get(&i.key()) else { continue };
            let Decision::Usage(u) = e.decision() else { continue };
            let (Some(h5), Some(d7)) = (u.get("five_hour").and_then(Value::as_object), u.get("seven_day").and_then(Value::as_object)) else { continue };
            let (Some(a), Some(b), Some(c), Some(d)) = (oauth::num(h5.get("pct")), oauth::num(d7.get("pct")), oauth::parse_reset_ts(h5.get("resets_at")), oauth::parse_reset_ts(d7.get("resets_at"))) else { continue };
            rows.push((i.key(), a, c, b, d));
        }
        for (idx, (n, h5p, h5t, d7p, d7t)) in rows.iter().enumerate() {
            if let Some((other, ..)) = rows[..idx].iter().find(|(_, oh5p, oh5t, od7p, od7t)| h5p == oh5p && d7p == od7p && (h5t - oh5t).abs() <= 5.0 && (d7t - od7t).abs() <= 5.0) {
                out.push(format!("Account-{other} and Account-{n} report identical usage and matching reset times — they may be the same account. If it persists, sign the missing account in again: cswap login N"));
            }
        }
        out
    }

    /// One collect pass: usage (fetching what is due) and plans, in parallel.
    pub fn snapshot(&self, fetch: Option<&HashSet<String>>) -> R<(Vec<Info>, HashMap<String, UsageEntry>, HashMap<String, Map<String, Value>>)> {
        let infos = self.build_accounts_info()?;
        let no_fetch = fetch.map(|f| f.is_empty()).unwrap_or(false);
        let (entries, plans) = std::thread::scope(|s| {
            let plans = s.spawn(|| if no_fetch { self.stored_plans(&infos) } else { self.collect_plans(&infos) });
            let entries = self.collect_usage_entries(&infos, fetch, false);
            (entries, plans.join().unwrap_or_default())
        });
        // Logins refreshed by this pass can now answer the profile endpoint:
        // a second, usually network-free pass picks up their plans too.
        let plans = if no_fetch { plans } else { self.collect_plans(&infos) };
        Ok((infos, entries, plans))
    }

    pub fn list_payload(&self, infos: &[Info], entries: &HashMap<String, UsageEntry>, plans: &HashMap<String, Map<String, Value>>) -> Value {
        let data = self.seq_or_empty();
        let now = oauth::now_s();
        let mut active: Option<i64> = None;
        let mut rows = vec![];
        for i in infos {
            if i.active {
                active = Some(i.num);
            }
            let n = i.key();
            rows.push(J::account_row(J::RowInput {
                number: i.num,
                email: &i.email,
                org_name: &i.org_name,
                org_uuid: &i.org_uuid,
                active: i.active,
                entry: &entries[&n],
                now,
                alias: &i.alias,
                disabled: Switcher::disabled(&data, &n),
                threshold: Switcher::threshold_of(&data, &n),
                login_expires_at: oauth::login_expires_at_iso(&i.creds),
                plan: plans.get(&n),
            }));
        }
        let mut payload = Map::new();
        payload.insert("schemaVersion".into(), json!(J::SCHEMA_VERSION));
        payload.insert("activeAccountNumber".into(), json!(active));
        payload.insert("accounts".into(), Value::Array(rows));
        let dups = self.duplicate_warnings(infos);
        if !dups.is_empty() {
            payload.insert("duplicateAccountWarnings".into(), json!(dups));
        }
        let lock = self.lockstep_warnings(infos, entries);
        if !lock.is_empty() {
            payload.insert("lockstepUsageWarnings".into(), json!(lock));
        }
        let unclaimed = self.store.list_unclaimed();
        if !unclaimed.is_empty() {
            payload.insert("unclaimedCredentials".into(), json!(unclaimed));
        }
        let groups: Vec<Value> = procs::instance_groups()
            .into_iter()
            .map(|(label, cwd, s, ide)| json!({"label": label, "cwd": cwd, "sessions": s, "ide": ide > 0}))
            .collect();
        payload.insert("runningInstances".into(), Value::Array(groups));
        Value::Object(payload)
    }

    pub fn list_accounts(&self, token_status: bool, json_out: bool, fetch: Option<&HashSet<String>>) -> R<Option<Value>> {
        if !self.sequence_file.exists() {
            if json_out {
                return Ok(Some(json!({"schemaVersion": J::SCHEMA_VERSION, "activeAccountNumber": null, "accounts": []})));
            }
            println!("{}", dim("No accounts are managed yet."));
            self.first_run_setup()?;
            return Ok(None);
        }
        let (infos, entries, plans) = self.snapshot(fetch)?;
        if json_out {
            return Ok(Some(self.list_payload(&infos, &entries, &plans)));
        }
        let data = self.seq_or_empty();
        let tag_mode = settings::get(&self.backup_dir, "ui.orgTag").as_str().unwrap_or("auto").to_string();
        let emails: Vec<String> = infos.iter().map(|i| i.email.clone()).collect();
        let pi = settings::poll_inputs(&self.backup_dir);
        let (mut labels, mut tails) = (vec![], vec![]);
        for i in &infos {
            let (l, t) = V::row_widths(&entries[&i.key()], oauth::login_expires_at_epoch(&i.creds));
            labels.extend(l);
            tails.extend(t);
        }
        let layout = V::make_layout(5, Some(pi.threshold), pi.weekly_threshold, &labels, &tails);
        println!("{}", bold("Accounts:"));
        for (idx, i) in infos.iter().enumerate() {
            let n = i.key();
            println!(
                "{}",
                V::header(V::Header {
                    num: i.num,
                    email: &i.email,
                    alias: &i.alias,
                    tag: tag_text(&tag_mode, &emails, &i.email, &i.org_name),
                    active: i.active,
                    disabled: Switcher::disabled(&data, &n),
                    plan: plans.get(&n),
                })
            );
            for line in V::entry_lines(&entries[&n], oauth::login_expires_at_epoch(&i.creds), i.num, layout.as_ref()) {
                println!("     {line}");
            }
            if token_status {
                for line in self.token_status_lines(i) {
                    println!("     {} {}", dim("•"), muted(&line));
                }
            }
            if idx + 1 < infos.len() {
                println!();
            }
        }
        let dups = self.duplicate_warnings(&infos);
        let locks = self.lockstep_warnings(&infos, &entries);
        if !dups.is_empty() || !locks.is_empty() {
            println!();
            for m in dups.iter().chain(locks.iter()) {
                warning(m);
            }
        }
        let groups = procs::instance_groups();
        if !groups.is_empty() {
            println!();
            println!("{}", bold("Running instances:"));
            for line in V::instance_lines(&groups) {
                println!("{line}");
            }
        }
        Ok(None)
    }

    fn token_status_lines(&self, i: &Info) -> Vec<String> {
        if looks_like_api_key(&i.creds) {
            return vec![];
        }
        let label = |source: &str, c: &str| oauth::build_token_status(c).map(|s| format!("{source}: {}", s.strip_prefix("oauth: ").unwrap_or(&s)));
        if i.active {
            return label("active profile", &i.creds).into_iter().collect();
        }
        label("stored backup", &i.creds).into_iter().collect()
    }

    fn first_run_setup(&self) -> R<()> {
        let Some((email, _)) = self.current_identity() else {
            println!("{}", dim("No active Claude account found. Please log in first."));
            return Ok(());
        };
        let answer = prompt(&format!("No managed accounts found. Add current account ({email}) to managed list? [Y/n] ")).unwrap_or_default();
        if answer.eq_ignore_ascii_case("n") {
            println!("{}", dim("Setup cancelled. You can run 'cswap add' later."));
            return Ok(());
        }
        self.add_account(None, false, None)
    }

    pub fn status(&self, json_out: bool) -> R<Option<Value>> {
        let Some(identity) = self.current_identity() else {
            if json_out {
                return Ok(Some(json!({"schemaVersion": J::SCHEMA_VERSION, "active": null})));
            }
            println!("{} {}", bold("Status:"), dim("No active Claude account"));
            return Ok(None);
        };
        let data = self.seq()?;
        let Some(data) = data.filter(|d| !d.is_empty()) else {
            if json_out {
                return Ok(Some(json!({"schemaVersion": J::SCHEMA_VERSION, "active": {"email": identity.0, "managed": false}})));
            }
            println!("{} {} {}", bold("Status:"), identity.0, dim("(not managed)"));
            return Ok(None);
        };
        let (slot, live) = self.active_slot(&data, &identity);
        let Some(n) = slot else {
            if json_out {
                return Ok(Some(json!({"schemaVersion": J::SCHEMA_VERSION, "active": {"email": identity.0, "managed": false}})));
            }
            if Switcher::find_account_slot(&data, &identity.0, &identity.1).is_some() {
                println!("{} {} {}", bold("Status:"), dim("the live login is not a managed account"), muted(&format!("(.claude.json names {})", identity.0)));
            } else {
                println!("{} {} {}", bold("Status:"), identity.0, dim("(not managed)"));
            }
            return Ok(None);
        };
        let email = acct_str(&data, &n, "email");
        let org_name = acct_str(&data, &n, "organizationName");
        let org_uuid = acct_str(&data, &n, "organizationUuid");
        let alias = acct_str(&data, &n, "alias");
        let live = live.unwrap_or_else(creds::read_active);
        let info = Info {
            num: n.parse().unwrap_or(0),
            email: email.clone(),
            org_name: String::new(),
            org_uuid: org_uuid.clone(),
            active: true,
            creds: live.clone().unwrap_or_default(),
            alias: String::new(),
            active_unreadable: live.is_none(),
        };
        let entry = self.collect_usage_entries(std::slice::from_ref(&info), None, false).remove(&n).unwrap_or_default();
        let total = accounts(&data).len();
        if json_out {
            let decision = entry.decision();
            let (status, usage) = J::usage_fields(&decision, entry.fetched_at);
            let mut active = json!({"number": info.num, "email": email, "organizationName": org_name, "organizationUuid": org_uuid, "isOrganization": !org_uuid.is_empty(), "managed": true, "usageStatus": status, "usage": usage});
            let am = active.as_object_mut().unwrap();
            if !alias.is_empty() {
                am.insert("alias".into(), json!(alias));
            }
            if let Some(f) = entry.fetched_at {
                let key = if am["usage"].is_null() { "lastGoodFetchedAt" } else { "usageFetchedAt" };
                am.insert(key.into(), json!(oauth::iso_z_seconds(f)));
                if am["usage"].is_null() {
                    if let Some(lg) = &entry.last_good {
                        am.insert("lastGoodUsage".into(), J::usage_to_json(lg, entry.fetched_at));
                    }
                } else if let Some(a) = entry.age_s {
                    am.insert("usageAgeSeconds".into(), json!((a * 10.0).round() / 10.0));
                }
            }
            return Ok(Some(json!({"schemaVersion": J::SCHEMA_VERSION, "active": active, "totalManagedAccounts": total})));
        }
        let emails: Vec<String> = accounts(&data).values().filter_map(|a| a.get("email").and_then(Value::as_str).map(str::to_string)).collect();
        let tag_mode = settings::get(&self.backup_dir, "ui.orgTag").as_str().unwrap_or("auto").to_string();
        let tag = tag_text(&tag_mode, &emails, &email, &org_name).map(|t| format!(" {}", muted(&format!("[{t}]")))).unwrap_or_default();
        println!("{} {} ({email}{tag})", bold("Status:"), accent(&format!("Account-{n}")));
        println!("  {}", dim(&format!("Total managed accounts: {total}")));
        let login = oauth::login_expires_at_epoch(&info.creds);
        let (l, t) = V::row_widths(&entry, login);
        let pi = settings::poll_inputs(&self.backup_dir);
        let layout = V::make_layout(2, Some(pi.threshold), pi.weekly_threshold, &l, &t);
        for line in V::entry_lines(&entry, login, info.num, layout.as_ref()) {
            println!("  {line}");
        }
        Ok(None)
    }

    // ---- switching ------------------------------------------------------------------

    fn usage_by_account(&self) -> R<HashMap<String, Decision>> {
        let infos = self.build_accounts_info()?;
        Ok(self.collect_usage_entries(&infos, None, false).into_iter().map(|(n, e)| (n, e.decision())).collect())
    }

    fn select_best(&self, current: Option<&str>, models: &[String], usage: &HashMap<String, Decision>) -> (Option<String>, &'static str) {
        let data = self.seq_or_empty();
        let others: Vec<String> = sequence(&data)
            .iter()
            .map(|n| n.to_string())
            .filter(|n| Some(n.as_str()) != current && self.account_is_switchable(&data, n) && !Switcher::disabled(&data, n))
            .collect();
        if others.is_empty() {
            return (None, "none");
        }
        let headroom = |n: &str| oauth::account_headroom(usage.get(n).and_then(Decision::usage), models);
        let Some(cur) = current.and_then(headroom) else { return (None, "current-unavailable") };
        let scored: Vec<(Option<f64>, String)> = others.iter().map(|n| (headroom(n), n.clone())).collect();
        let known: Vec<(f64, String)> = scored.iter().filter_map(|(h, n)| h.map(|h| (h, n.clone()))).collect();
        if known.is_empty() {
            return (None, "no-comparison");
        }
        let (best_h, best_n) = known.iter().fold((f64::MIN, String::new()), |acc, (h, n)| if *h > acc.0 { (*h, n.clone()) } else { acc });
        if best_h > cur {
            return (Some(best_n), "");
        }
        if scored.iter().any(|(h, _)| h.is_none()) {
            return (None, "incomplete-comparison");
        }
        if cur <= 0.0 {
            return (None, "exhausted");
        }
        (None, "stay")
    }

    fn noop(strategy: &str, reason: &str, message: String, from: Value, to: Value, warnings: Vec<String>) -> Value {
        json!({"schemaVersion": J::SCHEMA_VERSION, "switched": false, "from": from, "to": to, "strategy": strategy, "reason": reason, "message": message, "warnings": warnings})
    }

    fn switch_result(op: SwitchOp, strategy: &str, mut warnings: Vec<String>) -> Value {
        let switched = op.from != op.to;
        let n = op.to["number"].clone();
        let e = op.to["email"].as_str().unwrap_or("").to_string();
        let (reason, message) = if switched { ("switched", format!("Switched to Account-{n} ({e})")) } else { ("already-active", format!("Already on Account-{n} ({e})")) };
        warnings.extend(op.warnings);
        json!({"schemaVersion": J::SCHEMA_VERSION, "switched": switched, "from": op.from, "to": op.to, "strategy": strategy, "reason": reason, "message": message, "warnings": warnings})
    }

    pub fn switch(&self, strategy: Option<&str>, json_out: bool, models: Vec<String>) -> R<Option<Value>> {
        let label = match strategy {
            Some(s @ ("best" | "next-available")) => s,
            _ => "rotation",
        };
        let models = if label == "rotation" { vec![] } else { models };
        let mut warnings: Vec<String> = vec![];
        if !models.is_empty() && !json_out {
            println!("{}", dim(&format!("Using configured model limits: {}", models.join(", "))));
        }
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let identity = self.current_identity();
        let data = self.seq()?.unwrap_or_default();
        let seq = sequence(&data);
        let Some(identity) = identity else {
            let preferred = data.get("activeAccountNumber").and_then(Value::as_i64).or_else(|| seq.first().copied()).ok_or_else(|| cserr!("ConfigError", "No accounts are managed yet"))?;
            let mut target = preferred.to_string();
            if Switcher::disabled(&data, &target) || !self.account_is_switchable(&data, &target) {
                let reason = if Switcher::disabled(&data, &target) { "(disabled)" } else { "(no stored credentials/config)" };
                if json_out {
                    warnings.push(format!("Skipped Account-{target} {reason}"));
                } else {
                    println!("{} Account-{target} {reason}", accent("Skipping"));
                }
                target = seq
                    .iter()
                    .map(|n| n.to_string())
                    .find(|n| *n != target && !Switcher::disabled(&data, n) && self.account_is_switchable(&data, n))
                    .ok_or_else(|| cserr!("ConfigError", "No managed accounts are available to activate. Re-add a slot with: cswap add --slot <number>"))?;
            }
            let op = self.perform_switch(&target, !json_out, false, None)?;
            return Ok(json_out.then(|| Self::switch_result(op, label, warnings)));
        };
        if Switcher::find_account_slot(&data, &identity.0, &identity.1).is_none() {
            if json_out {
                let r = account_ref(None, &identity.0);
                return Ok(Some(Self::noop(label, "unmanaged-account", "Active account is not managed; run cswap add".into(), r.clone(), r, vec![])));
            }
            println!("{} Active account '{}' was not managed.", accent("Notice:"), identity.0);
            self.add_account(None, false, None)?;
            println!("{}", dim("Please run the switch command again to switch to the next account."));
            return Ok(None);
        }
        let mut current = self.active_slot(&data, &identity).0;
        if current.is_none() {
            current = data.get("activeAccountNumber").and_then(Value::as_i64).map(|n| n.to_string());
        }
        let current_email = current.as_deref().map(|c| acct_str(&data, c, "email")).filter(|e| !e.is_empty()).unwrap_or(identity.0.clone());
        let current_ref = account_ref(current.as_deref().and_then(|c| c.parse().ok()), &current_email);
        if seq.len() < 2 {
            let msg = "Only one account is managed. Add more accounts to switch between.";
            if json_out {
                return Ok(Some(Self::noop(label, "only-one-account", msg.into(), current_ref.clone(), current_ref, vec![])));
            }
            println!("{}", dim(msg));
            return Ok(None);
        }
        let cur = current.clone().unwrap_or_default();
        if strategy == Some("best") {
            let usage = self.usage_by_account()?;
            let (target, note) = self.select_best(current.as_deref(), &models, &usage);
            if let Some(t) = target {
                let op = self.perform_switch(&t, !json_out, false, None)?;
                return Ok(json_out.then(|| Self::switch_result(op, label, warnings)));
            }
            let (reason, msg) = match note {
                "current-unavailable" => ("usage-unavailable", format!("Current account usage is unavailable — staying on Account-{cur}.")),
                "no-comparison" => ("usage-unavailable", format!("No other account has usage data to compare — staying on Account-{cur}.")),
                "incomplete-comparison" => ("usage-unavailable", format!("No account with known usage has more remaining quota; some usage is unavailable — staying on Account-{cur}.")),
                "stay" => ("already-best", format!("Already on the account with the most remaining quota (Account-{cur}).")),
                "exhausted" => ("candidates-exhausted", format!("All accounts are at their {} — staying on Account-{cur}.", if models.is_empty() { "5h/7d limit" } else { "usage limits" })),
                _ => ("no-valid-target", "No other accounts have valid stored credentials/config.".to_string()),
            };
            if json_out {
                return Ok(Some(Self::noop(label, reason, msg, current_ref.clone(), current_ref, warnings)));
            }
            if note == "exhausted" {
                warning(&msg);
            } else {
                println!("{}", dim(&msg));
            }
            return Ok(None);
        }
        let current_index = current.as_deref().and_then(|c| c.parse::<i64>().ok()).and_then(|c| seq.iter().position(|n| *n == c)).unwrap_or(0);
        let usage = if strategy == Some("next-available") { self.usage_by_account()? } else { HashMap::new() };
        let mut next: Option<String> = None;
        let mut skipped_exhausted = false;
        for offset in 1..seq.len() {
            let cand = seq[(current_index + offset) % seq.len()].to_string();
            if Switcher::disabled(&data, &cand) {
                if json_out {
                    warnings.push(format!("Skipped Account-{cand} (disabled)"));
                } else {
                    println!("{} Account-{cand} (disabled)", accent("Skipping"));
                }
                continue;
            }
            if !self.account_is_switchable(&data, &cand) {
                if json_out {
                    warnings.push(format!("Skipped Account-{cand} (no stored credentials/config)"));
                } else {
                    println!("{} Account-{cand} (no stored credentials/config, re-add with cswap add --slot {cand})", accent("Skipping"));
                }
                continue;
            }
            if strategy == Some("next-available") {
                let u = usage.get(&cand).and_then(Decision::usage);
                if oauth::account_headroom(u, &models).map(|h| h <= 0.0).unwrap_or(false) {
                    skipped_exhausted = true;
                    let at: Vec<String> = oauth::relevant_windows(u, &models).into_iter().filter(|w| w.1 >= 100.0).map(|w| w.0).collect();
                    let lbl = if models.is_empty() || at.is_empty() { "5h/7d".to_string() } else { at.join("/") };
                    if json_out {
                        warnings.push(format!("Skipped Account-{cand} (at {lbl} limit)"));
                    } else {
                        println!("{} Account-{cand} (at {lbl} limit)", accent("Skipping"));
                    }
                    continue;
                }
            }
            next = Some(cand);
            break;
        }
        let Some(next) = next else {
            let (reason, msg) = if skipped_exhausted {
                ("candidates-exhausted", format!("All other accounts are at their {} — staying on Account-{cur}.", if models.is_empty() { "5h/7d limit" } else { "usage limits" }))
            } else {
                ("no-valid-target", "No other accounts have valid stored credentials/config.".to_string())
            };
            if json_out {
                return Ok(Some(Self::noop(label, reason, msg, current_ref.clone(), current_ref, warnings)));
            }
            if skipped_exhausted {
                warning(&msg);
            } else {
                println!("{}", dim(&format!("{msg}\nRe-add a skipped slot with: cswap add --slot <number>")));
            }
            return Ok(None);
        };
        let mut provenance = None;
        if Some(&next) == current.as_ref() {
            let (action, prov) = self.self_switch_action(&next, &current_email);
            if action != "reconcile" {
                if json_out {
                    return Ok(Some(Self::noop(label, "already-active", format!("Already on Account-{next} ({current_email})"), current_ref.clone(), current_ref, warnings)));
                }
                println!("{} Account-{next} ({current_email})", accent("Already on"));
                return Ok(None);
            }
            provenance = prov;
        }
        let op = self.perform_switch(&next, !json_out, false, provenance)?;
        Ok(json_out.then(|| Self::switch_result(op, label, warnings)))
    }

    pub fn switch_to(&self, identifier: &str, json_out: bool, force: bool) -> R<Option<Value>> {
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let data = self.seq()?.unwrap_or_default();
        let mut identifier = identifier.to_string();
        if !identifier.chars().all(|c| c.is_ascii_digit()) {
            let is_alias = Switcher::find_by_alias(&data, &identifier).is_some();
            if !is_alias && !validate_email(&identifier) {
                return Err(cserr!("ValidationError", "Invalid account identifier: {identifier}"));
            }
            if !json_out && !is_alias {
                let matches: Vec<String> = accounts(&data).iter().filter(|(_, a)| a.get("email").and_then(Value::as_str) == Some(identifier.as_str())).map(|(n, _)| n.clone()).collect();
                if matches.len() > 1 {
                    println!("Multiple accounts found for '{identifier}':");
                    for n in &matches {
                        println!("  {n}: {identifier} {}", muted(&format!("[{}]", display_tag(&acct_str(&data, n, "organizationName")))));
                    }
                    let choice = prompt("Enter account number to switch to: ").unwrap_or_default();
                    if !matches.contains(&choice) {
                        println!("{}", dim("Cancelled"));
                        return Ok(None);
                    }
                    identifier = choice;
                }
            }
        }
        let target = Switcher::resolve_identifier(&data, &identifier)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {identifier}"))?;
        if !accounts(&data).contains_key(&target) {
            return Err(cserr!("AccountNotFoundError", "Account-{target} does not exist"));
        }
        let mut provenance = None;
        if !force {
            if let Some(identity) = self.current_identity() {
                let cur = self.active_slot(&data, &identity).0;
                if cur.as_deref() == Some(target.as_str()) {
                    let email = acct_str(&data, &target, "email");
                    let (action, prov) = self.self_switch_action(&target, &email);
                    if action != "reconcile" {
                        if json_out {
                            let r = account_ref(target.parse().ok(), &email);
                            return Ok(Some(Self::noop("direct", "already-active", format!("Already on Account-{target} ({email})"), r.clone(), r, vec![])));
                        }
                        println!("{} Account-{target} ({email})", accent("Already on"));
                        println!("{}", dim(&format!("To rewrite the live login from the stored backup (e.g. after an import), run: cswap switch {target} --force")));
                        return Ok(None);
                    }
                    provenance = prov;
                }
            }
        }
        let op = self.perform_switch(&target, !json_out, force, provenance)?;
        if !json_out {
            return Ok(None);
        }
        let mut result = Self::switch_result(op, "direct", vec![]);
        if force && result["switched"] == json!(false) {
            let to = result["to"].clone();
            result["reason"] = json!("activated");
            result["message"] = json!(format!("Activated Account-{} ({}) from stored backup", to["number"], to["email"].as_str().unwrap_or("")));
        }
        Ok(Some(result))
    }

    fn live_matches_slot_backup(&self, slot: &str, email: &str) -> bool {
        let Some(live) = creds::read_active().filter(|l| !l.is_empty()) else { return true };
        let backup = self.store.read(slot, email);
        !backup.is_empty() && (live == backup || fp(&live) == fp(&backup))
    }

    fn self_switch_action(&self, slot: &str, email: &str) -> (&'static str, Option<Provenance>) {
        if self.live_matches_slot_backup(slot, email) {
            return ("noop", None);
        }
        let p = self.prefetch_live_identity();
        if p.resolved.is_none() {
            log::info(format!("Live credential diverges from Account-{slot}'s stored backup and ownership could not be verified; self-switch left everything untouched (pre-fix no-op)."));
            return ("noop-diverged", None);
        }
        ("reconcile", Some(p))
    }

    fn prefetch_live_identity(&self) -> Provenance {
        let mut p = Provenance::default();
        let Some(live) = creds::read_active() else { return p };
        p.live = Some(live.clone());
        if live.is_empty() {
            return p;
        }
        let Some(identity) = self.current_identity() else { return p };
        let data = self.seq_or_empty();
        let Some(slot) = Switcher::find_account_slot(&data, &identity.0, &identity.1) else { return p };
        let backup = self.store.read(&slot, &identity.0);
        if backup == live || fp(&backup) == fp(&live) {
            return p;
        }
        if let Some(token) = oauth::extract_access_token(&live) {
            p.resolved = oauth::fetch_oauth_profile(&token);
        }
        p
    }

    fn foreign_verdict(&self, slot: &str, original: &str, data: &Data) -> (&'static str, Option<String>) {
        let backup = self.store.read(slot, &acct_str(data, slot, "email"));
        if !backup.is_empty() && (backup == original || fp(&backup) == fp(original)) {
            ("foreign-synced", Some(slot.into()))
        } else {
            ("foreign", Some(slot.into()))
        }
    }

    fn verdict_without_identity(&self, current: &str, original: &str, data: &Data) -> (&'static str, Option<String>) {
        let f = fp(original);
        for (n, a) in accounts(data) {
            if n == current {
                continue;
            }
            let backup = self.store.read(&n, a.get("email").and_then(Value::as_str).unwrap_or(""));
            if !backup.is_empty() && (backup == original || fp(&backup) == f) {
                return ("foreign-synced", Some(n));
            }
        }
        ("unresolved", None)
    }

    fn verdict_without_lookup(&self, current: &str, email: &str, original: &str, data: &Data) -> (&'static str, Option<String>) {
        let ids = oauth::login_account_ids(original);
        let owner = ids.as_ref().and_then(|(a, o)| {
            let accts = accounts(data);
            let fits: Vec<String> = accts
                .iter()
                .filter(|(_, acc)| {
                    let own = acc.get("uuid").and_then(Value::as_str).unwrap_or("").trim().to_string();
                    let own_org = acc.get("organizationUuid").and_then(Value::as_str).unwrap_or("");
                    !own.is_empty() && own == *a && (o.is_empty() || own_org.is_empty() || o == own_org)
                })
                .map(|(n, _)| n.clone())
                .collect();
            (fits.len() == 1).then(|| fits[0].clone())
        });
        if let Some(o) = &owner {
            if o != current {
                return self.foreign_verdict(o, original, data);
            }
        }
        if self.verdict(current, email, original) == Some(false) {
            return ("known-foreign", None);
        }
        if owner.is_some() {
            return ("own-rotated", None);
        }
        let (kind, slot) = self.verdict_without_identity(current, original, data);
        if kind == "unresolved" {
            if let Some((a, _)) = &ids {
                let own = acct_str(data, current, "uuid").trim().to_string();
                if !own.is_empty() && own != *a {
                    return ("alien", None);
                }
            }
        }
        (kind, slot)
    }

    fn attribute_live_credential(&self, current: &str, email: &str, original: &str, p: &Provenance, data: &Data) -> (&'static str, Option<String>) {
        let backup = self.store.read(current, email);
        if !backup.is_empty() && backup == original {
            return ("own-bytes", None);
        }
        if !backup.is_empty() && fp(&backup) == fp(original) {
            return ("own-family", None);
        }
        let live_oauth = oauth::extract_oauth_data(original);
        if let Some(lo) = &live_oauth {
            let has = |k: &str| lo.get(k).and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
            if !has("accessToken") && !has("refreshToken") {
                return ("wiped", None);
            }
        }
        if live_oauth.is_none() && !backup.is_empty() && oauth::extract_oauth_data(&backup).is_some() {
            return ("oauth-absent", None);
        }
        let Some(resolved) = p.resolved.as_ref().filter(|_| p.live.as_deref() == Some(original)) else {
            return self.verdict_without_lookup(current, email, original, data);
        };
        let r_email = resolved.get("email").and_then(Value::as_str).unwrap_or("").to_string();
        let r_org_raw = resolved.get("organizationUuid").and_then(Value::as_str);
        let r_org = r_org_raw.unwrap_or("").to_string();
        let r_uuid = resolved.get("uuid").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let own_uuid = acct_str(data, current, "uuid").trim().to_string();
        let own_org = acct_str(data, current, "organizationUuid");
        if !r_uuid.is_empty() && !own_uuid.is_empty() && r_uuid == own_uuid && (r_org.is_empty() || own_org.is_empty() || r_org == own_org) {
            return ("own-rotated", None);
        }
        let mut slot = if r_email.is_empty() { None } else { Switcher::find_account_slot(data, &r_email, &r_org) };
        if let Some(s) = &slot {
            let stored = acct_str(data, s, "uuid").trim().to_string();
            if !r_uuid.is_empty() && !stored.is_empty() && stored != r_uuid {
                slot = None;
            }
        }
        if slot.is_none() && !r_uuid.is_empty() {
            slot = accounts(data).iter().find_map(|(n, a)| {
                (a.get("uuid").and_then(Value::as_str) == Some(r_uuid.as_str()) && a.get("organizationUuid").and_then(Value::as_str).unwrap_or("") == r_org).then(|| n.clone())
            });
        }
        if slot.as_deref() == Some(current) {
            return ("own-rotated", None);
        }
        let Some(slot) = slot else {
            if !r_email.is_empty() && r_org_raw.is_some() {
                return ("alien", None);
            }
            return self.verdict_without_identity(current, original, data);
        };
        let stored = acct_str(data, &slot, "uuid").trim().to_string();
        if r_uuid.is_empty() || stored != r_uuid {
            return ("alien", None);
        }
        self.foreign_verdict(&slot, original, data)
    }

    fn stash_live_credential(&self, original: &str, reason: &str, current: &str, resolved: Option<&Map<String, Value>>) -> R<String> {
        let mtime = fs::metadata(paths::credentials_path())
            .and_then(|m| m.modified())
            .ok()
            .map(|t| chrono::DateTime::<chrono::Utc>::from(t).format("%Y-%m-%dT%H:%M:%SZ").to_string());
        let live_oa = creds::read_global_config().and_then(|c| c.get("oauthAccount").cloned());
        let mut ctx = Map::new();
        ctx.insert("reason".into(), json!(reason));
        ctx.insert("configSlot".into(), json!(current));
        ctx.insert("fingerprint".into(), json!(fp(original)));
        ctx.insert("liveOauthAccount".into(), live_oa.unwrap_or(Value::Null));
        ctx.insert("resolvedIdentity".into(), resolved.map(|r| Value::Object(r.clone())).unwrap_or(Value::Null));
        ctx.insert("credentialsMtime".into(), json!(mtime));
        let id = self.store.write_unclaimed(original, ctx).map_err(|e| cserr!("CredentialWriteError", "{e}"))?;
        log::warn(format!(
            "Live credential does not belong to Account-{current} ({reason}): stashed as {id} (credentials mtime {}). Something outside cswap rewrote the live login after the last switch.",
            mtime.unwrap_or("unknown".into())
        ));
        Ok(id)
    }

    fn rescue_foreign_successor(&self, slot: &str, data: &Data, original: &str) -> bool {
        if !oauth::has_token_pair(original) {
            return false;
        }
        let email = acct_str(data, slot, "email");
        let (backup, unreadable) = self.store.read_ex(slot, &email);
        if unreadable {
            return false;
        }
        let stored = oauth::extract_oauth_data(&backup).unwrap_or_default();
        let stored_exp = stored.get("expiresAt");
        let has_tokens = stored.get("accessToken").is_some() || stored.get("refreshToken").is_some();
        if has_tokens && oauth::num(stored_exp).is_none() {
            return false;
        }
        let live_exp = oauth::extract_oauth_data(original).and_then(|o| oauth::num(o.get("expiresAt"))).unwrap_or(0.0);
        if live_exp <= oauth::num(stored_exp).unwrap_or(0.0) {
            return false;
        }
        match self.write_account_credentials(slot, &email, original) {
            Ok(()) => {
                log::info(format!("Resynced account {slot}'s backup to its newer live credential (found under another account's config label; the safety copy is kept)."));
                true
            }
            Err(_) => false,
        }
    }

    fn read_target_credentials(&self, num: &str, email: &str) -> R<String> {
        let (c, unreadable) = self.store.read_ex(num, email);
        if !c.is_empty() {
            return Ok(c);
        }
        if unreadable {
            return Err(cserr!("SwitchError", "Account-{num}'s backup could not be read. Fix the file permissions and retry; do not re-add."));
        }
        Err(cserr!("SwitchError", "Account-{num} has no stored credentials. Re-add with: cswap add --slot {num}"))
    }

    fn write_live_config(&self, target_config: &Map<String, Value>, oauth_section: &Value, emit: bool, warnings: &mut Vec<String>) -> R<()> {
        let path = paths::global_config_path();
        match creds::read_global_config() {
            Some(mut current) => {
                current.insert("oauthAccount".into(), oauth_section.clone());
                fsutil::write_json(&path, &Value::Object(current)).map_err(|e| cserr!("ConfigError", "{e}"))
            }
            None => {
                if path.exists() {
                    let salvage = path.with_file_name(format!("{}.unreadable-{}", path.file_name().unwrap().to_string_lossy(), oauth::now_s() as i64));
                    let bytes = fs::read(&path).map_err(|e| cserr!("SwitchError", "{} could not be parsed and the salvage copy failed ({e})", path.display()))?;
                    fsutil::atomic_write(&salvage, &bytes).map_err(|e| cserr!("SwitchError", "salvage copy failed ({e}); aborting rather than destroying it"))?;
                    let msg = format!("{} could not be parsed — a copy was kept at {}", path.file_name().unwrap().to_string_lossy(), salvage.display());
                    if emit {
                        warning(&msg);
                    } else {
                        warnings.push(msg);
                    }
                }
                fsutil::write_json(&path, &Value::Object(target_config.clone())).map_err(|e| cserr!("ConfigError", "{e}"))
            }
        }
    }

    pub fn perform_switch(&self, target: &str, emit: bool, force: bool, provenance: Option<Provenance>) -> R<SwitchOp> {
        let mut warnings: Vec<String> = vec![];
        let provenance = provenance.unwrap_or_else(|| if force { Provenance::default() } else { self.prefetch_live_identity() });
        let mut activated = false;
        let (op, target_email, org) = {
            let _g = FileLock::acquire(&self.lock_file)?;
            let _c = claude_credentials_lock()?;
            let _cfg = claude_config_lock()?;
            let mut data = self.seq()?.ok_or_else(|| cserr!("ConfigError", "No accounts are managed yet"))?;
            let target_email = acct_str(&data, target, "email");
            let org = acct_str(&data, target, "organizationUuid");
            let to_ref = account_ref(target.parse().ok(), &target_email);
            let identity = self.current_identity();
            let current = identity.as_ref().and_then(|id| Switcher::find_account_slot(&data, &id.0, &id.1));
            if force || identity.is_none() || current.is_none() {
                activated = true;
                let op = self.activate_stored_login(&mut data, target, identity.as_ref(), current.as_deref(), force, emit, &mut warnings)?;
                (op, target_email, org)
            } else {
                let current = current.unwrap();
                let current_email = identity.as_ref().unwrap().0.clone();
                let mut from_ref = account_ref(current.parse().ok(), &current_email);
                let original = creds::read_active().ok_or_else(|| cserr!("CredentialReadError", "Failed to read current credentials"))?;
                if original.is_empty() {
                    return Err(cserr!("CredentialReadError", "Current account credential is empty; refusing to overwrite its backup"));
                }
                let config_path = paths::global_config_path();
                let original_config = fs::read_to_string(&config_path).map_err(|e| cserr!("ConfigError", "Could not read Claude config: {e}"))?;
                let mut steps: Vec<&str> = vec![];
                let note = |m: String, warnings: &mut Vec<String>| if emit { warning(&m) } else { warnings.push(m) };
                let result = (|| -> R<()> {
                    let (kind, foreign) = {
                        let (k, f) = self.attribute_live_credential(&current, &current_email, &original, &provenance, &data);
                        if matches!(k, "own-family" | "own-rotated" | "unresolved") && Switcher::account_kind(&data, &current) == "api_key" && !looks_like_api_key(&original) {
                            ("api-key-mismatch", None)
                        } else {
                            (k, f)
                        }
                    };
                    if let Some(f) = &foreign {
                        from_ref = account_ref(f.parse().ok(), &acct_str(&data, f, "email"));
                    }
                    let resolved = provenance.resolved.as_ref();
                    match kind {
                        "foreign" | "alien" | "known-foreign" => {
                            self.stash_live_credential(&original, kind, &current, resolved)?;
                            let f = foreign.clone().unwrap_or_default();
                            let msg = if kind == "foreign" && self.rescue_foreign_successor(&f, &data, &original) {
                                format!("Credential ownership mismatch detected. The live credential belongs to Account-{f} and is newer than its stored backup, so Account-{f}'s backup was updated to it (a safety copy is kept). Nothing was written into Account-{current}.")
                            } else if kind == "foreign" {
                                format!("Credential ownership mismatch detected. The live credential was preserved and was not written into Account-{current}. If Account-{f} later cannot authenticate, run: cswap login {f}")
                            } else if kind == "known-foreign" {
                                format!("The live credential was previously identified as another account's. It was preserved and not written into Account-{current}. If the owning account later cannot authenticate, sign it in again with: cswap login")
                            } else {
                                format!("The live login does not match a managed account. It was preserved and not written into Account-{current}. If you need that account, add it with: cswap login")
                            };
                            note(msg, &mut warnings);
                        }
                        "foreign-synced" => note(
                            format!("Credential ownership mismatch detected. The live credential already matches Account-{}'s stored backup, so nothing was written into Account-{current}.", foreign.clone().unwrap_or_default()),
                            &mut warnings,
                        ),
                        "api-key-mismatch" => {
                            if oauth::extract_oauth_data(&original).map(|o| o.contains_key("accessToken") || o.contains_key("refreshToken")).unwrap_or(false) {
                                self.stash_live_credential(&original, kind, &current, resolved)?;
                                note(format!("The live store holds a Claude login instead of Account-{current}'s API key. The stored key was kept and the login was preserved, not written into Account-{current}. If you need that account, add it with: cswap login"), &mut warnings);
                            }
                            self.write_account_config(&current, &current_email, &original_config)?;
                        }
                        "wiped" | "oauth-absent" => {
                            self.write_account_config(&current, &current_email, &original_config)?;
                            let cause = if kind == "wiped" {
                                "The live credential's tokens were wiped (Claude Code clears them when a refresh is rejected)."
                            } else {
                                "The live credential holds no Claude login (an API key, or an emptied credentials store)."
                            };
                            note(format!("{cause} Account-{current}'s stored backup was kept. If the account cannot authenticate after switching back, run: cswap login {current}"), &mut warnings);
                        }
                        "unresolved" => {
                            self.write_account_credentials(&current, &current_email, &original)?;
                            self.write_account_config(&current, &current_email, &original_config)?;
                            log::info(format!("Backed up account {current} (lineage differs from the stored backup and ownership could not be verified — pre-fix backup)"));
                        }
                        "own-bytes" => {
                            self.write_account_config(&current, &current_email, &original_config)?;
                            log::info(format!("Backed up account {current} (config only; credentials unchanged)"));
                        }
                        _ => {
                            self.write_account_credentials(&current, &current_email, &original)?;
                            self.write_account_config(&current, &current_email, &original_config)?;
                            if kind == "own-rotated" {
                                if let Some(u) = resolved.and_then(|r| r.get("uuid")).and_then(Value::as_str) {
                                    if let Some(a) = acct_mut(&mut data, &current) {
                                        if a.get("uuid").and_then(Value::as_str).unwrap_or("").is_empty() {
                                            a.insert("uuid".into(), json!(u));
                                        }
                                    }
                                }
                            }
                            log::info(format!("Backed up account {current}"));
                        }
                    }
                    let target_creds = self.read_target_credentials(target, &target_email)?;
                    let target_config = self.read_account_config(target, &target_email);
                    if target_config.is_empty() {
                        return Err(cserr!("SwitchError", "Account-{target} has no stored config backup. Re-add with: cswap add --slot {target}"));
                    }
                    creds::write_active(&Switcher::prepare_for_activation(&target_creds, Some(&original))).map_err(|e| cserr!("CredentialWriteError", "{e}"))?;
                    steps.push("credentials_written");
                    log::info("Wrote target credentials");
                    let tc: Map<String, Value> = serde_json::from_str(&target_config).map_err(|e| cserr!("SwitchError", "Invalid backup config: {e}"))?;
                    let oauth_section = tc.get("oauthAccount").filter(|v| v.as_object().map(|o| !o.is_empty()).unwrap_or(false)).cloned().ok_or_else(|| cserr!("SwitchError", "Invalid oauthAccount in backup"))?;
                    self.write_live_config(&tc, &oauth_section, emit, &mut warnings)?;
                    steps.push("config_written");
                    log::info("Updated config file");
                    data.insert("activeAccountNumber".into(), json!(target.parse::<i64>().unwrap_or(0)));
                    stamp(&mut data);
                    self.write_seq(&data)?;
                    steps.push("sequence_updated");
                    log::info(format!("Switched from account {current} to {target}"));
                    Ok(())
                })();
                if let Err(e) = result {
                    log::error(format!("Switch failed: {e}, attempting rollback"));
                    if steps.is_empty() {
                        return Err(e);
                    }
                    let mut ok = true;
                    for step in steps.iter().rev() {
                        let r = match *step {
                            "credentials_written" => creds::write_active(&original).map_err(|e| e.to_string()),
                            "config_written" => fsutil::atomic_write(&config_path, original_config.as_bytes()).map_err(|e| e.to_string()),
                            _ => {
                                let mut d = self.seq_or_empty();
                                d.insert("activeAccountNumber".into(), json!(current.parse::<i64>().unwrap_or(0)));
                                stamp(&mut d);
                                self.write_seq(&d).map_err(|e| e.msg)
                            }
                        };
                        match r {
                            Ok(()) => log::info(format!("Rolled back step: {step}")),
                            Err(err) => {
                                ok = false;
                                log::error(format!("Failed to rollback step {step}: {err}"));
                            }
                        }
                    }
                    return Err(if ok {
                        cserr!("SwitchError", "Switch failed and was rolled back: {e}")
                    } else {
                        cserr!("SwitchError", "Switch failed and rollback also failed: {e}. Manual recovery may be needed.")
                    });
                }
                (SwitchOp { from: from_ref, to: to_ref, warnings }, target_email, org)
            }
        };
        if emit && !activated {
            println!("{} Account-{target} ({target_email})", accent("Switched to"));
            if let Err(e) = self.list_accounts(false, false, None) {
                log::warn(format!("Post-switch usage display failed: {e}"));
            }
            println!();
            println!("{}", dim("New account is active on your next message — no restart needed."));
            println!();
        }
        self.replan_new_active(target, &target_email, &org);
        Ok(op)
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_stored_login(&self, data: &mut Data, target: &str, identity: Option<&(String, String)>, current: Option<&str>, force: bool, emit: bool, warnings: &mut Vec<String>) -> R<SwitchOp> {
        let target_email = acct_str(data, target, "email");
        let to_ref = account_ref(target.parse().ok(), &target_email);
        let from_ref = match (identity, current) {
            (None, _) => Value::Null,
            (Some(id), None) => account_ref(None, &id.0),
            (Some(id), Some(c)) => account_ref(c.parse().ok(), &id.0),
        };
        let target_creds = self.read_target_credentials(target, &target_email)?;
        let target_config = self.read_account_config(target, &target_email);
        if target_config.is_empty() {
            return Err(cserr!("SwitchError", "Account-{target} has no stored config backup. Re-add with: cswap add --slot {target}"));
        }
        let tc: Map<String, Value> = serde_json::from_str(&target_config).map_err(|e| cserr!("SwitchError", "Invalid backup config: {e}"))?;
        let oauth_section = tc.get("oauthAccount").filter(|v| v.as_object().map(|o| !o.is_empty()).unwrap_or(false)).cloned().ok_or_else(|| cserr!("SwitchError", "Invalid oauthAccount in backup"))?;
        let config_path = paths::global_config_path();
        let rollback_creds = creds::read_active().ok_or_else(|| cserr!("CredentialReadError", "Cannot snapshot live credentials before activation"))?;
        let rollback_config = if config_path.exists() {
            Some(fs::read_to_string(&config_path).map_err(|e| cserr!("ConfigError", "Cannot snapshot live config before activation: {e}"))?)
        } else {
            None
        };
        if !rollback_creds.is_empty() && rollback_creds != target_creds {
            if let Err(e) = self.stash_live_credential(&rollback_creds, "displaced-live-login", current.unwrap_or("unmanaged"), None) {
                if !force {
                    return Err(cserr!("SwitchError", "Could not preserve the live credential before activation (safety-copy write failed: {e}); aborting rather than destroying it"));
                }
                let msg = format!("Could not preserve the replaced live credential (safety-copy write failed: {e}) — proceeding because --force explicitly rewrites the live login.");
                if emit {
                    warning(&msg);
                } else {
                    warnings.push(msg);
                }
            }
        }
        let (mut creds_written, mut config_written) = (false, false);
        let r = (|| -> R<()> {
            creds::write_active(&Switcher::prepare_for_activation(&target_creds, Some(&rollback_creds))).map_err(|e| cserr!("CredentialWriteError", "{e}"))?;
            creds_written = true;
            self.write_live_config(&tc, &oauth_section, emit, warnings)?;
            config_written = true;
            data.insert("activeAccountNumber".into(), json!(target.parse::<i64>().unwrap_or(0)));
            stamp(data);
            self.write_seq(data)
        })();
        if let Err(e) = r {
            if config_written {
                if let Some(rc) = &rollback_config {
                    let _ = fsutil::atomic_write(&config_path, rc.as_bytes());
                }
            }
            if creds_written && !rollback_creds.is_empty() {
                let _ = creds::write_active(&rollback_creds);
            }
            return Err(e);
        }
        log::info(if force && identity.is_some() {
            format!("Activated account {target} (forced, backup of current login skipped)")
        } else {
            format!("Activated account {target} (no prior live account)")
        });
        if emit {
            println!("{} Account-{target} ({target_email})", accent("Activated"));
            println!();
            println!("{}", dim("New account is active on your next message — no restart needed."));
            println!();
        }
        Ok(SwitchOp { from: from_ref, to: to_ref, warnings: std::mem::take(warnings) })
    }

    fn replan_new_active(&self, num: &str, email: &str, org: &str) {
        let ids: Identities = [(num.to_string(), (email.to_string(), org.to_string()))].into_iter().collect();
        let now = oauth::now_s();
        let Some(e) = self.usage.entries(&ids, &[]).remove(num) else { return };
        let Some(f) = e.fetched_at else { return };
        let next = now.max(f + poll::MIN_INTERVAL_S);
        if e.next_poll_at.map(|n| n <= next).unwrap_or(false) {
            return;
        }
        self.usage.set_poll_plan(&[(num.to_string(), (next, poll::MIN_INTERVAL_S))].into_iter().collect(), &ids);
    }

    // ---- add / login / remove ----------------------------------------------------------

    fn reject_foreign_capture(&self, creds_: &str, email: &str, org: &str, account_uuid: &str) -> R<()> {
        let unverified = |why: &str| {
            println!("{} could not verify that the stored credential belongs to {email} ({why}). Registering anyway; re-run where the check can complete to confirm.", accent("Notice:"));
        };
        let od = oauth::extract_oauth_data(creds_);
        if let Some(o) = &od {
            let has = |k: &str| o.get(k).and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
            if !has("accessToken") && !has("refreshToken") {
                return Err(cserr!("ConfigError", "The stored credential for {email} has no access or refresh token (Claude Code clears both after a rejected refresh). Nothing was changed. Log in as {email} again, then re-run."));
            }
        }
        let Some(token) = oauth::extract_access_token(creds_) else {
            unverified("no access token to resolve");
            return Ok(());
        };
        if od.as_ref().map(|o| oauth::is_oauth_token_expired(o.get("expiresAt"))).unwrap_or(false) {
            unverified("the access token is expired");
            return Ok(());
        }
        let Some(profile) = oauth::fetch_oauth_profile(&token) else {
            unverified("the identity lookup did not resolve");
            return Ok(());
        };
        let seen_uuid = profile.get("uuid").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if !account_uuid.is_empty() {
            if seen_uuid != account_uuid {
                return Err(cserr!("ConfigError", "The stored credential does not belong to {email}: the token resolves to account {seen_uuid}, not {account_uuid}. Nothing was changed. Log in as {email} in THIS environment, then re-run."));
            }
        } else {
            let seen = profile.get("email").and_then(Value::as_str).unwrap_or("").trim().to_string();
            if seen.is_empty() {
                unverified("the resolved identity carries no address");
                return Ok(());
            }
            if !seen.eq_ignore_ascii_case(email) {
                return Err(cserr!("ConfigError", "The stored credential does not belong to {email}: the token resolves to {seen}. Nothing was changed. Log in as {email} in THIS environment, then re-run."));
            }
        }
        let Some(seen_org) = profile.get("organizationUuid").and_then(Value::as_str).map(|s| s.trim().to_string()) else { return Ok(()) };
        if seen_org == org {
            return Ok(());
        }
        let label = |o: &str| if o.is_empty() { "your personal account".to_string() } else { format!("organization {o}") };
        Err(cserr!("ConfigError", "The stored credential for {email} belongs to {}, but the config names {}. Nothing was changed. Log in again in THIS environment to the account you want to add, then re-run.", label(&seen_org), label(org)))
    }

    fn capture_checked(&self, email: &str, org: &str, account_uuid: &str, identity: &(String, String, String)) -> R<(String, String)> {
        let c = creds::read_active().ok_or_else(|| cserr!("CredentialReadError", "Failed to read credentials for current account"))?;
        if c.is_empty() {
            return Err(cserr!("CredentialReadError", "No credentials found for current account"));
        }
        if looks_like_api_key(&c) {
            return Err(cserr!("ValidationError", "Active login is an API-key account. Add it with 'cswap add-token sk-ant-...' instead of 'cswap add'."));
        }
        self.reject_foreign_capture(&c, email, org, account_uuid)?;
        if let Some(now) = creds::read_active().filter(|n| !n.is_empty()) {
            if fp(&now) != fp(&c) {
                return Err(cserr!("ConfigError", "The stored credential rotated while it was being verified. Nothing was changed. Re-run when no refresh is in flight."));
            }
        }
        let config = fs::read_to_string(paths::global_config_path()).map_err(|_| cserr!("ConfigError", "Claude config file not found"))?;
        if self.current_identity_triple().as_ref() != Some(identity) {
            return Err(cserr!("ConfigError", "The active account changed while {email} was being verified. Nothing was changed. Re-run when no other login is in flight."));
        }
        Ok((c, config))
    }

    fn delete_account_files(&self, num: &str, email: &str) {
        self.store.delete(num, email);
        let _ = fs::remove_file(self.config_path(num, email));
    }

    fn prune_mappings(&self, email: &str, org: &str) {
        let path = self.backup_dir.join("mappings.json");
        let Some(mut doc) = fsutil::read_json_object(&path) else { return };
        let Some(Value::Object(maps)) = doc.get_mut("mappings") else { return };
        let before = maps.len();
        maps.retain(|_, e| !(e.get("email").and_then(Value::as_str) == Some(email) && e.get("organizationUuid").and_then(Value::as_str).unwrap_or("") == org));
        let pruned = before - maps.len();
        if pruned > 0 {
            let _ = fsutil::write_json_private_dir(&path, &Value::Object(doc));
            println!("{}", dim(&format!("Removed {pruned} directory mapping(s) for this account")));
        }
    }

    pub fn add_account(&self, slot: Option<i64>, assume_yes: bool, alias: Option<&str>) -> R<()> {
        self.setup_directories();
        self.init_sequence_file()?;
        let alias = alias.map(normalize_alias).transpose()?;
        let identity = self.current_identity_triple().ok_or_else(|| cserr!("ConfigError", "No active Claude account found. Please log in first."))?;
        let (email, org, account_uuid) = identity.clone();
        let data = self.seq()?.unwrap_or_default();
        let existing = Switcher::find_account_slot(&data, &email, &org);
        if slot.is_none() {
            if let Some(n) = existing {
                if let Some(a) = &alias {
                    if let Some(c) = Switcher::find_by_alias(&data, a).filter(|c| *c != n) {
                        return Err(cserr!("ValidationError", "Alias '{a}' is already used by account {c}"));
                    }
                }
                let (c, config) = self.capture_checked(&email, &org, &account_uuid, &identity)?;
                self.write_account_credentials(&n, &email, &c)?;
                self.write_account_config(&n, &email, &config)?;
                let ids: Identities = [(n.clone(), (email.clone(), org.clone()))].into_iter().collect();
                self.usage.clear_dead_token(&[n.clone()], &ids, None);
                let mut data = self.seq()?.unwrap_or_default();
                if let (Some(a), Some(rec)) = (&alias, acct_mut(&mut data, &n)) {
                    rec.insert("alias".into(), json!(a));
                }
                data.insert("activeAccountNumber".into(), json!(n.parse::<i64>().unwrap_or(0)));
                stamp(&mut data);
                self.write_seq(&data)?;
                log::info(format!("Updated credentials for account {n}: {email}"));
                println!("{} for Account {n} ({email} {}).", accent("Updated credentials"), muted(&format!("[{}]", display_tag(&acct_str(&data, &n, "organizationName")))));
                println!("{}", dim("To add a different account, run: cswap login"));
                return Ok(());
            }
        }
        let mut displace: Option<(String, String, String)> = None;
        let mut migrate_from: Option<String> = None;
        let num = match slot {
            Some(s) => {
                if s < 1 {
                    return Err(cserr!("ConfigError", "Slot number must be >= 1"));
                }
                let n = s.to_string();
                if let Some(old) = existing.clone().filter(|o| *o != n) {
                    migrate_from = Some(old);
                }
                if accounts(&data).contains_key(&n) {
                    let ex_email = acct_str(&data, &n, "email");
                    let same = ex_email == email && acct_str(&data, &n, "organizationUuid") == org;
                    if !same {
                        warning(&format!("Slot {s} already occupied"));
                        println!("{ex_email} {}", muted(&format!("[{}]", display_tag(&acct_str(&data, &n, "organizationName")))));
                        if !assume_yes {
                            let a = prompt(&format!("Overwrite slot {s}? [y/N] ")).unwrap_or_default().to_lowercase();
                            if a != "y" && a != "yes" {
                                println!("{}", dim("Cancelled"));
                                return Ok(());
                            }
                        }
                        displace = Some((n.clone(), ex_email, acct_str(&data, &n, "organizationUuid")));
                    }
                }
                n
            }
            None => (accounts(&data).keys().filter_map(|k| k.parse::<i64>().ok()).max().unwrap_or(0) + 1).to_string(),
        };
        let carried_keys = ["alias", "disabled", "threshold", "priority"];
        let mut carried = Map::new();
        if slot.is_some() {
            let carry = |n: &str, out: &mut Map<String, Value>| {
                if let Some(rec) = data.get("accounts").and_then(|a| a.get(n)).and_then(Value::as_object) {
                    for k in carried_keys {
                        if let Some(v) = rec.get(k).filter(|v| !v.is_null()) {
                            out.insert(k.into(), v.clone());
                        }
                    }
                }
            };
            if acct_str(&data, &num, "email") == email && acct_str(&data, &num, "organizationUuid") == org {
                carry(&num, &mut carried);
            }
            if let Some(m) = &migrate_from {
                carry(m, &mut carried);
            }
        }
        if let Some(a) = &alias {
            if let Some(c) = Switcher::find_by_alias(&data, a).filter(|c| *c != num) {
                return Err(cserr!("ValidationError", "Alias '{a}' is already used by account {c}"));
            }
        }
        let (c, config) = self.capture_checked(&email, &org, &account_uuid, &identity)?;
        let cfg: Map<String, Value> = serde_json::from_str(&config).map_err(|e| cserr!("ConfigError", "{} exists but could not be parsed ({e})", paths::global_config_path().display()))?;
        let oa = cfg.get("oauthAccount").and_then(Value::as_object).cloned().unwrap_or_default();
        let s = |k: &str| oa.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let (account_uuid, organization_uuid, organization_name) = (s("accountUuid"), s("organizationUuid"), s("organizationName"));
        if let Some((d_num, d_email, d_org)) = &displace {
            self.delete_account_files(d_num, d_email);
            let mut d = self.seq()?.unwrap_or_default();
            if let Some(Value::Array(sq)) = d.get_mut("sequence") {
                sq.retain(|v| v.as_i64() != d_num.parse().ok());
            }
            if let Some(Value::Object(a)) = d.get_mut("accounts") {
                a.remove(d_num);
            }
            self.write_seq(&d)?;
            self.prune_mappings(d_email, d_org);
        }
        if let Some(m) = &migrate_from {
            let mut d = self.seq()?.unwrap_or_default();
            let old_email = acct_str(&d, m, "email");
            self.delete_account_files(m, &old_email);
            if let Some(Value::Array(sq)) = d.get_mut("sequence") {
                sq.retain(|v| v.as_i64() != m.parse().ok());
            }
            if let Some(Value::Object(a)) = d.get_mut("accounts") {
                a.remove(m);
            }
            self.write_seq(&d)?;
        }
        self.write_account_credentials(&num, &email, &c)?;
        self.write_account_config(&num, &email, &config)?;
        let ids: Identities = [(num.clone(), (email.clone(), organization_uuid.clone()))].into_iter().collect();
        self.usage.clear_dead_token(&[num.clone()], &ids, None);
        let mut d = self.seq()?.unwrap_or_default();
        let mut rec = json!({"email": email, "uuid": account_uuid, "organizationUuid": organization_uuid, "organizationName": organization_name, "added": oauth::utc_timestamp_now()});
        if let Some(a) = &alias {
            carried.insert("alias".into(), json!(a));
        }
        rec.as_object_mut().unwrap().extend(carried);
        d.entry("accounts").or_insert(json!({})).as_object_mut().unwrap().insert(num.clone(), rec);
        let n_int: i64 = num.parse().unwrap_or(0);
        let sq = d.entry("sequence").or_insert(json!([])).as_array_mut().unwrap();
        if !sq.iter().any(|v| v.as_i64() == Some(n_int)) {
            sq.push(json!(n_int));
            sq.sort_by_key(|v| v.as_i64().unwrap_or(0));
        }
        d.insert("activeAccountNumber".into(), json!(n_int));
        stamp(&mut d);
        self.write_seq(&d)?;
        log::info(format!("Added account {num}: {email} (org: {})", if organization_uuid.is_empty() { "personal" } else { &organization_uuid }));
        if let Some(m) = migrate_from {
            println!("{}", dim(&format!("Moved from slot {m} → {num}")));
        }
        println!("{} Account {num}: {email} {}", accent("Added"), muted(&format!("[{}]", display_tag(&organization_name))));
        Ok(())
    }

    pub fn login_account(&self, identifier: Option<&str>, email: Option<&str>, sso: bool, alias: Option<&str>, open_browser: bool) -> R<()> {
        const OTHER: &str = "To add a different account, sign in to it in a private browser window.";
        self.setup_directories();
        self.init_sequence_file()?;
        let alias = alias.map(normalize_alias).transpose()?;
        let mut target: Option<String> = None;
        let (mut target_org, mut target_tag) = (String::new(), String::new());
        let mut hint = email.map(str::to_string);
        if let Some(id) = identifier {
            if email.is_some() {
                return Err(cserr!("ValidationError", "--email cannot be combined with an account: the account's stored address is used"));
            }
            let (n, e, o) = self.resolve_account(id)?;
            let data = self.seq_or_empty();
            if Switcher::account_kind(&data, &n) == "api_key" {
                return Err(cserr!("ValidationError", "Account {n} is an API key, which has no sign-in. Replace the key with: cswap add-token --slot {n}"));
            }
            if e.ends_with("@token.local") {
                return Err(cserr!("ValidationError", "Account {n} was added from a token and records no account to sign in as. Add the account itself with: cswap login"));
            }
            target_tag = display_tag(&acct_str(&data, &n, "organizationName"));
            target = Some(n);
            hint = Some(e);
            target_org = o;
        } else if let Some(e) = email {
            if !validate_email(e) {
                return Err(cserr!("ValidationError", "Invalid email format: {e}"));
            }
        }
        if !open_browser {
            let wanted = if target.is_some() { hint.clone().unwrap_or_default() } else { "the account to add".into() };
            println!("Open the link below in a browser window where you can sign in as {wanted}, then paste the code it shows here.");
            println!("{}", dim("A window already signed in to claude.ai uses that account without asking. Use a private window for a different one."));
        }
        let Some(result) = crate::signin::run(&self.backup_dir, hint.as_deref(), sso, open_browser)? else {
            println!("{}", dim("Sign-in cancelled. Nothing was changed."));
            return Ok(());
        };
        let tag = display_tag(&result.organization_name);
        let who = format!("{} {}", result.email, muted(&format!("[{tag}]")));
        if let Some(e) = email {
            if !result.email.eq_ignore_ascii_case(e) {
                return Err(cserr!("SignInError", "You signed in as {} [{tag}], not {e}. Nothing was changed. {OTHER}", result.email));
            }
        }
        let identity = (result.email.clone(), result.organization_uuid.clone());
        if target.is_some() && identity != (hint.clone().unwrap_or_default(), target_org.clone()) {
            return Err(cserr!(
                "SignInError",
                "You signed in as {} [{tag}], but Account {} is {} [{target_tag}]. Nothing was changed. {OTHER}",
                result.email,
                target.clone().unwrap(),
                hint.clone().unwrap_or_default()
            ));
        }
        self.reject_foreign_capture(&result.credentials, &result.email, &result.organization_uuid, &result.account_uuid)?;
        let mut activation_error: Option<CsError> = None;
        let mut activation_warnings: Vec<String> = vec![];
        let (outcome, num, is_live) = {
            let _g = FileLock::acquire(&self.lock_file)?;
            let _c = claude_credentials_lock()?;
            let _cfg = claude_config_lock()?;
            let (outcome, num, is_live) = self.store_sign_in(&result, target.as_deref(), alias.as_deref())?;
            if outcome == "updated" && is_live {
                let mut data = self.seq()?.unwrap_or_default();
                let n = num.clone().unwrap();
                if let Err(e) = self.activate_stored_login(&mut data, &n, Some(&identity), Some(&n), true, false, &mut activation_warnings) {
                    activation_error = Some(e);
                }
            }
            (outcome, num, is_live)
        };
        match outcome {
            "unmanaged" => {
                println!("{who} is the account Claude Code is signed in as now. Nothing was changed. Save it with: cswap add");
                println!("{}", dim(OTHER));
                return Ok(());
            }
            "kept" => {
                let n = num.unwrap();
                println!("{} as Account {n} ({who}). Its stored login was left as it is.", accent("Already saved"));
                println!("{}", dim(OTHER));
                println!("{}", dim(&format!("To sign Account {n} in again: cswap login {n}")));
                return Ok(());
            }
            _ => {}
        }
        let n = num.unwrap();
        let ids: Identities = [(n.clone(), identity.clone())].into_iter().collect();
        self.usage.clear_dead_token(&[n.clone()], &ids, None);
        if outcome == "added" {
            log::info(format!("Added account {n} by sign-in: {}", result.email));
            println!("{} Account {n}: {who}", accent("Added"));
            let state = match self.current_identity() {
                Some(l) => format!("Claude Code is still signed in as {}.", l.0),
                None => "Claude Code is not signed in.".into(),
            };
            println!("{}", dim(&format!("{state} To use this account: cswap switch {n}")));
            return Ok(());
        }
        log::info(format!("Updated credentials for account {n} by sign-in: {}", result.email));
        if let Some(e) = activation_error {
            return Err(cserr!("SwitchError", "Account {n}'s stored login was updated, but the login Claude Code is using was not rewritten: {e} Once that is resolved, run: cswap switch {n} --force"));
        }
        for m in activation_warnings {
            warning(&m);
        }
        println!("{} for Account {n} ({who}).", accent("Updated credentials"));
        if is_live {
            println!("{}", dim("Claude Code now uses the new login."));
        }
        Ok(())
    }

    fn slot_token_dead(&self, num: &str, email: &str) -> bool {
        let data = self.seq_or_empty();
        let org = acct_str(&data, num, "organizationUuid");
        let ids: Identities = [(num.to_string(), (email.to_string(), org.clone()))].into_iter().collect();
        let Some(entry) = self.usage.entries(&ids, &[]).remove(num) else { return false };
        let (backup, unreadable) = self.store.read_ex(num, email);
        if unreadable {
            return false;
        }
        let is_active = self.current_account_number().as_deref() == Some(num);
        let stored = if is_active {
            match creds::read_active() {
                Some(v) => v,
                None => return false,
            }
        } else {
            backup.clone()
        };
        if !entry.token_dead(None) {
            return false;
        }
        if entry.token_dead(oauth::credential_fingerprint(&stored).as_deref()) {
            return true;
        }
        !backup.is_empty() && entry.token_dead(oauth::credential_fingerprint(&backup).as_deref())
    }

    fn store_sign_in(&self, r: &crate::signin::SignIn, target: Option<&str>, alias: Option<&str>) -> R<(&'static str, Option<String>, bool)> {
        let mut data = self.seq()?.unwrap_or_default();
        let slot = Switcher::find_account_slot(&data, &r.email, &r.organization_uuid);
        if target.is_some() && slot.as_deref() != target {
            return Err(cserr!("SignInError", "Account {} was removed or moved while the sign-in was open. Nothing was changed.", target.unwrap()));
        }
        let stored_uuid = slot.as_deref().map(|s| acct_str(&data, s, "uuid").trim().to_string()).unwrap_or_default();
        if !stored_uuid.is_empty() && !r.account_uuid.is_empty() && stored_uuid != r.account_uuid {
            return Err(cserr!("SignInError", "You signed in as {}, but Account {} stores a different account under the same address and organization (the account ids differ). Nothing was changed.", r.email, slot.unwrap()));
        }
        let live = self.current_identity_triple();
        let is_live = live.as_ref().map(|l| (l.0.as_str(), l.1.as_str()) == (r.email.as_str(), r.organization_uuid.as_str()) && (l.2.is_empty() || r.account_uuid.is_empty() || l.2 == r.account_uuid)).unwrap_or(false);
        if slot.is_none() && is_live {
            return Ok(("unmanaged", None, true));
        }
        if let Some(s) = &slot {
            if target.is_none() && !self.slot_token_dead(s, &r.email) {
                return Ok(("kept", Some(s.clone()), is_live));
            }
        }
        let num = slot.clone().unwrap_or_else(|| (accounts(&data).keys().filter_map(|k| k.parse::<i64>().ok()).max().unwrap_or(0) + 1).to_string());
        if let Some(a) = alias {
            if let Some(c) = Switcher::find_by_alias(&data, a).filter(|c| *c != num) {
                return Err(cserr!("ValidationError", "Alias '{a}' is already used by account {c}"));
            }
        }
        self.write_account_config(&num, &r.email, &r.config)?;
        if slot.is_none() {
            self.write_account_credentials(&num, &r.email, &r.credentials)?;
            let rec = json!({"email": r.email, "uuid": r.account_uuid, "organizationUuid": r.organization_uuid, "organizationName": r.organization_name, "added": oauth::utc_timestamp_now()});
            data.entry("accounts").or_insert(json!({})).as_object_mut().unwrap().insert(num.clone(), rec);
            let n_int: i64 = num.parse().unwrap_or(0);
            let sq = data.entry("sequence").or_insert(json!([])).as_array_mut().unwrap();
            if !sq.iter().any(|v| v.as_i64() == Some(n_int)) {
                sq.push(json!(n_int));
                sq.sort_by_key(|v| v.as_i64().unwrap_or(0));
            }
        } else if stored_uuid.is_empty() && !r.account_uuid.is_empty() {
            if let Some(a) = acct_mut(&mut data, &num) {
                a.insert("uuid".into(), json!(r.account_uuid));
            }
        }
        if let (Some(a), Some(rec)) = (alias, acct_mut(&mut data, &num)) {
            rec.insert("alias".into(), json!(a));
        }
        stamp(&mut data);
        self.write_seq(&data)?;
        if slot.is_some() {
            self.write_account_credentials(&num, &r.email, &r.credentials)?;
        }
        Ok((if slot.is_none() { "added" } else { "updated" }, Some(num), is_live))
    }

    pub fn remove_account(&self, identifier: &str, assume_yes: bool) -> R<()> {
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let data = self.seq()?.unwrap_or_default();
        let mut identifier = identifier.to_string();
        if !identifier.chars().all(|c| c.is_ascii_digit()) {
            let is_alias = Switcher::find_by_alias(&data, &identifier).is_some();
            if !is_alias && !validate_email(&identifier) {
                return Err(cserr!("ValidationError", "Invalid account identifier: {identifier}"));
            }
            if !is_alias {
                let matches: Vec<String> = accounts(&data).iter().filter(|(_, a)| a.get("email").and_then(Value::as_str) == Some(identifier.as_str())).map(|(n, _)| n.clone()).collect();
                if matches.len() > 1 {
                    println!("Multiple accounts found for '{identifier}':");
                    for n in &matches {
                        println!("  {n}: {identifier} {}", muted(&format!("[{}]", display_tag(&acct_str(&data, n, "organizationName")))));
                    }
                    let choice = prompt("Enter account number to remove: ").unwrap_or_default();
                    if !matches.contains(&choice) {
                        println!("{}", dim("Cancelled"));
                        return Ok(());
                    }
                    identifier = choice;
                }
            }
        }
        let num = Switcher::resolve_identifier(&data, &identifier)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {identifier}"))?;
        if !accounts(&data).contains_key(&num) {
            return Err(cserr!("AccountNotFoundError", "Account-{num} does not exist"));
        }
        let email = acct_str(&data, &num, "email");
        let org = acct_str(&data, &num, "organizationUuid");
        if data.get("activeAccountNumber").and_then(Value::as_i64).map(|a| a.to_string()) == Some(num.clone()) {
            warning(&format!("Warning: Account-{num} ({email}) is currently active"));
        }
        if !assume_yes {
            let c = prompt(&format!("Are you sure you want to permanently remove Account-{num} ({email})? [y/N] ")).unwrap_or_default();
            if !c.eq_ignore_ascii_case("y") {
                println!("{}", dim("Cancelled"));
                return Ok(());
            }
        }
        self.delete_account_files(&num, &email);
        let mut d = self.seq()?.unwrap_or_default();
        if let Some(Value::Object(a)) = d.get_mut("accounts") {
            a.remove(&num);
        }
        if let Some(Value::Array(sq)) = d.get_mut("sequence") {
            sq.retain(|v| v.as_i64() != num.parse().ok());
        }
        stamp(&mut d);
        self.write_seq(&d)?;
        log::info(format!("Removed account {num}: {email}"));
        println!("{} Account-{num} ({email})", accent("Removed"));
        self.prune_mappings(&email, &org);
        Ok(())
    }

    // ---- alias / policy ----------------------------------------------------------------

    pub fn set_alias(&self, identifier: &str, alias: &str) -> R<(String, String)> {
        let normalized = normalize_alias(alias)?;
        let mut data = self.seq()?.unwrap_or_default();
        let num = Switcher::resolve_identifier(&data, identifier)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {identifier}"))?;
        if !accounts(&data).contains_key(&num) {
            return Err(cserr!("AccountNotFoundError", "Account-{num} does not exist"));
        }
        if let Some(c) = Switcher::find_by_alias(&data, &normalized).filter(|c| *c != num) {
            return Err(cserr!("ConfigError", "Alias '{normalized}' is already used by account {c}"));
        }
        acct_mut(&mut data, &num).unwrap().insert("alias".into(), json!(normalized));
        stamp(&mut data);
        self.write_seq(&data)?;
        Ok((num, normalized))
    }

    pub fn unset_alias(&self, identifier: &str) -> R<String> {
        let mut data = self.seq()?.unwrap_or_default();
        let num = Switcher::resolve_identifier(&data, identifier)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {identifier}"))?;
        let rec = acct_mut(&mut data, &num).ok_or_else(|| cserr!("AccountNotFoundError", "Account-{num} does not exist"))?;
        if rec.remove("alias").is_some() {
            stamp(&mut data);
            self.write_seq(&data)?;
        }
        Ok(num)
    }

    pub fn list_aliases(&self) -> Vec<(String, String, String)> {
        let data = self.seq_or_empty();
        let mut rows: Vec<(String, String, String)> = accounts(&data)
            .iter()
            .filter_map(|(n, a)| a.get("alias").and_then(Value::as_str).filter(|s| !s.is_empty()).map(|al| (n.clone(), al.to_string(), a.get("email").and_then(Value::as_str).unwrap_or("").to_string())))
            .collect();
        rows.sort_by_key(|r| r.0.parse::<i64>().unwrap_or(0));
        rows
    }

    fn policy_target(&self, identifier: &str) -> R<(String, String, Data)> {
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let (num, email, _) = self.resolve_account(identifier)?;
        Ok((num, email, self.seq()?.unwrap_or_default()))
    }

    pub fn set_threshold(&self, identifier: &str, value: Option<&str>) -> R<()> {
        let normalized = match value {
            None => None,
            Some(v) => {
                let pct: f64 = v.trim().parse().map_err(|_| cserr!("ValidationError", "threshold must be between 40 and 99.9, got '{v}'"))?;
                if !pct.is_finite() || !(40.0..=99.9).contains(&pct) {
                    return Err(cserr!("ValidationError", "threshold must be between 40 and 99.9, got {}", crate::settings::format_value(&json!(pct))));
                }
                Some(pct)
            }
        };
        let (num, email, mut data) = self.policy_target(identifier)?;
        let rec = acct_mut(&mut data, &num).unwrap();
        let fmt = |p: f64| crate::settings::format_value(&json!(p));
        match normalized {
            None if !rec.contains_key("threshold") => {
                println!("{}", dim(&format!("Account-{num} ({email}) has no threshold override — already using the global default.")));
                return Ok(());
            }
            Some(p) if oauth::num(rec.get("threshold")) == Some(p) => {
                println!("{}", dim(&format!("Account-{num} ({email}) is already at {}%.", fmt(p))));
                return Ok(());
            }
            None => {
                rec.remove("threshold");
            }
            Some(p) => {
                rec.insert("threshold".into(), json!(p));
            }
        }
        stamp(&mut data);
        self.write_seq(&data)?;
        match normalized {
            None => println!("{} threshold for Account-{num} ({email}) — now using the global default.", accent("Cleared")),
            Some(p) => println!("{} Account-{num} ({email}) threshold to {}%.", accent("Set"), fmt(p)),
        }
        Ok(())
    }

    pub fn set_priority(&self, identifier: &str, value: Option<&str>) -> R<()> {
        let normalized: i64 = match value {
            None => 0,
            Some(v) => {
                let t = v.trim();
                let n: i64 = t.parse().ok().filter(|_| t.chars().all(|c| c.is_ascii_digit())).ok_or_else(|| cserr!("ValidationError", "priority must be an integer between 0 and 1000"))?;
                if !(0..=1000).contains(&n) {
                    return Err(cserr!("ValidationError", "priority must be an integer between 0 and 1000"));
                }
                n
            }
        };
        let (num, email, mut data) = self.policy_target(identifier)?;
        let rec = acct_mut(&mut data, &num).unwrap();
        let changed = if normalized != 0 {
            let c = rec.get("priority").and_then(Value::as_i64) != Some(normalized);
            rec.insert("priority".into(), json!(normalized));
            c
        } else {
            rec.remove("priority").is_some()
        };
        if changed {
            stamp(&mut data);
            self.write_seq(&data)?;
        }
        println!("Account-{num} ({email}) priority: {normalized} (used by priority-consume-first).");
        Ok(())
    }

    pub fn set_disabled(&self, identifier: &str, disabled: bool) -> R<()> {
        let (num, email, mut data) = self.policy_target(identifier)?;
        let verb = if disabled { "disabled" } else { "enabled" };
        let rec = acct_mut(&mut data, &num).unwrap();
        let cur = rec.get("disabled").map(|v| v.as_bool().unwrap_or(!v.is_null())).unwrap_or(false);
        if cur == disabled {
            println!("{}", dim(&format!("Account-{num} ({email}) is already {verb}.")));
            return Ok(());
        }
        if disabled {
            rec.insert("disabled".into(), json!(true));
        } else {
            rec.remove("disabled");
        }
        stamp(&mut data);
        self.write_seq(&data)?;
        log::info(format!("{}{} account {num}: {email}", verb[..1].to_uppercase(), &verb[1..]));
        println!("{} Account-{num} ({email}).", accent(&format!("{}{}", verb[..1].to_uppercase(), &verb[1..])));
        if disabled {
            if data.get("activeAccountNumber").and_then(Value::as_i64).map(|a| a.to_string()) == Some(num.clone()) {
                println!("{}", dim("  It is the active account — it stays live until you switch away; it just won't be an automatic switch target."));
            }
            let any = sequence(&data).iter().any(|n| !Switcher::disabled(&data, &n.to_string()) && self.account_is_switchable(&data, &n.to_string()));
            if !any {
                warning("  No accounts remain in rotation — auto-switch and bare switch have nothing to pick. Re-enable one with cswap enable <num|email>.");
            }
        } else {
            println!("{}", dim("  It is back in the rotation."));
        }
        Ok(())
    }

    // ---- swap / move ---------------------------------------------------------------------

    fn ensure_no_refresh_in_flight(&self, num: &str, action: &str) -> R<()> {
        match FileLock::try_acquire(&self.credentials_dir.join(format!(".consume-{num}.lock")), 0.0) {
            Ok(Some(_l)) => Ok(()),
            Ok(None) => Err(cserr!("LockError", "Account-{num}'s stored login is being refreshed right now. Nothing was changed; retry {action} in a moment.")),
            Err(e) => Err(cserr!("ConfigError", "Account-{num}'s refresh lock could not be opened ({e}). Nothing was changed.")),
        }
    }

    fn read_backup_or_abort(&self, num: &str, email: &str) -> R<String> {
        let (c, unreadable) = self.store.read_ex(num, email);
        if unreadable {
            return Err(cserr!("ConfigError", "Account-{num}'s stored credential could not be read; nothing was changed."));
        }
        Ok(self
            .adopt_stashed_successor(num, email, &c)
            .map_err(|_| cserr!("ConfigError", "The logins set aside by earlier refreshes could not be read, so whether Account-{num} has a newer login waiting cannot be told. Nothing was changed."))?
            .unwrap_or(c))
    }

    fn write_or_clear(&self, num: &str, email: &str, creds_: &str, config: &str) -> R<()> {
        if creds_.is_empty() {
            self.store.delete_strict(num, email).map_err(|e| cserr!("CredentialError", "{e}"))?;
        } else {
            self.write_account_credentials(num, email, creds_)?;
        }
        if config.is_empty() {
            let _ = fs::remove_file(self.config_path(num, email));
        } else {
            self.write_account_config(num, email, config)?;
        }
        Ok(())
    }

    fn swap_locked(&self, first: &str, second: &str) -> R<(String, String)> {
        let data = self.seq()?.unwrap_or_default();
        let a = Switcher::resolve_identifier(&data, first)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {first}"))?;
        let b = Switcher::resolve_identifier(&data, second)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {second}"))?;
        if a == b {
            return Err(cserr!("ValidationError", "Cannot swap an account with itself"));
        }
        for n in [&a, &b] {
            if !accounts(&data).contains_key(n) {
                return Err(cserr!("AccountNotFoundError", "Account-{n} does not exist"));
            }
        }
        let (ea, eb) = (acct_str(&data, &a, "email"), acct_str(&data, &b, "email"));
        self.ensure_no_refresh_in_flight(&a, "swap")?;
        self.ensure_no_refresh_in_flight(&b, "swap")?;
        let (ca, cb) = (self.read_backup_or_abort(&a, &ea)?, self.read_backup_or_abort(&b, &eb)?);
        let (ga, gb) = (self.read_account_config(&a, &ea), self.read_account_config(&b, &eb));
        // Same email: the destination keys collide, so stage both first.
        let staging = if ea == eb {
            let p = self.credentials_dir.join(format!(".swap-staging-{a}-{b}.json"));
            if p.exists() {
                return Err(cserr!("ConfigError", "Found leftover staging from an interrupted swap: {}. It may hold the only surviving copy of a login. Verify both accounts (`cswap list`), then delete it and retry.", p.display()));
            }
            fsutil::atomic_write(&p, crate::pyjson::dumps(&json!({"a": [ca, ga], "b": [cb, gb]})).as_bytes()).map_err(|e| cserr!("ConfigError", "Could not stage swap material, nothing was changed: {e}"))?;
            Some(p)
        } else {
            None
        };
        let r = (|| -> R<()> {
            self.write_or_clear(&b, &ea, &ca, &ga)?;
            self.write_or_clear(&a, &eb, &cb, &gb)?;
            let mut d = self.seq()?.unwrap_or_default();
            let (ra, rb) = (d["accounts"][&a].clone(), d["accounts"][&b].clone());
            d["accounts"][&a] = rb;
            d["accounts"][&b] = ra;
            let (ia, ib): (i64, i64) = (a.parse().unwrap(), b.parse().unwrap());
            if let Some(Value::Array(sq)) = d.get_mut("sequence") {
                for v in sq.iter_mut() {
                    if v.as_i64() == Some(ia) {
                        *v = json!(ib);
                    } else if v.as_i64() == Some(ib) {
                        *v = json!(ia);
                    }
                }
                sq.sort_by_key(|v| v.as_i64().unwrap_or(0));
            }
            match d.get("activeAccountNumber").and_then(Value::as_i64) {
                Some(x) if x == ia => d.insert("activeAccountNumber".into(), json!(ib)),
                Some(x) if x == ib => d.insert("activeAccountNumber".into(), json!(ia)),
                _ => None,
            };
            stamp(&mut d);
            self.write_seq(&d)
        })();
        if let Err(e) = r {
            log::error(format!("Swap {a} <-> {b} failed mid-write; restoring both slots"));
            let _ = self.write_or_clear(&a, &ea, &ca, &ga);
            let _ = self.write_or_clear(&b, &eb, &cb, &gb);
            if ea != eb {
                self.delete_account_files(&b, &ea);
                self.delete_account_files(&a, &eb);
            }
            return Err(e);
        }
        if ea != eb {
            self.delete_account_files(&a, &ea);
            self.delete_account_files(&b, &eb);
        }
        if !ca.is_empty() {
            self.store.delete_prev(&b, &ea);
        }
        if !cb.is_empty() {
            self.store.delete_prev(&a, &eb);
        }
        if let Some(p) = staging {
            let _ = fs::remove_file(p);
        }
        log::info(format!("Swapped slots: {a} ({ea}) <-> {b} ({eb})"));
        Ok((a, b))
    }

    pub fn swap_accounts(&self, first: &str, second: &str) -> R<(String, String)> {
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let _g = FileLock::acquire(&self.lock_file)?;
        self.swap_locked(first, second)
    }

    pub fn move_account(&self, account: &str, target: &str) -> R<(String, String, bool)> {
        if !self.sequence_file.exists() {
            return Err(cserr!("ConfigError", "No accounts are managed yet"));
        }
        let t = target.trim();
        let tn: i64 = t.parse().ok().filter(|n| *n >= 1 && t.chars().all(|c| c.is_ascii_digit())).ok_or_else(|| {
            cserr!("ValidationError", "Target slot must be a positive slot number, got: '{t}' (use `swap` to trade two accounts by identifier)")
        })?;
        let target = tn.to_string();
        let _g = FileLock::acquire(&self.lock_file)?;
        let data = self.seq()?.unwrap_or_default();
        let src = Switcher::resolve_identifier(&data, account)?.ok_or_else(|| cserr!("AccountNotFoundError", "No account found with identifier: {account}"))?;
        if !accounts(&data).contains_key(&src) {
            return Err(cserr!("AccountNotFoundError", "Account-{src} does not exist"));
        }
        let cap = accounts(&data).keys().filter_map(|k| k.parse::<i64>().ok()).max().unwrap_or(0).max(99);
        if tn > cap {
            return Err(cserr!("ValidationError", "Target slot {target} is out of range (1-{cap})"));
        }
        if src == target {
            return Ok((src, target, false));
        }
        if accounts(&data).contains_key(&target) {
            self.swap_locked(&src, &target)?;
            return Ok((src, target, true));
        }
        let email = acct_str(&data, &src, "email");
        self.ensure_no_refresh_in_flight(&src, "move")?;
        let c = self.read_backup_or_abort(&src, &email)?;
        let g = self.read_account_config(&src, &email);
        let r = (|| -> R<()> {
            self.write_or_clear(&target, &email, &c, &g)?;
            let mut d = self.seq()?.unwrap_or_default();
            let rec = d["accounts"][&src].clone();
            if let Some(Value::Object(a)) = d.get_mut("accounts") {
                a.insert(target.clone(), rec);
                a.remove(&src);
            }
            let si: i64 = src.parse().unwrap();
            if let Some(Value::Array(sq)) = d.get_mut("sequence") {
                for v in sq.iter_mut() {
                    if v.as_i64() == Some(si) {
                        *v = json!(tn);
                    }
                }
                sq.sort_by_key(|v| v.as_i64().unwrap_or(0));
            }
            if d.get("activeAccountNumber").and_then(Value::as_i64) == Some(si) {
                d.insert("activeAccountNumber".into(), json!(tn));
            }
            stamp(&mut d);
            self.write_seq(&d)
        })();
        if let Err(e) = r {
            self.delete_account_files(&target, &email);
            return Err(e);
        }
        self.delete_account_files(&src, &email);
        if !c.is_empty() {
            self.store.delete_prev(&target, &email);
        }
        log::info(format!("Moved slot: {src} ({email}) -> {target}"));
        Ok((src, target, false))
    }
}

#[derive(Default, Clone)]
pub struct Provenance {
    pub live: Option<String>,
    pub resolved: Option<Map<String, Value>>,
}

pub struct SwitchOp {
    pub from: Value,
    pub to: Value,
    pub warnings: Vec<String>,
}
