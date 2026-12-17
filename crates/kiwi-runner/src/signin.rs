//! The Claude sign-in that runs use: recognising runs that failed because it
//! expired, checking it, and renewing it with `claude auth login`.
//!
//! Every command here gets the environment of a run ([`claude::base_env`]),
//! so it looks at the login runs use, not at another profile that happens to
//! be active where Kiwi was started (`CLAUDE_CONFIG_DIR`).

use crate::{claude, Env};
use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use kiwi_core::db::{Run, RunStatus};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

/// The reason recorded on runs that failed because Claude is signed out.
pub const REASON: &str = "Claude sign-in expired";

/// How long a started sign-in waits for the user to finish in the browser.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Whether a failed session's final message says Claude couldn't sign in.
pub fn is_sign_in_error(result: &str) -> bool {
    let r = result.trim_start();
    r.starts_with("Failed to authenticate") || r.starts_with("Not logged in") || r.starts_with("Invalid API key")
}

/// Whether this run failed because Claude is signed out. Also recognises
/// runs from before [`REASON`] was recorded.
pub fn failed_signed_out(run: &Run) -> bool {
    run.status == RunStatus::Failed
        && (run.reason.as_deref().is_some_and(|r| r.starts_with(REASON)) || run.result.as_deref().is_some_and(is_sign_in_error))
}

/// The runs worth redoing after signing in: the latest run of each automation,
/// project and item, where that one failed signed out. `runs` is newest first.
pub fn to_rerun(runs: &[Run]) -> Vec<&Run> {
    let mut seen = HashSet::new();
    runs.iter()
        .filter(|r| seen.insert((&r.automation, &r.project, &r.item_id)))
        .filter(|r| failed_signed_out(r) && r.retry_at.is_none())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub signed_in: bool,
    /// When the login ends and has to be renewed by hand, if Claude says so.
    pub expires_at: Option<DateTime<Local>>,
}

fn parse_status(json: &str) -> Result<Status> {
    let v: Value = serde_json::from_str(json).context("reading `claude auth status`")?;
    Ok(Status {
        signed_in: v["loggedIn"].as_bool().context("`claude auth status` has no `loggedIn`")?,
        expires_at: v["loginExpiresAt"].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.with_timezone(&Local)),
    })
}

fn command(env: &Env, args: &[&str]) -> Result<Command> {
    let bin = claude::find_claude(env.cfg.claude_bin.as_deref())?;
    let mut cmd = Command::new(&bin);
    cmd.args(args).env_clear().envs(claude::base_env(&bin, None)).current_dir(kiwi_core::paths::home());
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

/// Ask Claude Code whether it is signed in.
pub fn status(env: &Env) -> Result<Status> {
    let mut child = command(env, &["auth", "status"])?.spawn().context("starting claude")?;
    if child.wait_timeout(Duration::from_secs(30))?.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("`claude auth status` did not answer");
    }
    // Signed out exits with an error code but still prints the status.
    parse_status(&String::from_utf8_lossy(&child.wait_with_output()?.stdout))
}

/// A sign-in in progress: `claude auth login` has opened the browser and
/// waits for the user to approve.
#[derive(Clone)]
pub struct Login(Arc<Mutex<Child>>);

impl Login {
    pub fn start(env: &Env) -> Result<Login> {
        let child = command(env, &["auth", "login"])?.spawn().context("starting claude")?;
        Ok(Login(Arc::new(Mutex::new(child))))
    }

    /// Stop waiting for the browser.
    pub fn cancel(&self) {
        let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }

