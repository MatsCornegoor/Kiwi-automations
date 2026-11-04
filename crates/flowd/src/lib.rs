//! The flow daemon: fires schedules and polls, queues runs with concurrency
//! limits, and answers the CLI over a unix socket.

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use flow_core::automation::{self, Automation};
use flow_core::db::{new_run_id, Run, RunStatus};
use flow_core::schedule::{due, Due, Schedule};
use flow_runner::trigger::{collect, CollectOpts};
use flow_runner::{Env, RunRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{Mutex, Semaphore};

mod http;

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
pub(crate) struct Daemon {
    config_dir: PathBuf,
    state: Arc<Mutex<State>>,
    global: Arc<Semaphore>,
    projects: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    Ping,
    Status,
    /// Fire an automation now (like `flow automations run`, but in the daemon).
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

impl Daemon {
    pub(crate) fn env(&self) -> Result<Env> {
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
            let run = tokio::task::spawn_blocking(move || flow_runner::prepare(&env2, &req2)).await??;
            ids.push(run.id.clone());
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
            let env = env.clone();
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
                let res = tokio::task::spawn_blocking(move || flow_runner::execute(&env, &req, run)).await;
                match res {
                    Ok(Ok(r)) => tracing::info!(run = %r.id, status = r.status.as_str(), "run finished"),
                    Ok(Err(e)) => tracing::error!(run = %id, "run failed to record: {e:#}"),
                    Err(e) => tracing::error!(run = %id, "run panicked: {e}"),
                }
                me.state.lock().await.active.remove(&id);
                drop(permit);
            });
        }
        Ok(ids)
    }

    /// Collect requests for an automation (plugin fetch + dedupe) and dispatch.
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

    pub(crate) async fn handle(&self, req: Request) -> Value {
        match self.handle_inner(req).await {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
        }
    }

    async fn handle_inner(&self, req: Request) -> Result<Value> {
        Ok(match req {
            Request::Ping => json!({ "ok": true, "pid": std::process::id() }),
            Request::Status => {
                let st = self.state.lock().await;
                let mut active: Vec<&ActiveRun> = st.active.values().collect();
                active.sort_by_key(|a| a.since);
                json!({
                    "ok": true,
                    "pid": std::process::id(),
                    "started": st.started,
                    "max_concurrent_runs": st.max_concurrent_runs,
                    "active": active,
                    "automations": st.automations,
                    "load_errors": st.load_errors,
                })
            }
            Request::Trigger { automation, project, item, all } => {
                let env = self.env()?;
                let a = automation::find(&env.paths.automations_dir(), &automation)?;
                let opts = CollectOpts { ignore_dedupe: all, item, project, trigger: "manual".into() };
                let ids = self.fire(env, a, opts).await?;
                json!({ "ok": true, "runs": ids })
            }
            Request::Rerun { run } => {
                let env = self.env()?;
                let db = env.db()?;
                let prev = db.get_run(&run)?.with_context(|| format!("no run `{run}`"))?;
                let req = flow_runner::run::rerun_request(&env, &prev)?;
                let ids = self.dispatch(env, vec![req]).await?;
                json!({ "ok": true, "runs": ids })
            }
        })
    }
}

/// Run the daemon until SIGINT/SIGTERM.
pub async fn serve(config_dir: PathBuf) -> Result<()> {
    let env = Env::load(config_dir.clone())?;
    let interrupted = env.db()?.fail_interrupted()?;
    if interrupted > 0 {
        tracing::warn!("marked {interrupted} interrupted run(s) as failed");
    }
    let daemon = Daemon {
        config_dir,
        state: Arc::new(Mutex::new(State {
            started: Some(Local::now()),
            max_concurrent_runs: env.cfg.max_concurrent_runs,
            ..Default::default()
        })),
        global: Arc::new(Semaphore::new(env.cfg.max_concurrent_runs)),
        projects: Default::default(),
    };

    let socket = env.paths.socket();
    if socket.exists() {
        if request(&socket, &Request::Ping).is_ok() {
            anyhow::bail!("flowd is already running ({})", socket.display());
        }
        std::fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket).with_context(|| format!("binding {}", socket.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    }
    tracing::info!(socket = %socket.display(), max_concurrent_runs = env.cfg.max_concurrent_runs, "flowd started");

    // Socket server.
    let d = daemon.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let d = d.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                if let Ok(Some(line)) = lines.next_line().await {
                    let resp = match serde_json::from_str::<Request>(&line) {
                        Ok(req) => d.handle(req).await,
                        Err(e) => json!({ "ok": false, "error": format!("bad request: {e}") }),
                    };
                    let _ = w.write_all(format!("{resp}\n").as_bytes()).await;
                }
            });
        }
    });

    // Scheduler loop. Wall-clock based, so sleep/wake is handled by the
    // missed-run logic on the next tick.
    let d = daemon.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = d.tick().await {
                tracing::error!("tick failed: {e:#}");
            }
            tokio::time::sleep(TICK).await;
        }
    });

    if env.cfg.ui {
        let port = env.cfg.ui_port;
        let d = daemon.clone();
        tokio::spawn(async move {
            if let Err(e) = http::serve(d, port).await {
                tracing::error!("web UI failed: {e:#}");
            }
        });
    }

    shutdown_signal().await;
    tracing::info!("flowd stopping");
    let _ = std::fs::remove_file(&socket);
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
        .with_context(|| format!("connecting to flowd at {} (is it running? `flow install` or `flowd`)", socket.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    writeln!(stream, "{}", serde_json::to_string(req)?)?;
    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line)?;
    let v: Value = serde_json::from_str(&line).context("invalid response from flowd")?;
    if v["ok"] != true {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("flowd error"));
    }
    Ok(v)
}
