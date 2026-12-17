//! One run: mirror → worktree → setup → skills/MCP/isolation → claude →
//! push → actions → cleanup.

use crate::claude::{self, Invocation, Session};
use crate::{git, isolation, notify};
use anyhow::{bail, Context, Result};
use chrono::Local;
use kiwi_core::automation::{ActionSpec, Cleanup, IsolationMode, NoChanges, SessionMode};
use kiwi_core::db::{new_run_id, Run, RunStatus};
use kiwi_core::paths::canonical;
use kiwi_core::connector::Registry;
use kiwi_core::{template, Automation, Db, KiwiConfig, Paths};
use kiwi_connector_sdk::{Item, RunInfo};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Everything a run needs from the environment.
#[derive(Clone)]
pub struct Env {
    pub paths: Paths,
    pub cfg: KiwiConfig,
    pub registry: Registry,
}

impl Env {
    /// Load the config, creating the default one first if there is none.
    pub fn load(config_dir: PathBuf) -> Result<Self> {
        kiwi_core::config::ensure_default(&config_dir)?;
        let cfg = KiwiConfig::load(&config_dir)?;
        let paths = cfg.paths(config_dir);
        paths.ensure()?;
        let registry = Registry::load(&paths.connectors_dir());
        Ok(Self { paths, cfg, registry })
    }

    pub fn db(&self) -> Result<Db> {
        Db::open(&self.paths.db_file())
    }
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub automation: Automation,
    pub project: String,
    pub item: Option<Item>,
    /// `manual`, `schedule` or `poll` (informational).
    pub trigger: String,
}

pub const SYSTEM_PROMPT: &str = "You are running unattended, started by the kiwi automation runner. \
No human is watching and nobody can answer questions: make reasonable decisions and state assumptions \
in your final message. You are inside an isolated git worktree; only files in this worktree can be \
changed. Commit your work with git when you are done (do not push). Tools outside your allowlist and \
network access outside the allowlist are blocked — if something is blocked, work around it or explain \
what you needed in your final message. End with a short summary of what you did.";

/// The system prompt for runs of a project-less automation.
pub const SYSTEM_PROMPT_NO_PROJECT: &str = "You are running unattended, started by the kiwi automation runner. \
No human is watching and nobody can answer questions: make reasonable decisions and state assumptions \
in your final message. You are in an empty working folder, not a git repository; only files in this \
folder can be changed, and it is removed after the run. Tools outside your allowlist and network access \
outside the allowlist are blocked — if something is blocked, work around it or explain what you needed \
in your final message. End with a short summary of what you did.";

/// What a run's branch changes compared to its base, for actions and templates.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub commits: Vec<kiwi_connector_sdk::Commit>,
    pub changed_files: Vec<String>,
    pub diff_stat: Option<String>,
    pub diff: Option<String>,
}

/// Largest diff handed to actions.
const MAX_DIFF: usize = 200_000;

pub fn changes(worktree: &Path, base: &str) -> Changes {
    let range = format!("origin/{base}...HEAD");
    let commits = git::git(worktree, &["log", "--reverse", "--format=%H%x1f%s", &format!("origin/{base}..HEAD")])
        .map(|out| {
            out.lines()
                .filter_map(|l| l.split_once('\u{1f}'))
                .map(|(sha, subject)| kiwi_connector_sdk::Commit { sha: sha.into(), subject: subject.into() })
                .collect()
        })
        .unwrap_or_default();
    let changed_files = git::git(worktree, &["diff", "--name-only", &range]).map(|o| o.lines().map(String::from).collect()).unwrap_or_default();
    let diff_stat = git::git(worktree, &["diff", "--stat", &range]).ok().filter(|s| !s.is_empty());
    let diff = git::git(worktree, &["diff", &range]).ok().filter(|s| !s.is_empty()).map(|mut d| {
        if d.len() > MAX_DIFF {
            let mut end = MAX_DIFF;
            while !d.is_char_boundary(end) {
                end -= 1;
            }
            d.truncate(end);
            d.push_str("\n… (diff cut at 200 KB)\n");
        }
        d
    });
    Changes { commits, changed_files, diff_stat, diff }
}

/// Results of the actions that ran so far, as `actions.<connector>.<action>`.
pub type Outputs = Map<String, Value>;

fn record_output(outputs: &mut Outputs, connector: &str, action: &str, v: Value) {
    let entry = outputs.entry(connector.to_string()).or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(m) = entry {
        m.insert(action.to_string(), v);
    }
}

/// Template context for prompts and actions.
pub fn context(env: &Env, req: &RunRequest, run: &Run) -> Value {
    context_with(env, req, run, &Outputs::new(), &Changes::default())
}

