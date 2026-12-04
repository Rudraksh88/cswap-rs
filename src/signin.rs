//! `cswap login`: run Claude Code's own `claude auth login` against a
//! throwaway config dir, then lift the login it wrote (port of signin.py).

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use crate::cserr;
use crate::fsutil;
use crate::lock::FileLock;
use crate::oauth;
use crate::switcher::R;

const DROPPED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_OAUTH_SCOPES",
    "CLAUDE_CODE_FORCE_WINDOWS_CREDMAN",
];

pub struct SignIn {
    pub email: String,
    pub organization_uuid: String,
    pub organization_name: String,
    pub account_uuid: String,
    pub credentials: String,
    pub config: String,
}

fn which(bin: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| Path::new(d).join(bin)).find(|p| p.is_file())
}

pub fn run(backup_dir: &Path, email: Option<&str>, sso: bool, open_browser: bool) -> R<Option<SignIn>> {
    let claude = which("claude").ok_or_else(|| cserr!("SignInError", "'claude' was not found on PATH. Install Claude Code first."))?;
    let lock = FileLock::try_acquire(&backup_dir.join(".signin.lock"), 0.0).ok().flatten().ok_or_else(|| cserr!("SignInError", "Another cswap login is in progress. Finish or cancel it first."))?;
    let scratch = backup_dir.join("signin");
    let _ = fs::remove_dir_all(&scratch);
    if scratch.exists() {
        return Err(cserr!("SignInError", "Could not clear what an earlier sign-in left behind: {}. Remove it and retry.", scratch.display()));
    }
    fsutil::mkdir_private(&scratch).map_err(|e| cserr!("SignInError", "Could not create {}: {e}", scratch.display()))?;
    let mut cmd = Command::new(claude);
    cmd.args(["auth", "login"]);
    if let Some(e) = email {
        cmd.args(["--email", e]);
    }
    if sso {
        cmd.arg("--sso");
    }
    for k in DROPPED_ENV {
        cmd.env_remove(k);
    }
    cmd.env("CLAUDE_CONFIG_DIR", &scratch).env("ANTHROPIC_CONFIG_DIR", scratch.join("anthropic")).current_dir(&scratch);
    if !open_browser {
        cmd.env("BROWSER", "true");
    }
    let result = (|| {
        let status = cmd.status().map_err(|e| cserr!("SignInError", "Could not run claude: {e}"))?;
        if !status.success() {
            if status.code().is_none() {
                return Ok(None); // interrupted
            }
            return Err(cserr!("SignInError", "Claude Code's sign-in did not complete (exit {}). Nothing was changed.", status.code().unwrap_or(-1)));
        }
        read_sign_in(&scratch).map(Some)
    })();
    let _ = fs::remove_dir_all(&scratch);
    drop(lock);
    result
}

fn read_sign_in(scratch: &Path) -> R<SignIn> {
    let config = fsutil::read_json_object(&scratch.join(".claude.json"));
    let account = config.as_ref().and_then(|c| c.get("oauthAccount")).and_then(Value::as_object).cloned();
    let email = account.as_ref().and_then(|a| a.get("emailAddress")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let (Some(account), Some(email)) = (account, email) else {
        return Err(cserr!("SignInError", "Claude Code finished the sign-in without recording an account. Nothing was changed."));
    };
    let credentials = fs::read_to_string(scratch.join(".credentials.json")).unwrap_or_default();
    if !oauth::has_token_pair(&credentials) {
        return Err(cserr!("SignInError", "Claude Code finished the sign-in for {email} but stored no subscription login (a Console sign-in stores an API key instead). Nothing was changed."));
    }
    let s = |k: &str| account.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(SignIn {
        email,
        organization_uuid: s("organizationUuid"),
        organization_name: s("organizationName"),
        account_uuid: s("accountUuid"),
        credentials,
        config: crate::pyjson::dumps(&json!({"oauthAccount": account})),
    })
}
