use crate::pretty;
use anyhow::{bail, Context, Result};
use kiwi_core::db::{Run, RunFilter, RunStatus};
use kiwi_runner::Env;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

#[derive(clap::Args)]
pub struct RunsArgs {
    /// Only failed runs.
    #[arg(long)]
    failed: bool,
    #[arg(long)]
    automation: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long, default_value_t = 20)]
    limit: usize,
    /// JSON output.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
pub struct LogsArgs {
    run: String,
    /// Keep following until the run finishes.
    #[arg(short, long)]
    follow: bool,
    /// Print the raw stream-json.
    #[arg(long)]
    raw: bool,
    /// Print the whole conversation as Markdown (also saved next to the logs).
    #[arg(long, conflicts_with_all = ["raw", "follow"])]
    transcript: bool,
}

pub fn print_runs(runs: &[Run]) {
    if runs.is_empty() {
        println!("no runs");
        return;
    }
    for r in runs {
        let mark = match r.status {
            RunStatus::Succeeded => "✓",
            RunStatus::Failed => "✗",
            RunStatus::Skipped => "–",
            RunStatus::Running => "▶",
            RunStatus::Queued => "…",
        };
        let dur = match (r.started_at, r.finished_at) {
            (Some(s), Some(f)) => format!("{}s", (f - s).num_seconds()),
            _ => String::new(),
        };
        println!(
            "{mark} {:<18} {:<11} {:<24} {:<14} {:>6} {:>7} {}{}",
            r.id,
            r.created_at.format("%m-%d %H:%M"),
            truncate(&r.automation, 24),
            truncate(&r.project, 14),
            dur,
            r.cost_usd.map(|c| format!("${c:.2}")).unwrap_or_default(),
            r.item_id.as_deref().map(|i| truncate(i, 30)).unwrap_or_default(),
            match (&r.status, &r.reason, r.changed) {
                (_, Some(reason), _) => format!("  {}", truncate(reason, 80)),
                (RunStatus::Succeeded, None, true) => "  changed".into(),
                _ => String::new(),
            },
        );
        if r.attempt > 1 || r.retry_at.is_some() {
            let mut parts = vec![];
            if let Some(p) = &r.retry_of {
                parts.push(format!("attempt {} (retry of {p})", r.attempt));
            }
            if let Some(at) = r.retry_at {
                parts.push(format!("retry at {}", at.format("%H:%M:%S")));
            }
            println!("    ↻ {}", parts.join(" · "));
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

pub fn list(config_dir: &Path, a: RunsArgs) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let runs = env.db()?.list_runs(&RunFilter {
        automation: a.automation,
        project: a.project,
        status: a.failed.then_some(RunStatus::Failed),
        limit: Some(a.limit),
    })?;
    if a.json {
        println!("{}", serde_json::to_string_pretty(&runs)?);
    } else {
        print_runs(&runs);
    }
    Ok(())
}

fn find_run(env: &Env, id: &str) -> Result<Run> {
    env.db()?.get_run(id)?.with_context(|| format!("no run `{id}`"))
}

/// Print a log file from `offset`, returning the new offset.
fn print_from(path: &Path, offset: u64, raw: bool, kiwi_log: bool) -> u64 {
    let Ok(mut f) = std::fs::File::open(path) else { return offset };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return offset;
    }
    let mut reader = BufReader::new(f);
    let mut pos = offset;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(n) => {
                if !line.ends_with('\n') {
                    break; // partial line; read it next time
                }
                pos += n as u64;
                let l = line.trim_end();
                if kiwi_log || raw {
                    println!("{l}");
                } else if let Some(s) = pretty::event(l) {
                    println!("{s}");
                }
            }
            Err(_) => break,
        }
    }
    pos
}