/// [`context`] plus action results so far and the branch's changes.
pub fn context_with(env: &Env, req: &RunRequest, run: &Run, actions: &Outputs, changes: &Changes) -> Value {
    let project = env.cfg.projects.get(&req.project);
    let mut item = Map::new();
    if let Some(i) = &req.item {
        item = i.fields.clone();
        item.insert("id".into(), i.id.clone().into());
        item.insert("rev".into(), i.rev.clone().into());
    }
    // A project-less run has no project: `project.name` renders empty.
    let project = if req.automation.is_project_less() {
        json!({})
    } else {
        json!({
            "name": req.project,
            "base": project.map(|p| p.base.clone()),
            "repo": project.and_then(|p| p.repo.clone()),
        })
    };
    let lookups: Map<String, Value> = req
        .automation
        .meta
        .lookups
        .iter()
        .map(|name| {
            let rows = kiwi_core::lookup::load(&env.paths.lookups_dir(), name).map(|t| t.rows).unwrap_or_default();
            (name.clone(), serde_json::to_value(rows).unwrap_or(Value::Null))
        })
        .collect();
    json!({
        "automation": { "name": req.automation.name, "trigger": req.trigger },
        "project": project,
        "lookups": lookups,
        "item": item,
        "run": {
            "id": run.id,
            "branch": run.branch,
            "worktree": run.worktree,
            "status": run.status.as_str(),
            "changed": run.changed,
            "pushed": run.pushed,
            "pr_url": run.pr_url,
            "result": run.result,
            "cost_usd": run.cost_usd,
            "attempt": run.attempt,
            "retry_of": run.retry_of,
            "commits": changes.commits,
            "changed_files": changes.changed_files,
            "diff_stat": changes.diff_stat,
        },
        "actions": actions,
        "now": Local::now().to_rfc3339(),
    })
}

/// Insert a queued run and return it.
pub fn prepare(env: &Env, req: &RunRequest) -> Result<Run> {
    let mut run = Run::new(new_run_id(), &req.automation.name, &req.project);
    if let Some(i) = &req.item {
        run.item_id = Some(i.id.clone());
        run.item_json = Some(serde_json::to_string(i)?);
    }
    env.db()?.insert_run(&run)?;
    Ok(run)
}

/// Insert the queued retry of the failed run `prev`.
pub fn prepare_retry(env: &Env, req: &RunRequest, prev: &Run) -> Result<Run> {
    let mut run = Run::new(new_run_id(), &req.automation.name, &req.project);
    run.item_id = prev.item_id.clone();
    run.item_json = prev.item_json.clone();
    run.attempt = prev.attempt + 1;
    run.retry_of = Some(prev.id.clone());
    env.db()?.insert_run(&run)?;
    Ok(run)
}

struct RunLog(Option<std::fs::File>);

impl RunLog {
    fn open(path: &Path) -> Self {
        Self(std::fs::OpenOptions::new().create(true).append(true).open(path).ok())
    }
    fn line(&mut self, msg: impl AsRef<str>) {
        tracing::info!("{}", msg.as_ref());
        if let Some(f) = self.0.as_mut() {
            let _ = writeln!(f, "[{}] {}", Local::now().format("%H:%M:%S"), msg.as_ref());
        }
    }
}

pub fn kiwi_log_file(paths: &Paths, run_id: &str) -> PathBuf {
    paths.logs_dir().join(format!("{run_id}.kiwi.log"))
}

