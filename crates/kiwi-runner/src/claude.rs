//! Spawning headless Claude Code sessions.

use anyhow::{Context, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

#[derive(Debug, Clone)]
pub enum Session {
    New(String),
    Resume(String),
}

#[derive(Debug, Clone)]
pub struct Invocation {
    pub claude_bin: PathBuf,
    pub cwd: PathBuf,
    pub prompt: String,
    pub settings_file: PathBuf,
    pub mcp_file: Option<PathBuf>,
    /// Load the claude.ai connectors of the signed-in account (off: only
    /// `mcp_file` servers load, via `--strict-mcp-config`).
    pub claude_ai_connectors: bool,
    pub model: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub append_system_prompt: Option<String>,
    pub session: Session,
    /// Environment passed to Claude (everything else is cleared).
    pub env: Vec<(String, String)>,
    /// Optional wrapper, e.g. `sandbox-exec -f profile.sb`.
    pub wrapper: Option<(PathBuf, Vec<String>)>,
    pub timeout: Duration,
    /// Kill the session when it writes no output for this long.
    pub stall_timeout: Option<Duration>,
    pub log_file: PathBuf,
    pub stderr_file: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub exit_ok: bool,
    pub timed_out: bool,
    /// Killed because it produced no output for `stall_timeout`.
    pub stalled: bool,
    pub is_error: bool,
    pub session_id: Option<String>,
    pub cost_usd: Option<f64>,
    pub turns: Option<i64>,
    pub result: Option<String>,
    pub subtype: Option<String>,
    pub permission_denials: usize,
    pub stderr_tail: String,
}

impl Outcome {
    pub fn succeeded(&self) -> bool {
        self.exit_ok && !self.is_error && !self.timed_out && !self.stalled && self.result.is_some()
    }
}

impl Invocation {
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "-p".into(),
            self.prompt.clone(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--settings".into(),
            self.settings_file.to_string_lossy().into_owned(),
            // Keep personal (user-level) hooks, MCP servers and permission
            // defaults out of automated runs.
            "--setting-sources".into(),
            "project,local".into(),
            "--permission-mode".into(),
            "dontAsk".into(),
        ];
        if !self.claude_ai_connectors {
            a.push("--strict-mcp-config".into());
        }
        if let Some(m) = &self.mcp_file {
            a.push("--mcp-config".into());
            a.push(m.to_string_lossy().into_owned());
        }
        if let Some(m) = &self.model {
            a.push("--model".into());
            a.push(m.clone());
        }
        if let Some(b) = self.max_budget_usd {
            a.push("--max-budget-usd".into());
            a.push(format!("{b}"));
        }
        if let Some(s) = &self.append_system_prompt {
            a.push("--append-system-prompt".into());
            a.push(s.clone());
        }
        match &self.session {
            Session::New(id) => {
                a.push("--session-id".into());
                a.push(id.clone());
            }
            Session::Resume(id) => {
                a.push("--resume".into());
                a.push(id.clone());
            }
        }
        a
    }

    /// Run Claude, streaming stdout (stream-json) to the log file.
    pub fn run(&self) -> Result<Outcome> {
        let (program, mut args) = match &self.wrapper {
            Some((w, wargs)) => {
                let mut a = wargs.clone();
                a.push(self.claude_bin.to_string_lossy().into_owned());
                (w.clone(), a)
            }
            None => (self.claude_bin.clone(), vec![]),
        };
        args.extend(self.args());

        let mut cmd = Command::new(&program);
        cmd.args(&args).current_dir(&self.cwd).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(
            std::fs::File::create(&self.stderr_file)
                .with_context(|| format!("creating {}", self.stderr_file.display()))?,
        );
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().with_context(|| format!("starting {}", program.display()))?;

        let stdout = child.stdout.take().context("claude stdout")?;
        let log_path = self.log_file.clone();
        let started = Instant::now();
        let last_output = Arc::new(Mutex::new(started));
        let last = last_output.clone();
        let reader = std::thread::spawn(move || -> Outcome {
            let mut out = Outcome::default();
            let mut log = std::fs::File::create(&log_path).ok();
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                *last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                if let Some(f) = log.as_mut() {
                    let _ = writeln!(f, "{line}");
                    let _ = f.flush();
                }
                parse_event(&line, &mut out);
            }
            out
        });

        // Wait in short steps so a silent session can be stopped early.
        let mut stalled = false;
        let status = loop {
            let elapsed = started.elapsed();
            if elapsed >= self.timeout {
                break None;
            }
            let step = (self.timeout - elapsed).min(Duration::from_secs(1));
            if let Some(s) = child.wait_timeout(step)? {
                break Some(s);
            }
            if let Some(limit) = self.stall_timeout {
                let idle = last_output.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
                if idle >= limit {
                    stalled = true;
                    break None;
                }
            }
        };
        if status.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut out = reader.join().unwrap_or_default();
        out.stalled = stalled;
        out.timed_out = status.is_none() && !stalled;
        out.exit_ok = status.is_some_and(|s| s.success());
        out.stderr_tail = tail(&self.stderr_file, 2000);
        Ok(out)
    }
}

