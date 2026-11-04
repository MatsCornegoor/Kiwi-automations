//! Background service management, status and doctor.

use anyhow::{bail, Context, Result};
use flow_core::automation;
use flow_core::db::RunFilter;
use flow_core::plugin::which;
use flow_runner::Env;
use std::path::{Path, PathBuf};
use std::process::Command;

const LABEL: &str = "dev.flow.flowd";

fn flowd_bin() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let sibling = exe.parent().map(|d| d.join("flowd"));
    if let Some(s) = sibling.filter(|p| p.is_file()) {
        return Ok(s);
    }
    which("flowd").context("`flowd` not found next to `flow` or on PATH (cargo install --path crates/flowd)")
}

fn plist_path() -> PathBuf {
    flow_core::paths::home().join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

fn systemd_path() -> PathBuf {
    flow_core::paths::home().join(".config/systemd/user/flowd.service")
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn plist(flowd: &Path, config_dir: &Path, log: &Path, path_env: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>--config-dir</string>
    <string>{}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>30</integer>
  <key>StandardOutPath</key><string>{}</string>
  <key>StandardErrorPath</key><string>{}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>{}</string>
  </dict>
</dict>
</plist>
"#,
        xml(&flowd.to_string_lossy()),
        xml(&config_dir.to_string_lossy()),
        xml(&log.to_string_lossy()),
        xml(&log.to_string_lossy()),
        xml(path_env)
    )
}

fn uid() -> Result<String> {
    let out = Command::new("id").arg("-u").output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn install(config_dir: &Path) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let flowd = flowd_bin()?;
    let log = env.paths.logs_dir().join("flowd.log");
    let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    if cfg!(target_os = "macos") {
        let p = plist_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, plist(&flowd, config_dir, &log, &path_env))?;
        let domain = format!("gui/{}", uid()?);
        let _ = Command::new("launchctl").args(["bootout", &format!("{domain}/{LABEL}")]).output();
        let out = Command::new("launchctl").args(["bootstrap", &domain]).arg(&p).output()?;
        if !out.status.success() {
            bail!("launchctl bootstrap failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        println!("installed {} (runs while you are logged in)", p.display());
    } else {
        let p = systemd_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(
            &p,
            format!(
                "[Unit]\nDescription=flow automation daemon\n\n[Service]\nExecStart={} --config-dir {}\nRestart=always\nRestartSec=30\nEnvironment=PATH={}\n\n[Install]\nWantedBy=default.target\n",
                flowd.display(),
                config_dir.display(),
                path_env
            ),
        )?;
        for args in [vec!["--user", "daemon-reload"], vec!["--user", "enable", "--now", "flowd.service"]] {
            let ok = Command::new("systemctl").args(&args).status()?;
            if !ok.success() {
                bail!("systemctl {} failed", args.join(" "));
            }
        }
        println!("installed {}", p.display());
    }
    println!("daemon log: {}", log.display());
    Ok(())
}

pub fn uninstall() -> Result<()> {
    if cfg!(target_os = "macos") {
        let p = plist_path();
        let _ = Command::new("launchctl").args(["bootout", &format!("gui/{}/{LABEL}", uid()?)]).output();
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
        println!("removed {}", p.display());
    } else {
        let _ = Command::new("systemctl").args(["--user", "disable", "--now", "flowd.service"]).status();
        let p = systemd_path();
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
        println!("removed {}", p.display());
    }
    Ok(())
}

pub fn ui_url(env: &Env) -> String {
    format!("http://127.0.0.1:{}", env.cfg.ui_port)
}

fn open_url(url: &str) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = Command::new(opener).arg(url).status();
}

pub fn open_ui(config_dir: &Path) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    if !env.cfg.ui {
        bail!("the web UI is disabled (ui = false in flow.toml)");
    }
    flowd::request(&env.paths.socket(), &flowd::Request::Ping).context("flowd is not running; start it with `flow up` or `flow install`")?;
    let url = ui_url(&env);
    println!("{url}");
    open_url(&url);
    Ok(())
}

