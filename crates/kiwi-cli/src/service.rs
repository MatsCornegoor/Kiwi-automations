//! Background service management, status and doctor.

use anyhow::{bail, Context, Result};
use kiwi_core::automation;
use kiwi_core::db::RunFilter;
use kiwi_core::connector::which;
use kiwi_runner::Env;
use std::path::Path;
use std::process::Command;
use kiwi_engine::login;

pub fn install(config_dir: &Path) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let log = env.paths.logs_dir().join("kiwi.log");
    let (program, args, what) = match login::find_app() {
        Some(app) => (app, vec!["--background".to_string()], "the Kiwi app (menu bar)"),
        None => {
            let exe = std::env::current_exe()?;
            (
                exe,
                vec!["--config-dir".into(), config_dir.to_string_lossy().into_owned(), "up".into(), "--no-check".into()],
                "headless `kiwi up` (no Kiwi app found)",
            )
        }
    };
    let p = login::install(&program, &args, &log, true)?;
    println!("kiwi now starts at login: {what}");
    println!("  {}", p.display());
    println!("  log: {}", log.display());
    Ok(())
}

pub fn uninstall() -> Result<()> {
    login::uninstall(true)?;
    println!("kiwi no longer starts at login");
    Ok(())
}

pub fn pause(config_dir: &Path, paused: bool) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    kiwi_engine::request(&env.paths.socket(), &kiwi_engine::Request::Pause { paused })?;
    println!("{}", if paused { "scheduling paused (manual runs still work)" } else { "scheduling resumed" });
    Ok(())
}

/// Headless: init if needed, doctor, then the engine in the foreground.
pub fn up(config_dir: &Path, no_check: bool) -> Result<()> {
    if !config_dir.join("kiwi.toml").exists() {
        crate::init::run(config_dir, false)?;
        println!();
    }
    if !no_check {
        if let Err(e) = doctor(config_dir) {
            eprintln!("\nwarning: {e:#} — starting anyway (use --no-check to skip)\n");
        }
        println!();
    }
    println!("kiwi is up (headless) — Ctrl-C to stop\n");
    kiwi_engine::serve(config_dir.to_path_buf())
}

fn fmt_time(v: &serde_json::Value) -> String {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Local).format("%a %m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".into())
}

pub fn status(config_dir: &Path) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    match kiwi_engine::request(&env.paths.socket(), &kiwi_engine::Request::Status) {
        Ok(v) => {
            println!(
                "kiwi: running (pid {}, since {}, max {} concurrent){}",
                v["pid"],
                fmt_time(&v["started"]),
                v["max_concurrent_runs"],
                if v["paused"] == true { " — scheduling PAUSED" } else { "" }
            );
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
            println!("kiwi: not running (open the Kiwi app, or `kiwi up` for headless)");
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
        kiwi_runner::claude::find_claude(env.cfg.claude_bin.as_deref()).and_then(|p| Ok(format!("{} ({})", version(&p, "--version")?, p.display()))),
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
        ok &= check("claude_token", kiwi_core::secret::resolve(t).map(|_| "resolved".into()));
    }

    println!("\nprojects:");
    if env.cfg.projects.is_empty() {
        println!("  (none — add [projects.<name>] to kiwi.toml)");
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

    println!("\nconnectors:");
    for p in &env.registry.connectors {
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
        for p in a.connectors() {
            if env.registry.get(&p).is_none() {
                problems.push(format!("connector `{p}` not installed"));
            }
        }
        for s in a.scripts() {
            if let Err(e) = kiwi_core::scripts::find(&env.paths.scripts_dir(), &s) {
                problems.push(format!("{e:#}"));
            }
        }
        let named = match &a.meta.route {
            Some(r) => r.projects(),
            None => a.target_projects(&env.cfg, &serde_json::json!({})).unwrap_or_default(),
        };
        {
            for p in named {
                if !env.cfg.projects.contains_key(&p) {
                    problems.push(format!("project `{p}` not in kiwi.toml"));
                }
            }
        }
        let fields = kiwi_core::connector::check_automation(a, &env.registry);
        problems.extend(fields.errors);
        for w in &fields.warnings {
            println!("    ! {}: {w}", a.name);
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
    let running = kiwi_engine::request(&env.paths.socket(), &kiwi_engine::Request::Ping).is_ok();
    println!("{} engine {}", if running { "✓" } else { "·" }, if running { "running" } else { "not running" });
    println!("{} start at login {}", if login::is_installed() { "✓" } else { "·" }, if login::is_installed() { "on" } else { "off" });
    if !ok {
        bail!("some checks failed");
    }
    println!("\nall good — `kiwi selftest` verifies the isolation with real Claude sessions");
    Ok(())
}