/// Fold one stream-json event into the outcome.
pub fn parse_event(line: &str, out: &mut Outcome) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if let Some(s) = v["session_id"].as_str() {
        out.session_id = Some(s.to_string());
    }
    if v["type"] == "result" {
        out.subtype = v["subtype"].as_str().map(String::from);
        out.is_error = v["is_error"].as_bool().unwrap_or(false);
        out.cost_usd = v["total_cost_usd"].as_f64();
        out.turns = v["num_turns"].as_i64();
        out.result = v["result"].as_str().map(String::from).or_else(|| out.subtype.clone());
        out.permission_denials = v["permission_denials"].as_array().map(|a| a.len()).unwrap_or(0);
    }
}

fn tail(path: &Path, max: usize) -> String {
    let s = std::fs::read_to_string(path).unwrap_or_default();
    let start = s.len().saturating_sub(max);
    let start = (start..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
    s[start..].trim().to_string()
}

/// A random UUID v4 for `--session-id`.
pub fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut b);
    } else {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        b.copy_from_slice(&n.to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Locate the claude binary.
pub fn find_claude(configured: Option<&str>) -> Result<PathBuf> {
    if let Some(c) = configured {
        let p = kiwi_core::paths::expand(c);
        if p.is_file() {
            return Ok(p);
        }
        anyhow::bail!("claude_bin `{c}` not found");
    }
    if let Some(p) = kiwi_core::connector::which("claude") {
        return Ok(p);
    }
    for c in ["~/.local/bin/claude", "~/.claude/local/claude", "/opt/homebrew/bin/claude", "/usr/local/bin/claude"] {
        let p = kiwi_core::paths::expand(c);
        if p.is_file() {
            return Ok(p);
        }
    }
    anyhow::bail!("`claude` not found; install Claude Code or set claude_bin in kiwi.toml")
}

/// The minimal environment for a run.
pub fn base_env(claude_bin: &Path, token: Option<String>) -> Vec<(String, String)> {
    let home = kiwi_core::paths::home();
    let mut path: Vec<String> = vec![];
    if let Some(d) = claude_bin.parent() {
        path.push(d.to_string_lossy().into_owned());
    }
    for d in ["~/.local/bin", "~/.cargo/bin", "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let d = kiwi_core::paths::expand(d).to_string_lossy().into_owned();
        if !path.contains(&d) {
            path.push(d);
        }
    }
    // Keep the user's PATH entries too so toolchains (nvm, pnpm, ...) resolve.
    if let Ok(p) = std::env::var("PATH") {
        for d in p.split(':') {
            if !d.is_empty() && !path.iter().any(|x| x == d) {
                path.push(d.to_string());
            }
        }
    }
    let mut env = vec![
        ("PATH".to_string(), path.join(":")),
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
        ("TERM".to_string(), "dumb".to_string()),
        ("KIWI_RUN".to_string(), "1".to_string()),
    ];
    for k in ["USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX"] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.to_string(), v));
        }
    }
    if let Some(t) = token {
        env.push(("CLAUDE_CODE_OAUTH_TOKEN".to_string(), t));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_result_event() {
        let mut o = Outcome::default();
        parse_event(r#"{"type":"system","subtype":"init","session_id":"abc"}"#, &mut o);
        parse_event("not json", &mut o);
        parse_event(
            r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.25,"num_turns":7,"result":"Done.","session_id":"abc","permission_denials":[{"tool_name":"Bash"}]}"#,
            &mut o,
        );
        o.exit_ok = true;
        assert_eq!(o.session_id.as_deref(), Some("abc"));
        assert_eq!(o.cost_usd, Some(0.25));
        assert_eq!(o.turns, Some(7));
        assert_eq!(o.permission_denials, 1);
        assert!(o.succeeded());
    }

    #[cfg(unix)]
    fn fake_claude(dir: &Path, script: &str) -> Invocation {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("claude");
        std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Invocation {
            claude_bin: bin,
            cwd: dir.into(),
            prompt: "hi".into(),
            settings_file: dir.join("s.json"),
            mcp_file: None,
            claude_ai_connectors: false,
            model: None,
            max_budget_usd: None,
            append_system_prompt: None,
            session: Session::New("u".into()),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            wrapper: None,
            timeout: Duration::from_secs(30),
            stall_timeout: Some(Duration::from_secs(2)),
            log_file: dir.join("log.jsonl"),
            stderr_file: dir.join("stderr"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn stops_a_silent_session() {
        let dir = tempfile::tempdir().unwrap();
        let inv = fake_claude(dir.path(), r#"echo '{"type":"system","subtype":"init","session_id":"s"}'; exec sleep 20"#);
        let t = Instant::now();
        let out = inv.run().unwrap();
        assert!(out.stalled && !out.timed_out && !out.succeeded());
        assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
        assert_eq!(out.session_id.as_deref(), Some("s"));
    }

    #[cfg(unix)]
    #[test]
    fn output_keeps_a_session_alive() {
        let dir = tempfile::tempdir().unwrap();
        let inv = fake_claude(
            dir.path(),
            r#"for i in 1 2 3 4; do echo '{"type":"system"}'; sleep 1; done
echo '{"type":"result","subtype":"success","is_error":false,"result":"ok"}'"#,
        );
        let out = inv.run().unwrap();
        assert!(!out.stalled && out.succeeded(), "{out:?}");
    }

    #[test]
    fn uuid_shape() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_ne!(u, uuid_v4());
    }

    #[test]
    fn args_include_isolation_flags() {
        let inv = Invocation {
            claude_bin: "claude".into(),
            cwd: "/tmp".into(),
            prompt: "hi".into(),
            settings_file: "/r/settings.json".into(),
            mcp_file: Some("/r/mcp.json".into()),
            claude_ai_connectors: false,
            model: Some("sonnet".into()),
            max_budget_usd: Some(1.5),
            append_system_prompt: None,
            session: Session::New("u".into()),
            env: vec![],
            wrapper: None,
            timeout: Duration::from_secs(1),
            stall_timeout: None,
            log_file: "/tmp/x".into(),
            stderr_file: "/tmp/y".into(),
        };
        let a = inv.args().join(" ");
        for needle in [
            "--settings /r/settings.json",
            "--setting-sources project,local",
            "--strict-mcp-config",
            "--mcp-config /r/mcp.json",
            "--permission-mode dontAsk",
            "--max-budget-usd 1.5",
            "--session-id u",
        ] {
            assert!(a.contains(needle), "missing {needle} in {a}");
        }
        assert!(!a.contains("dangerously"));
    }
}
