//! Local web UI + JSON API, served by flowd on 127.0.0.1.
//!
//! Safety: the server binds to loopback only, rejects requests whose `Host`
//! isn't localhost (DNS rebinding), and every mutating request must carry the
//! per-process token embedded in the page (`X-Flow-Token`). Other websites can
//! neither read the page (no CORS) nor send that header cross-origin.

use crate::{describe_trigger, Daemon, Request};
use anyhow::{Context, Result};
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, Method, Request as HttpRequest, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use flow_core::automation::{self, Automation};
use flow_core::db::{RunFilter, RunStatus};
use flow_core::plugin::Registry;
use flow_runner::Env;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const INDEX_HTML: &str = include_str!("../ui/index.html");

struct App {
    daemon: Daemon,
    token: String,
    port: u16,
}

type S = State<Arc<App>>;

struct ApiError(anyhow::Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{:#}", self.0) }))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(e.into())
    }
}

type ApiResult = std::result::Result<Json<Value>, ApiError>;

/// Run blocking work (SQLite, git, plugin processes) off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.context("task panicked")?
}

fn token() -> String {
    flow_runner::claude::uuid_v4().replace('-', "")
}

pub async fn serve(daemon: Daemon, port: u16) -> Result<()> {
    let app = Arc::new(App { daemon, token: token(), port });
    let router = Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/automations", get(automations))
        .route("/api/automations/:name", get(automation_detail).put(save_automation).delete(delete_automation))
        .route("/api/automations/:name/run", post(run_automation))
        .route("/api/automations/:name/enabled", post(set_enabled))
        .route("/api/template", get(template))
        .route("/api/runs", get(runs))
        .route("/api/runs/:id", get(run_detail))
        .route("/api/runs/:id/events", get(run_events))
        .route("/api/runs/:id/rerun", post(rerun))
        .route("/api/runs/:id/open", post(open_run))
        .route("/api/plugins", get(plugins))
        .route("/api/projects", get(projects))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("binding 127.0.0.1:{port} (set ui_port in flow.toml)"))?;
    tracing::info!("web UI on http://127.0.0.1:{port}");
    axum::serve(listener, router).await?;
    Ok(())
}

async fn guard(State(app): S, req: HttpRequest<Body>, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let ok_host = host == format!("127.0.0.1:{}", app.port) || host == format!("localhost:{}", app.port);
    if !ok_host {
        return (StatusCode::FORBIDDEN, "flow: bad host").into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        let tok = req.headers().get("x-flow-token").and_then(|h| h.to_str().ok()).unwrap_or("");
        if tok != app.token {
            return (StatusCode::FORBIDDEN, "flow: missing or invalid token").into_response();
        }
    }
    next.run(req).await
}

async fn index(State(app): S) -> impl IntoResponse {
    // FLOW_UI_DIR serves the page from disk (dev builds: edit and reload).
    let html = match std::env::var("FLOW_UI_DIR") {
        Ok(dir) => std::fs::read_to_string(Path::new(&dir).join("index.html")).unwrap_or_else(|e| format!("FLOW_UI_DIR: {e}")),
        Err(_) => INDEX_HTML.to_string(),
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert("x-frame-options", "DENY".parse().unwrap());
    (headers, Html(html.replace("__FLOW_TOKEN__", &app.token)))
}

async fn status(State(app): S) -> ApiResult {
    let mut v = app.daemon.handle(Request::Status).await;
    let env = app.daemon.env()?;
    v["root"] = json!(env.paths.root);
    v["config_dir"] = json!(env.paths.config_dir);
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    v["dev"] = json!(std::env::var("FLOW_DEV").is_ok());
    Ok(Json(v))
}

fn summary(env: &Env, a: &Automation, db: &flow_core::Db) -> Result<Value> {
    let last = db.list_runs(&RunFilter { automation: Some(a.name.clone()), limit: Some(1), ..Default::default() })?;
    let projects = if let Some(r) = &a.meta.route {
        vec![format!("route: {r}")]
    } else {
        a.target_projects(&env.cfg, &json!({ "item": {} })).unwrap_or_default()
    };
    let next = if a.meta.enabled { a.schedule().and_then(|s| s.next_after(chrono::Local::now())) } else { None };
    Ok(json!({
        "name": a.name,
        "description": a.meta.description,
        "enabled": a.meta.enabled,
        "trigger": describe_trigger(a),
        "source": a.meta.trigger.source,
        "next": next,
        "projects": projects,
        "plugins": a.plugins(),
        "skill": a.meta.skill,
        "model": a.meta.claude.model,
        "isolation": a.meta.isolation,
        "push": a.meta.push,
        "last_run": last.first(),
        "last_fired": db.last_fired(&a.name)?,
        "error": db.last_error(&a.name)?,
    }))
}

async fn automations(State(app): S) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let (all, errors) = automation::load_all(&env.paths.automations_dir());
        let db = env.db()?;
        let list: Vec<Value> = all.iter().map(|a| summary(&env, a, &db)).collect::<Result<_>>()?;
        Ok(json!({
            "automations": list,
            "errors": errors.iter().map(|(p, e)| json!({ "file": p, "error": format!("{e:#}") })).collect::<Vec<_>>(),
        }))
    })
    .await?;
    Ok(Json(v))
}