/// Execute a prepared run to completion. Never returns an error for run
/// failures — those are recorded on the run; errors here mean kiwi itself
/// could not record state.
pub fn execute(env: &Env, req: &RunRequest, mut run: Run) -> Result<Run> {
    let db = env.db()?;
    let mut log = RunLog::open(&kiwi_log_file(&env.paths, &run.id));
    run.status = RunStatus::Running;
    run.started_at = Some(Local::now());
    db.update_run(&run)?;
    log.line(format!("run {} — automation `{}`, project `{}`", run.id, req.automation.name, req.project));

    if run.attempt > 1 {
        log.line(format!("attempt {} (retry of {})", run.attempt, run.retry_of.as_deref().unwrap_or("?")));
    }
    // Failures that would only repeat themselves (budget used up, PR
    // creation after the work is done) are not retried.
    let mut retryable = true;
    let mut outputs = Outputs::new();
    let result = execute_inner(env, req, &mut run, &db, &mut log, &mut retryable, &mut outputs);
    if let Err(e) = result {
        run.status = RunStatus::Failed;
        run.reason = Some(format!("{e:#}"));
        log.line(format!("failed: {e:#}"));
    }

    // An automation with a dashboard must publish a snapshot; only a
    // succeeded run's snapshot is kept.
    if req.automation.meta.dashboard.is_some() {
        let name = &req.automation.name;
        if run.status == RunStatus::Succeeded {
            match kiwi_core::dashboard::finalize(&env.paths, name, &run.id) {
                Ok(true) => {
                    log.line("dashboard snapshot saved");
                    if let Some(keep) = req.automation.meta.dashboard.as_ref().and_then(|d| d.keep) {
                        match kiwi_core::dashboard::prune(&env.paths, name, keep as usize) {
                            Ok(gone) if !gone.is_empty() => log.line(format!("removed {} old snapshot(s) (dashboard.keep = {keep})", gone.len())),
                            Ok(_) => {}
                            Err(e) => log.line(format!("removing old snapshots: {e:#}")),
                        }
                    }
                }
                Ok(false) => {
                    run.status = RunStatus::Failed;
                    run.reason = Some("no dashboard snapshot was published (snapshot_publish)".into());
                    log.line("failed: no dashboard snapshot was published");
                }
                Err(e) => {
                    run.status = RunStatus::Failed;
                    run.reason = Some(format!("saving the dashboard snapshot: {e:#}"));
                    log.line(format!("failed: saving the dashboard snapshot: {e:#}"));
                }
            }
        } else {
            kiwi_core::dashboard::discard_draft(&env.paths, name, &run.id);
        }
    }

    if run.status == RunStatus::Failed && retryable {
        if let Some(delay) = req.automation.retry_delay(run.attempt, &run.id) {
            let at = Local::now() + chrono::Duration::from_std(delay).unwrap_or_default();
            run.retry_at = Some(at);
            log.line(format!(
                "retrying at {} (attempt {} of {})",
                at.format("%H:%M:%S"),
                run.attempt + 1,
                req.automation.meta.retry.as_ref().map(|r| r.max + 1).unwrap_or(0)
            ));
        }
    }

    // Actions run for succeeded and failed runs (not skipped ones). A run
    // that will be retried saves its on_failure actions for the last attempt.
    if run.retry_at.is_some() {
        log.line("on_failure actions wait for the last attempt");
    } else if run.status == RunStatus::Succeeded || run.status == RunStatus::Failed {
        let specs = if run.status == RunStatus::Succeeded {
            req.automation.on_success().unwrap_or_default()
        } else {
            req.automation.on_failure().unwrap_or_default()
        };
        let base = env.cfg.projects.get(&req.project).map(|p| p.base.clone()).unwrap_or_default();
        let changes = match run.worktree.as_deref().map(Path::new).filter(|w| w.exists()) {
            Some(wt) if !specs.is_empty() && !req.automation.is_project_less() => changes(wt, &base),
            _ => Changes::default(),
        };
        let errors = run_actions(env, req, &run, &specs, &mut log, &mut outputs, &changes);
        if !errors.is_empty() {
            let msg = format!("action errors: {}", errors.join("; "));
            run.reason = Some(match run.reason.take() {
                Some(r) => format!("{r}; {msg}"),
                None => msg,
            });
        }
    }

    if let Err(e) = cleanup(env, req, &run, &mut log) {
        log.line(format!("cleanup failed: {e:#}"));
    }

    run.finished_at = Some(Local::now());
    db.update_run(&run)?;
    log.line(format!("finished: {}", run.status.as_str()));
    if let Some(item) = &req.item {
        // Only a run that got to the end marks its item seen. Anything else
        // (a failed precheck, a crash) leaves it for the next poll; dropping
        // the cursor makes that poll fetch it again.
        let claude_finished = run.status == RunStatus::Skipped && run.session_id.is_some(); // no changes
        if matches!(run.status, RunStatus::Succeeded | RunStatus::Failed) || claude_finished {
            db.mark_seen(&req.automation.name, &item.id, &item.rev)?;
        } else {
            db.set_cursor(&req.automation.name, "", None)?;
        }
    }
    if env.cfg.notify && run.status != RunStatus::Skipped && run.retry_at.is_none() {
        notify::send(
            &format!("kiwi: {} {}", req.automation.name, run.status.as_str()),
            &format!(
                "{} · {}{}",
                req.project,
                run.id,
                if run.changed { " · has changes" } else { "" }
            ),
        );
    }
    Ok(run)
}