/// One command: init if needed, doctor, then the daemon + UI in the foreground.
pub fn up(config_dir: &Path, no_check: bool, open: bool) -> Result<()> {
    if !config_dir.join("flow.toml").exists() {
        crate::init::run(config_dir, false)?;
        println!();
    }
    if !no_check {
        if let Err(e) = doctor(config_dir) {
            eprintln!("\nwarning: {e:#} — starting anyway (use --no-check to skip)\n");
        }
        println!();
    }
    let env = Env::load(config_dir.to_path_buf())?;
    if flowd::request(&env.paths.socket(), &flowd::Request::Ping).is_ok() {
        bail!("flowd is already running (background service?) — `flow status`, or `flow uninstall` to stop it");
    }
    if env.cfg.ui {
        let url = ui_url(&env);
        println!("flow is up → {url}   (Ctrl-C to stop)\n");
        if open {
            let u = url.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                open_url(&u);
            });
        }
    } else {
        println!("flow is up (UI disabled)   (Ctrl-C to stop)\n");
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(flowd::serve(config_dir.to_path_buf()))
}

fn fmt_time(v: &serde_json::Value) -> String {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Local).format("%a %m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".into())
}

pub fn status(config_dir: &Path) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    match flowd::request(&env.paths.socket(), &flowd::Request::Status) {
        Ok(v) => {
            println!(
                "flowd: running (pid {}, since {}, max {} concurrent)",
                v["pid"],
                fmt_time(&v["started"]),
                v["max_concurrent_runs"]
            );
            if env.cfg.ui {
                println!("ui:    {}", ui_url(&env));
            }
            let active = v["active"].as_array().cloned().unwrap_or_default();
            if !active.is_empty() {
                println!("\nactive runs:");
                for a in active {
                    println!(
                        "  {} {:<8} {} · {} (since {})",
                        a["id"].as_str().unwrap_or(""),
                        a["state"].as_str().unwrap_or(""),
                        a["automation"].as_str().unwrap_or(""),
                        a["project"].as_str().unwrap_or(""),
                        fmt_time(&a["since"])
                    );
                }
            }
            println!("\nautomations:");
            for a in v["automations"].as_array().cloned().unwrap_or_default() {
                println!(
                    "  {} {:<28} {:<36} next: {}{}",
                    if a["enabled"] == true { "●" } else { "○" },
                    a["name"].as_str().unwrap_or(""),
                    a["trigger"].as_str().unwrap_or(""),
                    if a["enabled"] == true { fmt_time(&a["next"]) } else { "disabled".into() },
                    a["error"].as_str().map(|e| format!("\n      ✗ {e}")).unwrap_or_default()
                );
            }
            for e in v["load_errors"].as_array().cloned().unwrap_or_default() {
                println!("  ✗ {}", e.as_str().unwrap_or(""));
            }
        }
        Err(_) => {
            println!("flowd: not running (start with `flow install`, or run `flowd` in a terminal)");
        }
    }
    let runs = env.db()?.list_runs(&RunFilter { limit: Some(5), ..Default::default() })?;
    if !runs.is_empty() {
        println!("\nrecent runs:");
        crate::runs::print_runs(&runs);
    }
    Ok(())
}

fn check(label: &str, r: Result<String>) -> bool {
    match r {
        Ok(s) => {
            println!("✓ {label}{}", if s.is_empty() { String::new() } else { format!(": {s}") });
            true
        }
        Err(e) => {
            println!("✗ {label}: {e:#}");
            false
        }
    }
}

fn version(cmd: &Path, arg: &str) -> Result<String> {
    let out = Command::new(cmd).arg(arg).output()?;
    Ok(String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_string())
}

