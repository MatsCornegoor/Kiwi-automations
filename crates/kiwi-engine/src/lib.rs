//! The kiwi engine: fires schedules and polls, queues runs with concurrency
//! limits, and answers the CLI over a unix socket. It runs inside the desktop
//! app (`kiwi-app`) or headless (`kiwi up`).

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use kiwi_core::automation::{self, Automation};
use kiwi_core::db::{new_run_id, Run, RunStatus};
use kiwi_core::schedule::{due, Due, Schedule};
use kiwi_runner::trigger::{collect, CollectOpts};
use kiwi_runner::{Env, RunRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{Mutex, Semaphore};

pub mod login;

pub const TICK: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveRun {
    pub id: String,
    pub automation: String,
    pub project: String,
    pub state: String,
    pub since: DateTime<Local>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationStatus {
    pub name: String,
    pub enabled: bool,
    pub trigger: String,
    pub next: Option<DateTime<Local>>,
    pub last_fired: Option<DateTime<Local>>,
    pub error: Option<String>,
}

/// A point-in-time view of the engine for the app and `kiwi status`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub pid: u32,
    pub started: Option<DateTime<Local>>,
    pub paused: bool,
    pub max_concurrent_runs: usize,
    pub active: Vec<ActiveRun>,
    pub automations: Vec<AutomationStatus>,
    pub load_errors: Vec<String>,
}

#[derive(Default)]
struct State {
    active: HashMap<String, ActiveRun>,
    automations: Vec<AutomationStatus>,
    load_errors: Vec<String>,
    started: Option<DateTime<Local>>,
    max_concurrent_runs: usize,
    /// Automations currently being collected (avoid overlapping polls).
    collecting: std::collections::HashSet<String>,
}

#[derive(Clone)]
struct Core {
    config_dir: PathBuf,
    paused: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    global: Arc<Semaphore>,
    projects: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    Ping,
    Status,
    /// Fire an automation now (like `kiwi automations run`, but in the daemon).
    Trigger {
        automation: String,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        item: Option<String>,
        #[serde(default)]
        all: bool,
    },
    /// Re-run a previous run.
    Rerun { run: String },
    /// Run an automation for one given item (a dashboard action).
    RunItem { automation: String, item: kiwi_connector_sdk::Item },
    /// Pause or resume scheduling (manual runs still work).
    Pause { paused: bool },
}

pub fn describe_trigger(a: &Automation) -> String {
    let t = &a.meta.trigger;
    let when = if let Some(p) = &t.poll {
        format!("poll {p}")
    } else if let Some(s) = &t.schedule {
        s.clone()
    } else {
        "manual".into()
    };
    match &t.source {
        Some(s) => format!("{s} · {when}"),
        None => when,
    }
}

impl Core {
    fn env(&self) -> Result<Env> {
        Env::load(self.config_dir.clone())
    }

    async fn project_lock(&self, project: &str) -> Arc<Mutex<()>> {
        let mut map = self.projects.lock().await;
        map.entry(project.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    }

    /// Queue requests: insert as queued, then run them respecting limits.
    async fn dispatch(&self, env: Env, requests: Vec<RunRequest>) -> Result<Vec<String>> {
        let mut ids = vec![];
        for req in requests {
            let env2 = env.clone();
            let req2 = req.clone();
            let run = tokio::task::spawn_blocking(move || kiwi_runner::prepare(&env2, &req2)).await??;
            ids.push(run.id.clone());
            self.spawn_run(env.clone(), req, run).await;
        }
        Ok(ids)
    }

    /// Start the retries that are due (see `Run::retry_at`). Retries live in
    /// the database, so they survive restarts.
    async fn start_due_retries(&self, env: &Env) -> Result<()> {
        let env2 = env.clone();
        let started = tokio::task::spawn_blocking(move || -> Result<Vec<(RunRequest, Run)>> {
            let db = env2.db()?;
            let mut out = vec![];
            for prev in db.due_retries(Local::now())? {
                let req = match kiwi_runner::run::rerun_request(&env2, &prev) {
                    Ok(mut r) if r.automation.meta.enabled => {
                        r.trigger = "retry".into();
                        r
                    }
                    Ok(_) => {
                        db.cancel_retry(&prev.id, "retry cancelled: automation is disabled")?;
                        continue;
                    }
                    Err(e) => {
                        db.cancel_retry(&prev.id, &format!("retry cancelled: {e:#}"))?;
                        continue;
                    }
                };
                tracing::info!(run = %prev.id, attempt = prev.attempt + 1, "retrying");
                let run = kiwi_runner::run::prepare_retry(&env2, &req, &prev)?;
                out.push((req, run));
            }
            Ok(out)
        })
        .await??;
        for (req, run) in started {
            self.spawn_run(env.clone(), req, run).await;
        }
        Ok(())
    }

    /// Track a prepared run and execute it once a slot and the project are free.
    async fn spawn_run(&self, env: Env, req: RunRequest, run: Run) {
        {
            let mut st = self.state.lock().await;
            st.active.insert(
                run.id.clone(),
                ActiveRun {
                    id: run.id.clone(),
                    automation: req.automation.name.clone(),
                    project: req.project.clone(),
                    state: "queued".into(),
                    since: Local::now(),
                },
            );
        }
        let me = self.clone();
        tokio::spawn(async move {
            let permit = me.global.clone().acquire_owned().await;
            let lock = me.project_lock(&req.project).await;
            let _guard = lock.lock().await;
            {
                let mut st = me.state.lock().await;
                if let Some(a) = st.active.get_mut(&run.id) {
                    a.state = "running".into();
                    a.since = Local::now();
                }
            }
            let id = run.id.clone();
            let res = tokio::task::spawn_blocking(move || kiwi_runner::execute(&env, &req, run)).await;
            match res {
                Ok(Ok(r)) => tracing::info!(run = %r.id, status = r.status.as_str(), "run finished"),
                Ok(Err(e)) => tracing::error!(run = %id, "run failed to record: {e:#}"),
                Err(e) => tracing::error!(run = %id, "run panicked: {e}"),
            }
            me.state.lock().await.active.remove(&id);
            drop(permit);
        });
    }

    /// Collect requests for an automation (connector fetch + dedupe) and dispatch.
    async fn fire(&self, env: Env, a: Automation, opts: CollectOpts) -> Result<Vec<String>> {
        {
            let mut st = self.state.lock().await;
            if !st.collecting.insert(a.name.clone()) {
                return Ok(vec![]);
            }
        }
        let name = a.name.clone();
        let env2 = env.clone();
        let res = tokio::task::spawn_blocking(move || -> Result<Vec<RunRequest>> {
            let db = env2.db()?;
            let r = collect(&env2, &db, &a, &opts);
            db.set_error(&a.name, r.as_ref().err().map(|e| format!("{e:#}")).as_deref())?;
            r
        })
        .await?;
        self.state.lock().await.collecting.remove(&name);
        let requests = res?;
        if !requests.is_empty() {
            tracing::info!(automation = %name, runs = requests.len(), "firing");
        }
        self.dispatch(env, requests).await
    }

    /// One scheduler pass.
    async fn tick(&self) -> Result<()> {
        let env = self.env()?;
        if !self.paused.load(Ordering::Relaxed) {
            if let Err(e) = self.start_due_retries(&env).await {
                tracing::error!("starting retries failed: {e:#}");
            }
        }
        let (automations, errors) = automation::load_all(&env.paths.automations_dir());
        let now = Local::now();
        let db = env.db()?;
        let mut statuses = vec![];
        for a in automations {
            let mut status = AutomationStatus {
                name: a.name.clone(),
                enabled: a.meta.enabled,
                trigger: describe_trigger(&a),
                next: None,
                last_fired: db.last_fired(&a.name)?,
                error: db.last_error(&a.name)?,
            };
            let Some(schedule) = a.schedule() else {
                statuses.push(status);
                continue;
            };
            if !a.meta.enabled {
                statuses.push(status);
                continue;
            }
            if self.paused.load(Ordering::Relaxed) {
                // Paused: show the next occurrence but don't fire. Missed
                // occurrences are handled by the grace window on resume.
                status.next = schedule.next_after(status.last_fired.unwrap_or(now));
                statuses.push(status);
                continue;
            }
            let last = match status.last_fired {
                Some(l) => l,
                None => {
                    // First sight: polls fire right away, schedules wait for
                    // their next occurrence.
                    if let Schedule::Every(d) = schedule {
                        now - d
                    } else {
                        db.set_last_fired(&a.name, now)?;
                        now
                    }
                }
            };
            match due(&schedule, last, now, a.grace()) {
                Due::NotYet(next) => status.next = Some(next),
                Due::Fire(at) => {
                    db.set_last_fired(&a.name, now)?;
                    status.last_fired = Some(now);
                    status.next = schedule.next_after(now);
                    let trigger = if a.meta.trigger.poll.is_some() { "poll" } else { "schedule" };
                    tracing::info!(automation = %a.name, occurrence = %at, "due");
                    let me = self.clone();
                    let env = env.clone();
                    tokio::spawn(async move {
                        let name = a.name.clone();
                        let opts = CollectOpts { trigger: trigger.into(), ..Default::default() };
                        if let Err(e) = me.fire(env, a, opts).await {
                            tracing::error!(automation = %name, "{e:#}");
                        }
                    });
                }
                Due::Missed(at) => {
                    db.set_last_fired(&a.name, now)?;
                    status.next = schedule.next_after(now);
                    tracing::warn!(automation = %a.name, occurrence = %at, "missed outside grace window; skipping");
                    let mut run = Run::new(new_run_id(), &a.name, "-");
                    run.status = RunStatus::Skipped;
                    run.reason = Some(format!("missed occurrence at {} (outside missed_run_grace)", at.format("%Y-%m-%d %H:%M")));
                    run.finished_at = Some(now);
                    db.insert_run(&run)?;
                }
            }
            statuses.push(status);
        }
        let mut st = self.state.lock().await;
        st.automations = statuses;
        st.load_errors = errors.iter().map(|(p, e)| format!("{}: {e:#}", p.display())).collect();
        Ok(())
    }

    async fn snapshot(&self) -> Snapshot {
        let st = self.state.lock().await;
        let mut active: Vec<ActiveRun> = st.active.values().cloned().collect();
        active.sort_by_key(|a| a.since);
        Snapshot {
            pid: std::process::id(),
            started: st.started,
            paused: self.paused.load(Ordering::Relaxed),
            max_concurrent_runs: st.max_concurrent_runs,
            active,
            automations: st.automations.clone(),
            load_errors: st.load_errors.clone(),
        }
    }

    async fn trigger(&self, automation: &str, opts: CollectOpts) -> Result<Vec<String>> {
        let env = self.env()?;
        let a = automation::find(&env.paths.automations_dir(), automation)?;
        let ids = self.fire(env, a, opts).await?;
        // Refresh statuses so the app sees the new state immediately.
        let _ = self.tick_status_only().await;
        Ok(ids)
    }

    async fn run_item(&self, automation: &str, item: kiwi_connector_sdk::Item) -> Result<Vec<String>> {
        let env = self.env()?;
        let a = automation::find(&env.paths.automations_dir(), automation)?;
        let reqs = kiwi_runner::trigger::requests_for_item(&env, &a, item, "action")?;
        let ids = self.dispatch(env, reqs).await?;
        let _ = self.tick_status_only().await;
        Ok(ids)
    }

    async fn rerun(&self, run: &str) -> Result<Vec<String>> {
        let env = self.env()?;
        let db = env.db()?;
        let prev = db.get_run(run)?.with_context(|| format!("no run `{run}`"))?;
        anyhow::ensure!(prev.project != "-", "run {} was a missed schedule; run the automation instead", prev.id);
        let req = kiwi_runner::run::rerun_request(&env, &prev)?;
        db.cancel_retry(&prev.id, "retry replaced by a manual rerun")?;
        self.dispatch(env, vec![req]).await
    }

    /// Recompute automation statuses without firing anything.
    async fn tick_status_only(&self) -> Result<()> {
        let was = self.paused.swap(true, Ordering::Relaxed);
        let r = self.tick().await;
        self.paused.store(was, Ordering::Relaxed);
        r
    }

    async fn handle(&self, req: Request) -> Value {
        match self.handle_inner(req).await {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
        }
    }

    async fn handle_inner(&self, req: Request) -> Result<Value> {
        Ok(match req {
            Request::Ping => json!({ "ok": true, "pid": std::process::id() }),
            Request::Status => {
                let mut v = serde_json::to_value(self.snapshot().await)?;
                v["ok"] = json!(true);
                v
            }
            Request::Trigger { automation, project, item, all } => {
                let opts = CollectOpts { ignore_dedupe: all, item, project, trigger: "manual".into() };
                json!({ "ok": true, "runs": self.trigger(&automation, opts).await? })
            }
            Request::Rerun { run } => json!({ "ok": true, "runs": self.rerun(&run).await? }),
            Request::RunItem { automation, item } => json!({ "ok": true, "runs": self.run_item(&automation, item).await? }),
            Request::Pause { paused } => {
                self.paused.store(paused, Ordering::Relaxed);
                json!({ "ok": true, "paused": paused })
            }
        })
    }
}

/// A running engine. Dropping it (or calling [`Engine::shutdown`]) stops
/// the scheduler and removes the control socket; runs in progress are marked
/// interrupted on the next start.
pub struct Engine {
    rt: tokio::runtime::Runtime,
    core: Core,
    socket: PathBuf,
    pub config_dir: PathBuf,
}

impl Engine {
    /// Start the scheduler and the control socket on a background runtime.
    pub fn start(config_dir: PathBuf) -> Result<Engine> {
        let env = Env::load(config_dir.clone())?;
        let socket = env.paths.socket();
        if socket.exists() {
            if request(&socket, &Request::Ping).is_ok() {
                anyhow::bail!("kiwi is already running (socket {})", socket.display());
            }
            std::fs::remove_file(&socket)?;
        }
        let interrupted = env.db()?.fail_interrupted()?;
        if interrupted > 0 {
            tracing::warn!("marked {interrupted} interrupted run(s) as failed");
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("kiwi-engine").build()?;
        let core = Core {
            config_dir: config_dir.clone(),
            paused: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(State {
                started: Some(Local::now()),
                max_concurrent_runs: env.cfg.max_concurrent_runs,
                ..Default::default()
            })),
            global: Arc::new(Semaphore::new(env.cfg.max_concurrent_runs)),
            projects: Default::default(),
        };

        let listener = {
            let _g = rt.enter();
            UnixListener::bind(&socket).with_context(|| format!("binding {}", socket.display()))?
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        }
        tracing::info!(socket = %socket.display(), max_concurrent_runs = env.cfg.max_concurrent_runs, "engine started");

        // Control socket (CLI).
        let c = core.clone();
        rt.spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { continue };
                let c = c.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut lines = BufReader::new(r).lines();
                    if let Ok(Some(line)) = lines.next_line().await {
                        let resp = match serde_json::from_str::<Request>(&line) {
                            Ok(req) => c.handle(req).await,
                            Err(e) => json!({ "ok": false, "error": format!("bad request: {e}") }),
                        };
                        let _ = w.write_all(format!("{resp}\n").as_bytes()).await;
                    }
                });
            }
        });

        // Scheduler loop. Wall-clock based, so sleep/wake is handled by the
        // missed-run logic on the next tick.
        let c = core.clone();
        rt.spawn(async move {
            loop {
                if let Err(e) = c.tick().await {
                    tracing::error!("tick failed: {e:#}");
                }
                tokio::time::sleep(TICK).await;
            }
        });

        Ok(Engine { rt, core, socket, config_dir })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.rt.block_on(self.core.snapshot())
    }

    /// Fire an automation now. Blocks while the source connector is fetched;
    /// call from a worker thread in UIs.
    pub fn trigger(&self, automation: &str, all: bool) -> Result<Vec<String>> {
        let opts = CollectOpts { ignore_dedupe: all, trigger: "manual".into(), ..Default::default() };
        self.rt.block_on(self.core.trigger(automation, opts))
    }

    pub fn rerun(&self, run: &str) -> Result<Vec<String>> {
        self.rt.block_on(self.core.rerun(run))
    }

    pub fn run_item(&self, automation: &str, item: kiwi_connector_sdk::Item) -> Result<Vec<String>> {
        self.rt.block_on(self.core.run_item(automation, item))
    }

    pub fn set_paused(&self, paused: bool) {
        self.core.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.core.paused.load(Ordering::Relaxed)
    }

    /// Recompute automation statuses now (after editing automations).
    pub fn refresh(&self) {
        let _ = self.rt.block_on(self.core.tick_status_only());
    }

    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// Run the engine headless until SIGINT/SIGTERM (`kiwi up`).