fn sh(
    cwd: &Path,
    script: &str,
    wrapper: Option<&(PathBuf, Vec<String>)>,
    timeout: Duration,
    output: &Path,
    envs: &[(String, String)],
) -> Result<String> {
    use wait_timeout::ChildExt;
    let mut cmd = match wrapper {
        Some((w, args)) => {
            let mut c = Command::new(w);
            c.args(args).arg("/bin/sh");
            c
        }
        None => Command::new("/bin/sh"),
    };
    let out_file = std::fs::File::create(output)?;
    cmd.envs(envs.iter().map(|(k, v)| (k, v)));
    cmd.arg("-c")
        .arg(script)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(out_file.try_clone()?)
        .stderr(out_file.try_clone()?);
    let mut child = cmd.spawn().context("starting shell")?;
    let status = child.wait_timeout(timeout)?;
    let status = match status {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out after {}s", timeout.as_secs());
        }
    };
    drop(out_file);
    let text = std::fs::read_to_string(output).unwrap_or_default();
    if !status.success() {
        bail!("exited with {status}: {}", last_lines(&text, 20));
    }
    Ok(text)
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn execute_inner(
    env: &Env,
    req: &RunRequest,
    run: &mut Run,
    db: &Db,
    log: &mut RunLog,
    retryable: &mut bool,
    outputs: &mut Outputs,
) -> Result<()> {
    let a = &req.automation;
    let project_less = a.is_project_less();
    let project = if project_less { None } else { Some(env.cfg.project(&req.project)?.clone()) };
    let paths = &env.paths;
    let run_dir = paths.run_dir(&run.id);
    std::fs::create_dir_all(&run_dir)?;
    restrict_dir(&run_dir);

    // 0. Kiwi skills this run needs (bundled ones load automatically).
    let pr = a.meta.pull_request.clone();
    let mut kiwi_skills: Vec<String> = vec![];
    if pr.is_some() {
        kiwi_skills.push(kiwi_core::automation::PR_SKILL.to_string());
    }
    if let Some(s) = a.meta.skill.as_deref().filter(|s| !s.contains(':')) {
        kiwi_skills.push(s.to_string());
    }
    if a.meta.dashboard.is_some() {
        kiwi_skills.push(kiwi_core::automation::DASHBOARD_SKILL.to_string());
    }

    // 1. precheck
    if let Some(check) = &a.meta.precheck {
        log.line(format!("precheck: {check}"));
        if let Err(e) = sh(&run_dir, check, None, Duration::from_secs(120), &run_dir.join("precheck.log"), &[]) {
            run.status = RunStatus::Skipped;
            run.reason = Some(format!("precheck failed: {e:#}"));
            log.line(format!("skipped: precheck failed: {e:#}"));
            return Ok(());
        }
    }

    // 1b. on_start actions (e.g. mark the item as in progress). A failure is
    // logged but doesn't stop the run.
    let on_start = a.on_start()?;
    if !on_start.is_empty() {
        let errors = run_actions(env, req, run, &on_start, log, outputs, &Changes::default());
        if !errors.is_empty() {
            log.line(format!("on_start errors (continuing): {}", errors.join("; ")));
        }
    }

    // 2. mirror + worktree (or reuse the previous session's worktree); a
    // project-less run gets an empty folder instead.
    let mut session = Session::New(claude::uuid_v4());
    let mut fresh_worktree = true;
    let (mirror, mut worktree, mut branch) = match &project {
        Some(project) => {
            let mirror = paths.mirror(&req.project);
            log.line(format!("fetching mirror {}", mirror.display()));
            git::ensure_mirror(&mirror, &project.source()?)?;
            (mirror, paths.worktree(&req.project, &run.id), format!("kiwi/{}/{}", a.name, run.id))
        }
        None => {
            let dir = paths.workdir(&run.id);
            log.line(format!("project-less run in {}", dir.display()));
            std::fs::create_dir_all(&dir)?;
            fresh_worktree = false;
            (dir.clone(), dir, String::new())
        }
    };
    if a.meta.session == SessionMode::Reuse && project.is_some() {
        if let Some(prev) = db.last_session(&a.name, &req.project)? {
            let prev_wt = prev.worktree.as_deref().map(PathBuf::from);
            if let (Some(sid), Some(wt), Some(br)) = (prev.session_id.clone(), prev_wt, prev.branch.clone()) {
                if wt.exists() {
                    log.line(format!("reusing session {sid} and worktree from run {}", prev.id));
                    session = Session::Resume(sid);
                    worktree = wt;
                    branch = br;
                    fresh_worktree = false;
                }
            }
        }
    }
    if let (true, Some(project)) = (fresh_worktree, &project) {
        log.line(format!("creating worktree {} on {branch} from origin/{}", worktree.display(), project.base));
        git::worktree_add(&mirror, &worktree, &branch, &project.base)?;
    }
    run.branch = (!branch.is_empty()).then(|| branch.clone());
    run.worktree = Some(worktree.to_string_lossy().into_owned());
    db.update_run(run)?;

    // 3. isolation spec (needed for strict setup scripts too)
    let mut connector_ids = a.connectors();
    connector_ids.retain(|p| env.registry.get(p).is_some() || a.meta.uses.contains(p));
    let mut domains: Vec<String> = a.meta.claude.allowed_domains.clone();
    if let Some(p) = &project {
        domains.extend(p.allowed_domains.iter().cloned());
    }
    for id in &a.meta.uses {
        let p = env.registry.require(id)?;
        domains.extend(p.manifest.network.allowed_domains.iter().cloned());
    }
    let (mcp_file, mcp_servers, mcp_hosts) = write_mcp(env, a, &run.id, &run_dir)?;
    // The rendered mcp.json holds connector credentials and is only read when
    // Claude starts: remove it once Claude exits, or on any earlier error.
    let mcp_guard = RemoveOnDrop(mcp_file.clone());
    let mut spec = isolation::Spec {
        mode: a.meta.isolation.clone(),
        root: &paths.root,
        worktree: &worktree,
        mirror: &mirror,
        run_dir: &run_dir,
        global: &env.cfg.isolation,
        allowed_tools: a.allowed_tools().into_iter().chain(a.claude_ai_tools()).collect(),
        denied_tools: a.meta.claude.denied_tools.clone(),
        allowed_domains: domains.clone(),
        mcp_servers,
    };
    let wrapper = if a.meta.isolation == IsolationMode::Strict {
        let tmp = std::env::var("TMPDIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/tmp"));
        let profile = run_dir.join("kiwi.sb");
        std::fs::write(&profile, isolation::seatbelt_profile(&spec, &tmp))?;
        let w = isolation::strict_wrapper(&profile)
            .context("isolation: strict needs macOS sandbox-exec; use `isolation: standard` on this platform")?;
        log.line("isolation: strict (whole process under Seatbelt, network via allowlist proxy)");
        Some(w)
    } else {
        None
    };
    // Strict mode: the whole process may only talk to localhost, so run the
    // allowlist proxy for Claude, its tools and the setup script.
    let mut extra_env: Vec<(String, String)> = vec![];
    let _proxy = if wrapper.is_some() {
        let mut allow: Vec<String> = env.cfg.isolation.allowed_domains.clone();
        allow.extend(domains.iter().cloned());
        allow.extend(mcp_hosts.iter().cloned());
        allow.extend(crate::proxy::CLAUDE_DOMAINS.iter().map(|s| s.to_string()));
        allow.sort();
        allow.dedup();
        let p = crate::proxy::start(allow, Some(run_dir.join("proxy.log")))?;
        log.line(format!("network proxy on {}", p.url()));
        extra_env = p.env();
        Some(p)
    } else {
        None
    };

    // 4. setup script
    if fresh_worktree {
        if let Some(setup) = project.as_ref().and_then(|p| p.setup.as_ref()) {
            log.line(format!("setup: {setup}"));
            let out = sh(&worktree, setup, wrapper.as_ref(), Duration::from_secs(30 * 60), &run_dir.join("setup.log"), &extra_env).context("setup script")?;
            if !out.trim().is_empty() {
                log.line(format!("setup output:\n{}", last_lines(&out, 30)));
            }
        }
    }

    // 5. skills
    let mut excludes = vec![];
    let mut installed: Vec<String> = vec![];
    for id in &connector_ids {
        let Some(p) = env.registry.get(id) else { continue };
        for skill in &p.manifest.provides.skills {
            let src = p.skill_dir(skill);
            if !src.exists() {
                continue;
            }
            let dest = worktree.join(".claude/skills").join(skill);
            copy_dir(&src, &dest)?;
            excludes.push(format!("/.claude/skills/{skill}/"));
            installed.push(skill.clone());
        }
    }
    for skill in &kiwi_skills {
        if kiwi_core::skills::materialize(skill, &paths.skills_dir(), &worktree.join(".claude/skills").join(skill))? {
            excludes.push(format!("/.claude/skills/{skill}/"));
            installed.push(skill.clone());
        }
    }
    // Executable files a skill ships (e.g. scripts/check.sh) may be run by
    // Claude, even with a custom tool allowlist.
    for skill in &installed {
        for rule in skill_script_rules(&worktree, skill) {
            if !spec.allowed_tools.contains(&rule) {
                spec.allowed_tools.push(rule);
            }
        }
    }
    if pr.is_some() {
        excludes.push("/.kiwi/".into());
    }
    if !excludes.is_empty() && project.is_some() {
        git::exclude(&mirror, &excludes)?;
        log.line(format!("installed skills: {}", excludes.len()));
    }

    // 6. prompt + settings
    let ctx = context_with(env, req, run, outputs, &Changes::default());
    let mut prompt = template::render(&a.prompt, &ctx)?;
    if let Some(skill) = &a.meta.skill {
        let name = skill.split_once(':').map(|(_, s)| s).unwrap_or(skill);
        prompt = format!("Use the `{name}` skill for this task.\n\n{prompt}");
    }
    if let (Some(_), Some(project)) = (&pr, &project) {
        let related = req.item.as_ref().and_then(|i| i.str("url")).map(|u| format!(" Related item: {u}.")).unwrap_or_default();
        prompt.push_str(&format!(
            "\n\n---\nWhen the task is done, use the `kiwi-pr` skill to write the pull request title and description to \
             `.kiwi/pr.md`. Base branch: `{}`.{related} Do not push or run `gh`; kiwi opens the pull request.",
            project.base
        ));
    }
    if let Some(title) = a.dashboard_title() {
        prompt.push_str(&format!(
            "\n\n---\nPublish the result as a snapshot of the `{title}` dashboard: use the `{}` skill and the \
             `snapshot_publish` tool. The run fails without a published snapshot.",
            kiwi_core::automation::DASHBOARD_SKILL
        ));
    }
    std::fs::write(run_dir.join("prompt.md"), &prompt)?;
    let settings_file = run_dir.join("settings.json");
    std::fs::write(&settings_file, serde_json::to_string_pretty(&isolation::settings(&spec))?)?;

    // 7. claude
    let spec_tools: Vec<String> = a.allowed_tools().into_iter().chain(a.claude_ai_tools()).collect();
    let claude_bin = claude::find_claude(env.cfg.claude_bin.as_deref())?;
    let token = match &env.cfg.claude_token {
        Some(t) => Some(kiwi_core::secret::resolve(t).context("claude_token")?),
        None => None,
    };
    let mut system = if project_less { SYSTEM_PROMPT_NO_PROJECT } else { SYSTEM_PROMPT }.to_string();
    system.push_str(&format!(
        "\n\nTools you may use (everything else is denied): {}. Bash rules match the start of the command, \
         so run allowed commands one at a time instead of chaining them with && or ;.",
        spec_tools.join(", ")
    ));
    if let Some(extra) = &a.meta.claude.append_system_prompt {
        system.push_str("\n\n");
        system.push_str(extra);
    }
    let inv = Invocation {
        claude_bin: claude_bin.clone(),
        cwd: canonical(&worktree),
        prompt,
        settings_file,
        mcp_file,
        claude_ai_connectors: !a.meta.claude_ai_connectors.is_empty(),
        model: a.meta.claude.model.clone(),
        max_budget_usd: a.meta.claude.max_budget_usd,
        append_system_prompt: Some(system),
        session,
        env: {
            let mut e = claude::base_env(&claude_bin, token);
            e.extend(extra_env.iter().cloned());
            e
        },
        wrapper: wrapper.clone(),
        timeout: a.timeout(),
        stall_timeout: a.stall_timeout(),
        log_file: paths.log_file(&run.id),
        stderr_file: paths.stderr_file(&run.id),
    };
    // HEAD before Claude starts, to tell whether this run added commits
    // (a reused worktree already has commits from earlier runs).
    let start_head = git::git(&worktree, &["rev-parse", "HEAD"]).ok();
    // Uncommitted files from the setup script (or an earlier run) are not
    // Claude's work: only differences from this snapshot count.
    let start_state = git::uncommitted_state(&worktree).ok();
    log.line(format!("starting claude ({})", claude_bin.display()));
    let out = inv.run();
    drop(mcp_guard);
    let out = out?;
    let title = format!("Run {} · {} · {}", run.id, a.name, req.project);
    match crate::transcript::write(&title, &inv.prompt, &inv.log_file, &paths.transcript_file(&run.id)) {
        Ok(()) => log.line(format!("transcript {}", paths.transcript_file(&run.id).display())),
        Err(e) => log.line(format!("writing the transcript failed: {e}")),
    }
    run.session_id = out.session_id.clone();
    run.cost_usd = out.cost_usd;
    run.turns = out.turns;
    run.result = out.result.clone();
    log.line(format!(
        "claude finished: exit_ok={} error={} timed_out={} stalled={} turns={:?} cost={:?} denials={}",
        out.exit_ok, out.is_error, out.timed_out, out.stalled, out.turns, out.cost_usd, out.permission_denials
    ));

    // 8. outcome
    let Some(project) = project else {
        // No git: the run succeeded when Claude did.
        if out.succeeded() {
            run.status = RunStatus::Succeeded;
        } else {
            claude_failed(run, &out, a, retryable);
        }
        return Ok(());
    };
    let mut dirty = match &start_state {
        Some(before) => git::uncommitted_state(&worktree).map(|now| &now != before).unwrap_or(false),
        None => git::is_dirty(&worktree).unwrap_or(false),
    };
    if dirty && a.meta.autocommit && out.result.is_some() {
        match git::commit_all(&worktree, &format!("kiwi: uncommitted changes from run {}", run.id)) {
            Ok(()) => {
                log.line("committed changes claude left uncommitted");
                dirty = false;
            }
            Err(e) => log.line(format!("autocommit failed: {e:#}")),
        }
    }
    let ahead = git::commits_ahead(&worktree, &project.base).unwrap_or(0);
    run.changed = ahead > 0 || dirty;
    if dirty {
        log.line("worktree has uncommitted changes");
    }
    let new_commits = match &start_head {
        Some(h) => git::git(&worktree, &["rev-list", "--count", &format!("{h}..HEAD")]).ok().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0),
        None => ahead,
    };
    let made_changes = new_commits > 0 || dirty;
    log.line(format!("new commits in this run: {new_commits}"));
    if out.succeeded() && !made_changes && a.meta.no_changes != NoChanges::Succeed {
        let why = "Claude finished without committing any changes";
        log.line(why);
        if a.meta.no_changes == NoChanges::Skip {
            run.status = RunStatus::Skipped;
            run.reason = Some(format!("no changes: {why}"));
        } else {
            run.status = RunStatus::Failed;
            run.reason = Some(format!("no changes: {why}"));
        }
    } else if out.succeeded() {
        run.status = RunStatus::Succeeded;
    } else {
        claude_failed(run, &out, a, retryable);
    }

    // Never push to a protected branch (`protected_branches`, the base branch).
    let wants_push = (pr.is_some() || a.meta.push) && ahead > 0 && run.status == RunStatus::Succeeded;
    if wants_push && env.cfg.is_protected(&project, &branch) {
        log.line(format!("refusing to push: `{branch}` is a protected branch"));
        *retryable = false;
        run.status = RunStatus::Failed;
        run.reason = Some(format!("`{branch}` is a protected branch; kiwi only pushes its own branches for pull requests"));
        return Ok(());
    }

    // 9. pull request (pushes the branch itself)
    if let Some(pr) = &pr {
        if run.status == RunStatus::Succeeded && ahead > 0 {
            let (title, body) = crate::pr::read_pr_text(&worktree).unwrap_or_else(|| {
                log.line("no .kiwi/pr.md written; using a generated description");
                let title = req.item.as_ref().and_then(|i| i.str("title")).map(String::from).unwrap_or_else(|| a.name.clone());
                (title, run.result.clone().unwrap_or_default())
            });
            match crate::pr::open(crate::pr::PrRequest {
                mirror: &mirror,
                project: &project,
                branch: &branch,
                title,
                body,
                draft: pr.draft,
                body_file: run_dir.join("pr-body.md"),
            }) {
                Ok(url) => {
                    log.line(format!("opened pull request {url}"));
                    run.pushed = true;
                    run.pr_url = Some(url);
                }
                Err(e) => {
                    log.line(format!("pull request failed: {e:#}"));
                    // Retrying would redo Claude's finished work.
                    *retryable = false;
                    run.status = RunStatus::Failed;
                    run.reason = Some(format!("pull request: {e:#}"));
                }
            }
        } else if ahead == 0 {
            log.line("no commits, so no pull request");
        }
    }

    // 10. push (legacy `push: true`)
    if a.meta.push && ahead > 0 && !run.pushed {
        // Where the mirror was cloned from, taken from kiwi.toml rather than
        // the mirror's (writable) config.
        match project.source().and_then(|url| git::push(&mirror, &url, &branch)) {
            Ok(()) => {
                run.pushed = true;
                log.line(format!("pushed {branch}"));
            }
            Err(e) => log.line(format!("push failed: {e:#}")),
        }
    }
    Ok(())
}