pub fn doctor(config_dir: &Path) -> Result<()> {
    let mut ok = true;
    let env = match Env::load(config_dir.to_path_buf()) {
        Ok(e) => {
            println!("✓ config: {}", e.paths.config_file().display());
            e
        }
        Err(e) => {
            println!("✗ config: {e:#}");
            bail!("fix the config first");
        }
    };
    println!("  root: {}", env.paths.root.display());
    ok &= check("git", version(Path::new("git"), "--version"));
    ok &= check(
        "claude",
        flow_runner::claude::find_claude(env.cfg.claude_bin.as_deref()).and_then(|p| Ok(format!("{} ({})", version(&p, "--version")?, p.display()))),
    );
    if cfg!(target_os = "macos") {
        ok &= check(
            "sandbox (Seatbelt)",
            if Path::new("/usr/bin/sandbox-exec").exists() { Ok("sandbox-exec available".into()) } else { Err(anyhow::anyhow!("/usr/bin/sandbox-exec missing")) },
        );
    } else {
        ok &= check(
            "sandbox (bubblewrap)",
            which("bwrap").map(|p| p.display().to_string()).context("install bubblewrap and socat"),
        );
    }
    if let Some(t) = &env.cfg.claude_token {
        ok &= check("claude_token", flow_core::secret::resolve(t).map(|_| "resolved".into()));
    }

    println!("\nprojects:");
    if env.cfg.projects.is_empty() {
        println!("  (none — add [projects.<name>] to flow.toml)");
    }
    for (name, p) in &env.cfg.projects {
        let r = p.source().and_then(|src| {
            let out = Command::new("git")
                .args(["ls-remote", "--heads", &src, &p.base])
                .env("GIT_TERMINAL_PROMPT", "0")
                .output()?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            if String::from_utf8_lossy(&out.stdout).trim().is_empty() {
                bail!("base branch `{}` not found in {src}", p.base);
            }
            Ok(format!("{src} ({})", p.base))
        });
        ok &= check(&format!("  {name}"), r);
    }

    println!("\nplugins:");
    for p in &env.registry.plugins {
        ok &= check(&format!("  {}", p.id()), p.ping().map(|v| format!("protocol {v}")));
    }
    for (d, e) in &env.registry.errors {
        ok = false;
        println!("✗   {}: {e}", d.display());
    }

    println!("\nautomations:");
    let (all, errors) = automation::load_all(&env.paths.automations_dir());
    for a in &all {
        let mut problems = vec![];
        for p in a.plugins() {
            if env.registry.get(&p).is_none() {
                problems.push(format!("plugin `{p}` not installed"));
            }
        }
        if a.meta.route.is_none() {
            for p in a.target_projects(&env.cfg, &serde_json::json!({})).unwrap_or_default() {
                if !env.cfg.projects.contains_key(&p) {
                    problems.push(format!("project `{p}` not in flow.toml"));
                }
            }
        }
        ok &= check(
            &format!("  {}", a.name),
            if problems.is_empty() { Ok(if a.meta.enabled { "enabled".into() } else { "disabled".into() }) } else { Err(anyhow::anyhow!(problems.join("; "))) },
        );
    }
    for (p, e) in errors {
        ok = false;
        println!("✗   {}: {e:#}", p.display());
    }

    println!();
    let daemon = flowd::request(&env.paths.socket(), &flowd::Request::Ping).is_ok();
    println!("{} flowd {}", if daemon { "✓" } else { "·" }, if daemon { "running" } else { "not running" });
    if !ok {
        bail!("some checks failed");
    }
    println!("\nall good — `flow selftest` verifies the isolation with real Claude sessions");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_is_valid() {
        let text = plist(Path::new("/opt/flow/flowd"), Path::new("/Users/me/.config/flow"), Path::new("/Users/me/.flow/logs/flowd.log"), "/usr/bin:/bin&x");
        assert!(text.contains("<string>/opt/flow/flowd</string>"));
        assert!(text.contains("/usr/bin:/bin&amp;x"));
        if cfg!(target_os = "macos") {
            let dir = std::env::temp_dir().join(format!("flow-plist-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("t.plist");
            std::fs::write(&f, &text).unwrap();
            let ok = Command::new("plutil").arg("-lint").arg(&f).status().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(ok.success());
        }
    }
}