pub fn serve(config_dir: PathBuf) -> Result<()> {
    let engine = Engine::start(config_dir)?;
    engine.rt.block_on(shutdown_signal());
    tracing::info!("engine stopping");
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Synchronous client used by the CLI.
pub fn request(socket: &Path, req: &Request) -> Result<Value> {
    use std::io::{BufRead, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket)
        .with_context(|| format!("kiwi is not running (no socket at {}); open the Kiwi app or run `kiwi up`", socket.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    writeln!(stream, "{}", serde_json::to_string(req)?)?;
    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line)?;
    let v: Value = serde_json::from_str(&line).context("invalid response from kiwi")?;
    if v["ok"] != true {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("kiwi error"));
    }
    Ok(v)
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    /// A config with one project and an automation whose fake Claude
    /// always fails, retried once.
    fn setup(enabled: bool) -> (tempfile::TempDir, Core, Env) {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let up = base.join("up");
        std::fs::create_dir_all(&up).unwrap();
        git(&up, &["init", "-q", "-b", "main"]);
        std::fs::write(up.join("a"), "a").unwrap();
        git(&up, &["add", "."]);
        git(&up, &["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        let bin = base.join("claude");
        std::fs::write(&bin, "#!/bin/sh\necho '{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true}'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = base.join("config");
        std::fs::create_dir_all(cfg.join("automations")).unwrap();
        std::fs::write(
            cfg.join("kiwi.toml"),
            format!("root = \"{}\"\nnotify = false\nclaude_bin = \"{}\"\n[projects.demo]\npath = \"{}\"\n", base.join("root").display(), bin.display(), up.display()),
        )
        .unwrap();
        std::fs::write(
            cfg.join("automations/demo.md"),
            format!("---\nprojects: [demo]\ncleanup: delete\nretry: {{ max: 1, delay: 1s }}\nenabled: {enabled}\n---\nWork.\n"),
        )
        .unwrap();
        let env = Env::load(cfg.clone()).unwrap();
        let core = Core {
            config_dir: cfg,
            paused: Arc::new(AtomicBool::new(false)),
            state: Default::default(),
            global: Arc::new(Semaphore::new(2)),
            projects: Default::default(),
        };
        (dir, core, env)
    }

    fn failed_run(env: &Env) -> Run {
        let mut prev = Run::new(new_run_id(), "demo", "demo");
        prev.status = RunStatus::Failed;
        prev.retry_at = Some(Local::now() - chrono::Duration::seconds(1));
        env.db().unwrap().insert_run(&prev).unwrap();
        prev
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn due_retry_runs_once_and_the_last_attempt_stops() {
        let (_dir, core, env) = setup(true);
        let prev = failed_run(&env);
        core.start_due_retries(&env).await.unwrap();
        core.start_due_retries(&env).await.unwrap();
        for _ in 0..200 {
            if core.state.lock().await.active.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let db = env.db().unwrap();
        let retry = db.retried_by(&prev.id).unwrap().expect("retry started");
        assert_eq!(retry.attempt, 2);
        assert_eq!(retry.status, RunStatus::Failed);
        assert!(retry.retry_at.is_none(), "max: 1 means no third attempt");
        let all = db.list_runs(&Default::default()).unwrap();
        assert_eq!(all.len(), 2, "started exactly one retry");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn disabled_automation_cancels_the_retry() {
        let (_dir, core, env) = setup(false);
        let prev = failed_run(&env);
        core.start_due_retries(&env).await.unwrap();
        let got = env.db().unwrap().get_run(&prev.id).unwrap().unwrap();
        assert!(got.retry_at.is_none());
        assert!(got.reason.unwrap().contains("disabled"));
    }
}