/// Record a run whose Claude session failed.
fn claude_failed(run: &mut Run, out: &claude::Outcome, a: &Automation, retryable: &mut bool) {
    run.status = RunStatus::Failed;
    if out.subtype.as_deref().is_some_and(|s| s.contains("budget")) {
        *retryable = false;
    }
    if out.result.as_deref().is_some_and(crate::signin::is_sign_in_error) {
        // Retrying can't help until someone signs in (the app offers both).
        *retryable = false;
        run.reason = Some(crate::signin::REASON.into());
        return;
    }
    run.reason = Some(if out.stalled {
        format!("stalled: no output from Claude for {}", humanize(a.stall_timeout().unwrap_or_default()))
    } else if out.timed_out {
        format!("timed out after {}", humanize(a.timeout()))
    } else if out.result.is_none() {
        format!("claude exited without a result: {}", out.stderr_tail.lines().last().unwrap_or("no output"))
    } else {
        format!("claude reported an error ({})", out.subtype.clone().unwrap_or_default())
    });
}

fn humanize(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 || !s.is_multiple_of(60) {
        format!("{s}s")
    } else {
        format!("{}m", s / 60)
    }
}

/// Merge the MCP configs of used connectors into the run's mcp.json. Returns
/// the file, the server names and the hosts of HTTP servers.
fn write_mcp(env: &Env, a: &Automation, run_id: &str, run_dir: &Path) -> Result<(Option<PathBuf>, Vec<String>, Vec<String>)> {
    let mut servers = Map::new();
    if a.meta.dashboard.is_some() {
        let p = &env.paths;
        servers.insert(
            DASHBOARD_SERVER.into(),
            json!({
                "type": "stdio",
                "command": kiwi_exe().to_string_lossy(),
                "args": [
                    "--config-dir", p.config_dir.to_string_lossy(), "mcp", "dashboard",
                    "--automation", a.name, "--run", run_id, "--root", p.root.to_string_lossy(),
                ],
            }),
        );
    }
    for id in &a.meta.uses {
        let p = env.registry.require(id)?;
        let Some(file) = p.mcp_file() else { continue };
        let text = std::fs::read_to_string(&file)?;
        let text = if text.contains("{{") {
            let config = env.cfg.connector_config(id)?;
            template::render(&text, &json!({ "config": config }))?
        } else {
            text
        };
        let v: Value = serde_json::from_str(&text).with_context(|| format!("{}", file.display()))?;
        if let Some(m) = v["mcpServers"].as_object() {
            for (k, s) in m {
                servers.insert(k.clone(), s.clone());
            }
        }
    }
    if servers.is_empty() {
        return Ok((None, vec![], vec![]));
    }
    let names: Vec<String> = servers.keys().cloned().collect();
    let hosts: Vec<String> = servers
        .values()
        .filter_map(|s| s["url"].as_str())
        .filter_map(|u| u.split("://").nth(1))
        .filter_map(|r| r.split(['/', ':']).next())
        .map(String::from)
        .collect();
    let file = run_dir.join("mcp.json");
    std::fs::write(&file, serde_json::to_string_pretty(&json!({ "mcpServers": servers }))?)?;
    restrict_file(&file);
    Ok((Some(file), names, hosts))
}