/// Stream a run's kiwi log and Claude log until it is finished.
pub fn follow_run<T>(env: &Env, id: &str, handle: Option<&std::thread::JoinHandle<T>>) -> Result<()> {
    let kiwi_log = kiwi_runner::run::kiwi_log_file(&env.paths, id);
    let claude_log = env.paths.log_file(id);
    let (mut a, mut b) = (0u64, 0u64);
    loop {
        a = print_from(&kiwi_log, a, false, true);
        b = print_from(&claude_log, b, false, false);
        let done = match handle {
            Some(h) => h.is_finished(),
            None => find_run(env, id).map(|r| r.status.is_final()).unwrap_or(true),
        };
        if done {
            print_from(&kiwi_log, a, false, true);
            print_from(&claude_log, b, false, false);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

pub fn logs(config_dir: &Path, a: LogsArgs) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let run = find_run(&env, &a.run)?;
    if a.transcript {
        let path = env.paths.transcript_file(&run.id);
        let claude_log = env.paths.log_file(&run.id);
        // Older runs have no saved transcript; render one from the log.
        let md = match std::fs::read_to_string(&path) {
            Ok(md) => md,
            Err(_) => {
                let log = std::fs::read_to_string(&claude_log).with_context(|| format!("run {} has no Claude log", run.id))?;
                let prompt = std::fs::read_to_string(env.paths.run_dir(&run.id).join("prompt.md")).unwrap_or_default();
                kiwi_runner::transcript::render(&format!("Run {} · {} · {}", run.id, run.automation, run.project), &prompt, &log)
            }
        };
        print!("{md}");
        return Ok(());
    }
    if a.follow {
        return follow_run::<()>(&env, &run.id, None);
    }
    if !a.raw {
        print_from(&kiwi_runner::run::kiwi_log_file(&env.paths, &run.id), 0, false, true);
        println!();
    }
    let claude_log = env.paths.log_file(&run.id);
    if claude_log.exists() {
        print_from(&claude_log, 0, a.raw, false);
    } else {
        println!("(no claude log)");
    }
    let stderr = env.paths.stderr_file(&run.id);
    if !a.raw {
        if let Ok(s) = std::fs::read_to_string(&stderr) {
            if !s.trim().is_empty() {
                println!("\nstderr:\n{}", s.trim());
            }
        }
        if let Some(r) = &run.result {
            println!("\nresult:\n{}", r.trim());
        }
    }
    Ok(())
}

pub fn rerun(config_dir: &Path, id: &str, here: bool) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let prev = find_run(&env, id)?;
    if prev.project == "-" {
        bail!("run {} was a missed schedule; use `kiwi automations run {}`", prev.id, prev.automation);
    }
    if !here {
        if let Ok(v) = kiwi_engine::request(&env.paths.socket(), &kiwi_engine::Request::Rerun { run: prev.id.clone() }) {
            for id in v["runs"].as_array().cloned().unwrap_or_default() {
                println!("queued {} (follow with `kiwi logs -f {}`)", id.as_str().unwrap_or("?"), id.as_str().unwrap_or("?"));
            }
            return Ok(());
        }
        eprintln!("kiwi is not running; running here");
    }
    let req = kiwi_runner::run::rerun_request(&env, &prev)?;
    env.db()?.cancel_retry(&prev.id, "retry replaced by a manual rerun")?;
    let run = kiwi_runner::prepare(&env, &req)?;
    println!("── run {} (rerun of {})", run.id, prev.id);
    let env2 = env.clone();
    let rid = run.id.clone();
    let h = std::thread::spawn(move || kiwi_runner::execute(&env2, &req, run));
    follow_run(&env, &rid, Some(&h))?;
    let run = h.join().map_err(|_| anyhow::anyhow!("run panicked"))??;
    println!("── {} {}", run.status.as_str(), run.id);
    Ok(())
}

pub fn open(config_dir: &Path, id: &str, orca: bool) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let run = find_run(&env, id)?;
    let wt = run.worktree.as_deref().context("this run has no worktree")?;
    if !Path::new(wt).exists() {
        bail!(
            "worktree {wt} was cleaned up{}",
            run.branch.as_deref().map(|b| format!("; the branch `{b}` is in {}", env.paths.mirror(&run.project).display())).unwrap_or_default()
        );
    }
    let status = if orca {
        std::process::Command::new("orca").args(["repo", "add", "--path", wt]).status().context("running `orca` (is Orca installed?)")?
    } else {
        let cmd = env.cfg.open_command.clone().unwrap_or_else(|| {
            if kiwi_core::connector::which("code").is_some() {
                "code".into()
            } else if cfg!(target_os = "macos") {
                "open".into()
            } else {
                "xdg-open".into()
            }
        });
        std::process::Command::new("sh").arg("-c").arg(format!("{cmd} \"$1\"")).arg("sh").arg(wt).status()?
    };
    if !status.success() {
        bail!("open command exited with {status}");
    }
    println!("{wt}");
    Ok(())
}
