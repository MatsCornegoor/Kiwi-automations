//! Script actions: small programs in `~/.config/kiwi/scripts/` that
//! automations use as `script.<name>` steps in `on_start`, `on_success` and
//! `on_failure`, e.g. to post to Slack without building a connector.
//!
//! A script gets the run's template context as JSON on stdin (`item`,
//! `project`, `run`, `actions`, `automation`, `now`) plus `args`, the step's
//! rendered arguments. Its stdout is the step's result: JSON if it parses,
//! otherwise the text. A non-zero exit fails the step.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

/// The "connector" part of `script.<name>`; no connector may use this id.
pub const PREFIX: &str = "script";

/// How long a script may run.
pub const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize)]
pub struct Script {
    /// The file name without its extension: `script.<name>`.
    pub name: String,
    pub path: PathBuf,
    /// The first comment line, e.g. `# Post the PR link to Slack`.
    pub description: Option<String>,
}

/// Every script in `dir`, sorted by name.
pub fn list(dir: &Path) -> Vec<Script> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<Script> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            let description = std::fs::read_to_string(&p).ok().and_then(|t| description(&t));
            Some(Script { name, path: p, description })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The script called `name` (its file name, with or without extension).
pub fn find(dir: &Path, name: &str) -> Result<Script> {
    let all = list(dir);
    if let Some(s) = all.iter().find(|s| s.path.file_name().is_some_and(|n| n == name)) {
        return Ok(s.clone());
    }
    let hits: Vec<&Script> = all.iter().filter(|s| s.name == name).collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!(
            "no script `{name}` in {} (has: {})",
            dir.display(),
            if all.is_empty() { "none".into() } else { all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ") }
        ),
        many => bail!(
            "`{name}` matches several scripts ({}); remove one",
            many.iter().map(|s| s.path.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The first comment line after an optional shebang.
pub fn description(text: &str) -> Option<String> {
    text.lines()
        .skip_while(|l| l.starts_with("#!"))
        .map(str::trim)
        .find(|l| !l.is_empty())
        .and_then(|l| ["#", "//", "--"].iter().find_map(|c| l.strip_prefix(c)))
        .map(|l| l.trim_start_matches(['#', '/', '-']).trim().to_string())
        .filter(|l| !l.is_empty())
}

/// The interpreter for a file, by extension; `None` runs the file itself
/// (it needs a shebang and the executable bit).
pub fn interpreter(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "sh" => Some("sh"),
        "bash" => Some("bash"),
        "zsh" => Some("zsh"),
        "py" => Some("python3"),
        "js" | "mjs" | "cjs" => Some("node"),
        "rb" => Some("ruby"),
        _ => None,
    }
}

/// Run a script with `input` on stdin in `cwd`.
pub fn run(script: &Script, input: &Value, cwd: &Path, timeout: Duration) -> Result<Value> {
    // It runs in `cwd`, so a relative path would no longer resolve.
    let path = std::path::absolute(&script.path).unwrap_or_else(|_| script.path.clone());
    let mut cmd = match interpreter(&path) {
        Some(i) => {
            let mut c = Command::new(i);
            c.arg(&path);
            c
        }
        None => Command::new(&path),
    };
    let mut child = cmd
        .current_dir(cwd)
        .env("KIWI_SCRIPT", &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting script `{}` ({})", script.name, script.path.display()))?;
    {
        let mut stdin = child.stdin.take().context("script stdin")?;
        // A script that never reads stdin closes the pipe early; that's fine.
        let _ = serde_json::to_writer(&mut stdin, input);
        let _ = stdin.write_all(b"\n");
    }
    let mut stdout = child.stdout.take().context("script stdout")?;
    let mut stderr = child.stderr.take().context("script stderr")?;
    let out_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let status = match child.wait_timeout(timeout)? {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("script `{}` timed out after {}s", script.name, timeout.as_secs());
        }
    };
    let out = out_thread.join().unwrap_or_default();
    let err = err_thread.join().unwrap_or_default();
    if !status.success() {
        let why = if err.trim().is_empty() { out.trim() } else { err.trim() };
        bail!("script `{}` exited with {status}{}", script.name, if why.is_empty() { String::new() } else { format!(": {}", tail(why, 20)) });
    }
    Ok(output(&out))
}

/// Stdout as a result: all of it as JSON, else its last line as JSON, else text.
fn output(out: &str) -> Value {
    let text = out.trim();
    if text.is_empty() {
        return Value::Null;
    }
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return v;
    }
    if let Some(Ok(v)) = text.lines().last().map(|l| serde_json::from_str::<Value>(l.trim())) {
        if v.is_object() {
            return v;
        }
    }
    Value::String(text.to_string())
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn find_describe_and_run() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("greet.sh"), "#!/bin/sh\n# Say hello to the item\nread input\necho \"{\\\"got\\\": $input}\"\n").unwrap();
        std::fs::write(d.join("plain.py"), "# Print text\nimport sys, json\nd = json.load(sys.stdin)\nprint('hi', d['args']['who'])\n").unwrap();
        std::fs::write(d.join("fail.sh"), "echo nope >&2\nexit 3\n").unwrap();

        let all = list(d);
        assert_eq!(all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["fail", "greet", "plain"]);
        let greet = find(d, "greet").unwrap();
        assert_eq!(greet.description.as_deref(), Some("Say hello to the item"));
        assert_eq!(find(d, "greet.sh").unwrap().path, greet.path);
        assert!(find(d, "missing").unwrap_err().to_string().contains("has: fail, greet, plain"));

        let v = run(&greet, &json!({ "item": { "title": "x" } }), d, TIMEOUT).unwrap();
        assert_eq!(v["got"]["item"]["title"], "x");
        if which("python3") {
            let v = run(&find(d, "plain").unwrap(), &json!({ "args": { "who": "kiwi" } }), d, TIMEOUT).unwrap();
            assert_eq!(v, json!("hi kiwi"));
        }
        let e = run(&find(d, "fail").unwrap(), &json!({}), d, TIMEOUT).unwrap_err().to_string();
        assert!(e.contains("nope"), "{e}");
    }

    #[test]
    fn outputs() {
        assert_eq!(output(""), Value::Null);
        assert_eq!(output("{\"a\":1}\n"), json!({ "a": 1 }));
        assert_eq!(output("posting…\n{\"ok\":true}"), json!({ "ok": true }));
        assert_eq!(output("done"), json!("done"));
        assert_eq!(description("#!/usr/bin/env node\n// Post to Slack\n"), Some("Post to Slack".into()));
        assert_eq!(description("echo hi"), None);
    }

    fn which(name: &str) -> bool {
        crate::connector::which(name).is_some()
    }
}