/// The in-run MCP server for dashboard snapshots (`kiwi mcp dashboard`).
pub const DASHBOARD_SERVER: &str = "kiwi_dashboard";

/// The `kiwi` CLI: `$KIWI_BIN`, else next to this executable, else on PATH.
pub fn kiwi_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("KIWI_BIN").map(PathBuf::from) {
        return p;
    }
    match std::env::current_exe() {
        Ok(exe) => kiwi_core::mcp_setup::kiwi_exe_near(&exe),
        Err(_) => PathBuf::from("kiwi"),
    }
}

/// Removes a file when dropped.
struct RemoveOnDrop(Option<PathBuf>);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn restrict_dir(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    }
}

fn restrict_file(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
}

fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

pub fn run_info(env: &Env, req: &RunRequest, run: &Run, changes: &Changes) -> RunInfo {
    let project = env.cfg.projects.get(&req.project);
    RunInfo {
        id: run.id.clone(),
        automation: req.automation.name.clone(),
        project: req.project.clone(),
        branch: run.branch.clone().unwrap_or_default(),
        base: project.map(|p| p.base.clone()).unwrap_or_default(),
        status: run.status.as_str().into(),
        changed: run.changed,
        pushed: run.pushed,
        repo: project.and_then(|p| p.repo.clone()),
        result: run.result.clone(),
        pr_url: run.pr_url.clone(),
        commits: changes.commits.clone(),
        changed_files: changes.changed_files.clone(),
        diff_stat: changes.diff_stat.clone(),
        diff: changes.diff.clone(),
    }
}