    /// Wait until the user is done, then check that it worked. Blocks; call
    /// from a worker thread.
    pub fn wait(&self, env: &Env) -> Result<Status> {
        let started = Instant::now();
        let exit = loop {
            // Lock briefly each time, so `cancel` can get in.
            if let Some(s) = self.0.lock().unwrap_or_else(|e| e.into_inner()).try_wait()? {
                break s;
            }
            if started.elapsed() > LOGIN_TIMEOUT {
                self.cancel();
                let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).wait();
                anyhow::bail!("the sign-in wasn't finished in the browser");
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        if !exit.success() {
            let mut err = String::new();
            if let Some(mut e) = self.0.lock().unwrap_or_else(|e| e.into_inner()).stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            anyhow::bail!("sign-in failed: {}", err.trim().lines().last().unwrap_or("Claude gave no reason"));
        }
        let status = status(env)?;
        anyhow::ensure!(status.signed_in, "Claude still reports being signed out");
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPIRED: &str = "Failed to authenticate: this login reached its time limit and cannot be renewed. Run `claude auth login` to sign in again";

    fn run(automation: &str, item: Option<&str>, status: RunStatus, result: &str) -> Run {
        let mut r = Run::new(format!("{automation}-{item:?}"), automation, "demo");
        r.item_id = item.map(String::from);
        r.status = status;
        r.result = Some(result.into());
        r
    }

    #[test]
    fn recognises_signed_out_runs() {
        assert!(failed_signed_out(&run("a", None, RunStatus::Failed, EXPIRED)));
        assert!(failed_signed_out(&run("a", None, RunStatus::Failed, "Not logged in · Please run /login")));
        // Claude writing about the error is not the error.
        assert!(!failed_signed_out(&run("a", None, RunStatus::Succeeded, EXPIRED)));
        assert!(!failed_signed_out(&run("a", None, RunStatus::Failed, "The test says: Failed to authenticate")));
        let mut r = run("a", None, RunStatus::Failed, "");
        r.reason = Some(format!("{REASON}; action errors: x"));
        assert!(failed_signed_out(&r));
    }

    #[test]
    fn reruns_each_item_once_and_skips_redone_ones() {
        let runs = [
            run("overview", None, RunStatus::Failed, EXPIRED),
            run("overview", None, RunStatus::Failed, EXPIRED),
            run("review", Some("76"), RunStatus::Failed, EXPIRED),
            run("review", Some("77"), RunStatus::Succeeded, "ok"),
            run("review", Some("77"), RunStatus::Failed, EXPIRED),
            run("fix", None, RunStatus::Failed, "tests fail"),
        ];
        let again: Vec<_> = to_rerun(&runs).iter().map(|r| (r.automation.as_str(), r.item_id.as_deref())).collect();
        assert_eq!(again, [("overview", None), ("review", Some("76"))]);
    }

    #[test]
    fn parses_status() {
        let s = parse_status(r#"{"loggedIn":true,"authMethod":"claude.ai","loginExpiresAt":"2027-01-05T13:57:03.681Z"}"#).unwrap();
        assert!(s.signed_in && s.expires_at.is_some());
        assert_eq!(parse_status(r#"{"loggedIn":false,"loginExpiresAt":null}"#).unwrap(), Status { signed_in: false, expires_at: None });
        assert!(parse_status("error").is_err());
    }

    #[cfg(unix)]
    fn fake_env(dir: &std::path::Path, login: &str) -> Env {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("claude");
        let script = format!(
            "#!/bin/sh\n[ -n \"$CLAUDE_CONFIG_DIR\" ] && exit 9\ncd '{}'\nif [ \"$2\" = login ]; then {login}; fi\n\
             if [ -f in ]; then echo '{{\"loggedIn\":true}}'; else echo '{{\"loggedIn\":false}}'; exit 1; fi\n",
            dir.display()
        );
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = dir.join("config");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("kiwi.toml"), format!("root = \"{}\"\nclaude_bin = \"{}\"\n", dir.join("root").display(), bin.display())).unwrap();
        Env::load(cfg).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn login_signs_in() {
        let dir = tempfile::tempdir().unwrap();
        let env = fake_env(dir.path(), "touch in; exit 0");
        assert!(!status(&env).unwrap().signed_in);
        assert!(Login::start(&env).unwrap().wait(&env).unwrap().signed_in);
    }

    #[cfg(unix)]
    #[test]
    fn login_failure_and_cancel_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let env = fake_env(dir.path(), "echo 'access denied' >&2; exit 1");
        let e = Login::start(&env).unwrap().wait(&env).unwrap_err();
        assert!(e.to_string().contains("access denied"), "{e}");

        let env = fake_env(dir.path(), "exec sleep 30");
        let login = Login::start(&env).unwrap();
        login.cancel();
        assert!(login.wait(&env).is_err());
    }
}