fn automation_path(env: &Env, name: &str) -> Result<PathBuf> {
    anyhow::ensure!(flow_core::config::is_valid_name(name), "invalid automation name");
    Ok(env.paths.automations_dir().join(format!("{name}.md")))
}

async fn automation_detail(State(app): S, UrlPath(name): UrlPath<String>) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let path = match automation::find(&env.paths.automations_dir(), &name) {
            Ok(a) => a.path,
            Err(_) => automation_path(&env, &name)?,
        };
        let text = std::fs::read_to_string(&path).with_context(|| format!("no automation `{name}`"))?;
        let db = env.db()?;
        let (parsed, parse_error) = match Automation::parse(&path, &text) {
            Ok(a) => (Some(summary(&env, &a, &db)?), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        let runs = db.list_runs(&RunFilter { automation: Some(name.clone()), limit: Some(25), ..Default::default() })?;
        Ok(json!({
            "name": name,
            "file": path,
            "text": text,
            "summary": parsed,
            "parse_error": parse_error,
            "seen": db.seen_count(&name)?,
            "runs": runs,
        }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SaveBody {
    text: String,
}

async fn save_automation(State(app): S, UrlPath(name): UrlPath<String>, Json(body): Json<SaveBody>) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let path = match automation::find(&env.paths.automations_dir(), &name) {
            Ok(a) => a.path,
            Err(_) => automation_path(&env, &name)?,
        };
        let a = Automation::parse(&path, &body.text)?;
        for p in a.plugins() {
            env.registry.require(&p)?;
        }
        std::fs::write(&path, &body.text)?;
        Ok(json!({ "ok": true, "name": a.name }))
    })
    .await?;
    Ok(Json(v))
}

async fn delete_automation(State(app): S, UrlPath(name): UrlPath<String>) -> ApiResult {
    let env = app.daemon.env()?;
    blocking(move || {
        let a = automation::find(&env.paths.automations_dir(), &name)?;
        std::fs::remove_file(&a.path)?;
        env.db()?.forget_automation(&a.name)?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
struct RunBody {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    project: Option<String>,
}

async fn run_automation(State(app): S, UrlPath(name): UrlPath<String>, body: Option<Json<RunBody>>) -> ApiResult {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let v = app.daemon.handle(Request::Trigger { automation: name, project: b.project, item: None, all: b.all }).await;
    if v["ok"] != true {
        return Err(ApiError(anyhow::anyhow!("{}", v["error"].as_str().unwrap_or("failed"))));
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn set_enabled(State(app): S, UrlPath(name): UrlPath<String>, Json(b): Json<EnabledBody>) -> ApiResult {
    let env = app.daemon.env()?;
    blocking(move || {
        let a = automation::find(&env.paths.automations_dir(), &name)?;
        Automation::set_enabled(&a.path, b.enabled)
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn template() -> ApiResult {
    Ok(Json(json!({ "text": NEW_TEMPLATE })))
}

const NEW_TEMPLATE: &str = r#"---
description: What this automation does
trigger:
  schedule: weekdays 09:00      # or: source: github.issues + poll: every 15m
projects: "*"
claude:
  model: sonnet
  max_budget_usd: 2
  timeout: 30m
cleanup: keep-if-changed
enabled: false
---
Describe the task for {{ project.name }} here.
"#;

#[derive(Deserialize)]
struct RunsQuery {
    automation: Option<String>,
    project: Option<String>,
    status: Option<String>,
    limit: Option<usize>,
}

async fn runs(State(app): S, Query(q): Query<RunsQuery>) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let runs = env.db()?.list_runs(&RunFilter {
            automation: q.automation.filter(|s| !s.is_empty()),
            project: q.project.filter(|s| !s.is_empty()),
            status: q.status.filter(|s| !s.is_empty()).map(|s| RunStatus::parse(&s)),
            limit: Some(q.limit.unwrap_or(100).min(1000)),
        })?;
        Ok(json!({ "runs": runs }))
    })
    .await?;
    Ok(Json(v))
}

fn read_opt(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().filter(|s| !s.trim().is_empty())
}

async fn run_detail(State(app): S, UrlPath(id): UrlPath<String>) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let run = env.db()?.get_run(&id)?.with_context(|| format!("no run `{id}`"))?;
        let run_dir = env.paths.run_dir(&run.id);
        let item: Option<Value> = run.item_json.as_deref().and_then(|s| serde_json::from_str(s).ok());
        let worktree_exists = run.worktree.as_deref().is_some_and(|w| Path::new(w).exists());
        Ok(json!({
            "run": run,
            "item": item,
            "prompt": read_opt(&run_dir.join("prompt.md")),
            "flow_log": read_opt(&flow_runner::run::flow_log_file(&env.paths, &run.id)),
            "stderr": read_opt(&env.paths.stderr_file(&run.id)),
            "setup_log": read_opt(&run_dir.join("setup.log")),
            "proxy_log": read_opt(&run_dir.join("proxy.log")),
            "worktree_exists": worktree_exists,
        }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct EventsQuery {
    offset: Option<u64>,
}

/// Incremental stream-json events from a byte offset (complete lines only).
async fn run_events(State(app): S, UrlPath(id): UrlPath<String>, Query(q): Query<EventsQuery>) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let run = env.db()?.get_run(&id)?.with_context(|| format!("no run `{id}`"))?;
        let path = env.paths.log_file(&run.id);
        let mut offset = q.offset.unwrap_or(0);
        let mut events = vec![];
        if let Ok(mut f) = std::fs::File::open(&path) {
            f.seek(SeekFrom::Start(offset))?;
            let mut reader = BufReader::new(f);
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader.read_line(&mut line)?;
                if n == 0 || !line.ends_with('\n') || events.len() >= 2000 {
                    break;
                }
                offset += n as u64;
                if let Ok(v) = serde_json::from_str::<Value>(line.trim_end()) {
                    events.push(v);
                }
            }
        }
        Ok(json!({ "events": events, "offset": offset, "status": run.status, "done": run.status.is_final() }))
    })
    .await?;
    Ok(Json(v))
}

async fn rerun(State(app): S, UrlPath(id): UrlPath<String>) -> ApiResult {
    let v = app.daemon.handle(Request::Rerun { run: id }).await;
    if v["ok"] != true {
        return Err(ApiError(anyhow::anyhow!("{}", v["error"].as_str().unwrap_or("failed"))));
    }
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
struct OpenBody {
    #[serde(default)]
    orca: bool,
}

async fn open_run(State(app): S, UrlPath(id): UrlPath<String>, body: Option<Json<OpenBody>>) -> ApiResult {
    let orca = body.map(|Json(b)| b.orca).unwrap_or(false);
    let env = app.daemon.env()?;
    blocking(move || {
        let run = env.db()?.get_run(&id)?.with_context(|| format!("no run `{id}`"))?;
        let wt = run.worktree.context("run has no worktree")?;
        anyhow::ensure!(Path::new(&wt).exists(), "worktree was cleaned up");
        let status = if orca {
            std::process::Command::new("orca").args(["repo", "add", "--path", &wt]).status()?
        } else {
            let cmd = env.cfg.open_command.clone().unwrap_or_else(|| {
                if flow_core::plugin::which("code").is_some() {
                    "code".into()
                } else if cfg!(target_os = "macos") {
                    "open".into()
                } else {
                    "xdg-open".into()
                }
            });
            std::process::Command::new("sh").arg("-c").arg(format!("{cmd} \"$1\"")).arg("sh").arg(&wt).status()?
        };
        anyhow::ensure!(status.success(), "open command exited with {status}");
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn plugins(State(app): S) -> ApiResult {
    let env = app.daemon.env()?;
    let v = blocking(move || {
        let reg = Registry::load(&env.paths.plugins_dir());
        let list: Vec<Value> = reg
            .plugins
            .iter()
            .map(|p| {
                let status = p.ping().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("{e:#}"));
                json!({ "id": p.id(), "dir": p.dir, "manifest": p.manifest, "status": status, "configured": env.cfg.plugins.contains_key(p.id()) })
            })
            .collect();
        Ok(json!({
            "plugins": list,
            "errors": reg.errors.iter().map(|(d, e)| json!({ "dir": d, "error": e })).collect::<Vec<_>>(),
        }))
    })
    .await?;
    Ok(Json(v))
}

async fn projects(State(app): S) -> ApiResult {
    let env = app.daemon.env()?;
    let list: Vec<Value> = env
        .cfg
        .projects
        .iter()
        .map(|(name, p)| {
            json!({
                "name": name,
                "source": p.source().ok(),
                "base": p.base,
                "repo": p.repo,
                "setup": p.setup,
                "mirror": env.paths.mirror(name).join("HEAD").exists(),
            })
        })
        .collect();
    Ok(Json(json!({ "projects": list })))
}