fn run_actions(
    env: &Env,
    req: &RunRequest,
    run: &Run,
    specs: &[ActionSpec],
    log: &mut RunLog,
    outputs: &mut Outputs,
    changes: &Changes,
) -> Vec<String> {
    let mut errors = vec![];
    for spec in specs {
        // Each action sees the results of the ones before it.
        let ctx = context_with(env, req, run, outputs, changes);
        let res = (|| -> Result<Value> {
            if spec.connector == kiwi_core::scripts::PREFIX {
                return run_script(env, run, &spec.action, &spec.args, &ctx);
            }
            let connector = env.registry.require(&spec.connector)?;
            let args = template::render_value(&spec.args, &ctx)?;
            let config = env.cfg.connector_config(&spec.connector)?;
            connector.act(&spec.action, req.item.clone(), run_info(env, req, run, changes), args, config)
        })();
        match res {
            Ok(v) => {
                let shown = if v.is_null() { String::new() } else { v.to_string() };
                let shown = match shown.char_indices().nth(400) {
                    Some((i, _)) => format!("{}… ({} KB)", &shown[..i], shown.len() / 1024),
                    None => shown,
                };
                log.line(format!("action {}.{} ok {shown}", spec.connector, spec.action));
                record_output(outputs, &spec.connector, &spec.action, v);
            }
            Err(e) => {
                log.line(format!("action {}.{} failed: {e:#}", spec.connector, spec.action));
                errors.push(format!("{}.{}: {e:#}", spec.connector, spec.action));
            }
        }
    }
    errors
}

/// Permission rules that let Claude run the executable files of a skill
/// installed in the worktree, by relative or absolute path.
fn skill_script_rules(worktree: &Path, skill: &str) -> Vec<String> {
    let dir = worktree.join(".claude/skills").join(skill);
    kiwi_core::skills::executables(&dir)
        .into_iter()
        .flat_map(|rel| {
            let r = format!(".claude/skills/{skill}/{rel}");
            [format!("Bash({r}:*)"), format!("Bash(./{r}:*)"), format!("Bash({}:*)", worktree.join(&r).display())]
        })
        .collect()
}

/// A `script.<name>` action: the script gets the template context plus the
/// rendered `args` on stdin and runs in the worktree (or the scripts folder).
fn run_script(env: &Env, run: &Run, name: &str, args: &Value, ctx: &Value) -> Result<Value> {
    let dir = env.paths.scripts_dir();
    let script = kiwi_core::scripts::find(&dir, name)?;
    let mut input = ctx.clone();
    input["args"] = template::render_value(args, ctx)?;
    let cwd = run.worktree.as_deref().map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or(dir);
    kiwi_core::scripts::run(&script, &input, &cwd, kiwi_core::scripts::TIMEOUT)
}

fn cleanup(env: &Env, req: &RunRequest, run: &Run, log: &mut RunLog) -> Result<()> {
    let Some(wt) = run.worktree.as_deref().map(PathBuf::from) else { return Ok(()) };
    if req.automation.is_project_less() {
        // Nothing in the folder is kept unless asked: results live in the
        // run's result, actions and snapshot.
        if req.automation.meta.cleanup != Cleanup::Keep {
            std::fs::remove_dir_all(&wt)?;
            log.line(format!("removed {}", wt.display()));
        }
        return Ok(());
    }
    // A reused session keeps its worktree.
    if req.automation.meta.session == SessionMode::Reuse && run.session_id.is_some() {
        return Ok(());
    }
    let remove = match req.automation.meta.cleanup {
        Cleanup::Keep => false,
        Cleanup::KeepIfChanged => !run.changed,
        Cleanup::Delete => true,
    };
    if !remove {
        return Ok(());
    }
    let mirror = env.paths.mirror(&req.project);
    git::worktree_remove(&mirror, &wt)?;
    // Keep branches that carry commits (they stay in the mirror and can be
    // fetched later); drop empty ones.
    if let Some(b) = &run.branch {
        let has_commits = git::git(&mirror, &["rev-list", "--count", &format!("origin/{}..{b}", env.cfg.project(&req.project)?.base)])
            .map(|n| n != "0")
            .unwrap_or(false);
        if !has_commits {
            let _ = git::delete_branch(&mirror, b);
        }
    }
    log.line(format!("removed worktree {}", wt.display()));
    Ok(())
}

/// Mark the item as new again and queue a fresh run with the same inputs.
pub fn rerun_request(env: &Env, run: &Run) -> Result<RunRequest> {
    let automation = kiwi_core::automation::find(&env.paths.automations_dir(), &run.automation)?;
    let item: Option<Item> = run.item_json.as_deref().map(serde_json::from_str).transpose()?;
    Ok(RunRequest { automation, project: run.project.clone(), item, trigger: "rerun".into() })
}

/// Generate the run id for display without touching the database (dry runs).
pub fn dry_run(env: &Env, req: &RunRequest) -> Result<String> {
    let run = Run::new("dry-run".into(), &req.automation.name, &req.project);
    let ctx = context(env, req, &run);
    let mut prompt = template::render(&req.automation.prompt, &ctx)?;
    if let Some(skill) = &req.automation.meta.skill {
        let name = skill.split_once(':').map(|(_, s)| s).unwrap_or(skill);
        prompt = format!("Use the `{name}` skill for this task.\n\n{prompt}");
    }
    Ok(prompt)
}
