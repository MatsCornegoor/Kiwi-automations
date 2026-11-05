use crate::runs::{follow_run, print_runs};
use anyhow::{bail, Context, Result};
use clap::Subcommand;
use kiwi_core::automation::{self, Automation};
use kiwi_core::config::is_valid_name;
use kiwi_core::db::RunFilter;
use kiwi_runner::trigger::{collect, CollectOpts};
use kiwi_runner::Env;
use serde_yaml::{Mapping, Value as Yaml};
use std::path::Path;

#[derive(Subcommand)]
pub enum Cmd {
    /// List automations.
    List,
    /// Show one automation (parsed) and its recent runs.
    Show { name: String },
    /// Create an automation file (disabled until you enable it).
    Create(CreateArgs),
    /// Open an automation in $EDITOR and validate it afterwards.
    Edit { name: String },
    Enable { name: String },
    Disable { name: String },
    /// Fire an automation now.
    Run {
        name: String,
        /// Only this project.
        #[arg(long)]
        project: Option<String>,
        /// Only this item id (from `kiwi connector test`).
        #[arg(long)]
        item: Option<String>,
        /// Run every fetched item, including ones already seen.
        #[arg(long)]
        all: bool,
        /// Print the rendered prompt(s) without running anything.
        #[arg(long)]
        dry_run: bool,
        /// Hand the run to the running daemon instead of running here.
        #[arg(long)]
        daemon: bool,
    },
    /// Runs of one automation.
    Runs {
        name: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Delete an automation file and its dedupe state.
    Remove {
        name: String,
        /// Also delete its run history.
        #[arg(long)]
        purge: bool,
    },
}

#[derive(clap::Args)]
pub struct CreateArgs {
    name: String,
    /// The prompt (markdown body).
    #[arg(long)]
    prompt: String,
    /// `<connector>.<source>`, e.g. github.issues.
    #[arg(long)]
    source: Option<String>,
    /// Source query as JSON, e.g. '{"label":"claude"}'.
    #[arg(long)]
    query: Option<String>,
    /// Poll interval, e.g. "15m".
    #[arg(long)]
    poll: Option<String>,
    /// Preset, cron or RRULE, e.g. "weekdays 09:00".
    #[arg(long)]
    schedule: Option<String>,
    /// Target project (repeatable); "*" for all.
    #[arg(long = "project")]
    projects: Vec<String>,
    /// Route items to a project by template, e.g. "{{ item.repo }}".
    #[arg(long)]
    route: Option<String>,
    /// Connectors whose skills and MCP servers are attached (repeatable).
    #[arg(long = "uses")]
    uses: Vec<String>,
    /// Skill to use, e.g. github:fix-issue.
    #[arg(long)]
    skill: Option<String>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    precheck: Option<String>,
    #[arg(long)]
    missed_run_grace: Option<String>,
    /// Push the branch when the run made commits.
    #[arg(long)]
    push: bool,
    /// Create it enabled.
    #[arg(long)]
    enabled: bool,
}

pub fn run(config_dir: &Path, cmd: Cmd) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let dir = env.paths.automations_dir();
    match cmd {
        Cmd::List => {
            let (all, errors) = automation::load_all(&dir);
            let db = env.db()?;
            if all.is_empty() && errors.is_empty() {
                println!("no automations in {}", dir.display());
            }
            for a in &all {
                let last = db.list_runs(&RunFilter { automation: Some(a.name.clone()), limit: Some(1), ..Default::default() })?;
                println!(
                    "{} {:<28} {:<40} {}",
                    if a.meta.enabled { "●" } else { "○" },
                    a.name,
                    kiwi_engine::describe_trigger(a),
                    last.first()
                        .map(|r| format!("last: {} {}", r.status.as_str(), r.created_at.format("%m-%d %H:%M")))
                        .unwrap_or_default()
                );
            }
            for (p, e) in errors {
                println!("✗ {}: {e:#}", p.display());
            }
            Ok(())
        }
        Cmd::Show { name } => {
            let a = automation::find(&dir, &name)?;
            println!("name:      {}", a.name);
            println!("file:      {}", a.path.display());
            println!("enabled:   {}", a.meta.enabled);
            println!("trigger:   {}", kiwi_engine::describe_trigger(&a));
            if let Some(s) = a.schedule() {
                println!("schedule:  {} (next: {})", s.describe(), s.next_after(chrono::Local::now()).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or("-".into()));
            }
            let projects = a.target_projects(&env.cfg, &serde_json::json!({ "item": {} })).unwrap_or_default();
            println!("projects:  {}", if a.meta.route.is_some() { format!("routed by {}", a.meta.route.as_deref().unwrap()) } else { projects.join(", ") });
            println!("connectors:   {}", a.connectors().join(", "));
            if let Some(s) = &a.meta.skill {
                println!("skill:     {s}");
            }
            println!("isolation: {:?}", a.meta.isolation);
            println!("tools:     {}", a.allowed_tools().join(", "));
            let db = env.db()?;
            if let Some(e) = db.last_error(&a.name)? {
                println!("error:     {e}");
            }
            println!("seen:      {} item(s)", db.seen_count(&a.name)?);
            println!("\n{}", a.prompt.trim());
            let runs = db.list_runs(&RunFilter { automation: Some(a.name), limit: Some(10), ..Default::default() })?;
            if !runs.is_empty() {
                println!();
                print_runs(&runs);
            }
            Ok(())
        }
        Cmd::Create(args) => create(&env, &dir, args),
        Cmd::Edit { name } => {
            let a = automation::find(&dir, &name)?;
            let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| "vi".into());
            let status = std::process::Command::new("sh").arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(&a.path).status()?;
            if !status.success() {
                bail!("editor exited with {status}");
            }
            match Automation::load(&a.path) {
                Ok(a) => println!("✓ {} is valid", a.name),
                Err(e) => bail!("{e:#}\n(the file was saved; fix it with `kiwi automations edit {name}`)"),
            }
            Ok(())
        }
        Cmd::Enable { name } => toggle(&dir, &name, true),
        Cmd::Disable { name } => toggle(&dir, &name, false),
        Cmd::Run { name, project, item, all, dry_run, daemon } => {
            let a = automation::find(&dir, &name)?;
            if daemon {
                let v = kiwi_engine::request(
                    &env.paths.socket(),
                    &kiwi_engine::Request::Trigger { automation: a.name.clone(), project, item, all },
                )?;
                let ids = v["runs"].as_array().cloned().unwrap_or_default();
                if ids.is_empty() {
                    println!("nothing new to run");
                }
                for id in ids {
                    println!("queued {}", id.as_str().unwrap_or("?"));
                }
                return Ok(());
            }
            if dry_run {
                let prompts = dry_run_prompts(&env, &a, project.as_deref(), item.as_deref())?;
                if prompts.is_empty() {
                    println!("(no runs would be started)");
                }
                for (header, prompt) in prompts {
                    println!("── {header}");
                    println!("{}\n", prompt.trim());
                }
                return Ok(());
            }
            let db = env.db()?;
            let reqs = collect(&env, &db, &a, &CollectOpts { ignore_dedupe: all, item, project, trigger: "manual".into() })?;
            if reqs.is_empty() {
                println!("nothing new to run (use --all to include items that were already seen)");
                return Ok(());
            }
            for req in reqs {
                let run = kiwi_runner::prepare(&env, &req)?;
                println!("── run {} · {} · {}", run.id, req.automation.name, req.project);
                let env2 = env.clone();
                let id = run.id.clone();
                let handle = std::thread::spawn(move || kiwi_runner::execute(&env2, &req, run));
                follow_run(&env, &id, Some(&handle))?;
                let run = handle.join().map_err(|_| anyhow::anyhow!("run panicked"))??;
                println!(
                    "── {} {}{}{}",
                    run.status.as_str(),
                    run.id,
                    if run.changed { format!(" · changes on {}", run.branch.clone().unwrap_or_default()) } else { String::new() },
                    run.reason.as_deref().map(|r| format!("\n   {r}")).unwrap_or_default()
                );
            }
            Ok(())
        }
        Cmd::Runs { name, limit } => {
            let runs = env.db()?.list_runs(&RunFilter { automation: Some(name), limit: Some(limit), ..Default::default() })?;
            print_runs(&runs);
            Ok(())
        }
        Cmd::Remove { name, purge } => {
            let a = automation::find(&dir, &name)?;
            std::fs::remove_file(&a.path)?;
            let db = env.db()?;
            db.forget_automation(&a.name)?;
            if purge {
                let n = db.delete_runs_for(&a.name)?;
                println!("deleted {n} run record(s)");
            }
            println!("removed {}", a.path.display());
            Ok(())
        }
    }
}

/// Render the prompt of every run an automation would start now, without
/// recording anything. Returns `(header, prompt)` pairs.
pub fn dry_run_prompts(env: &Env, a: &Automation, project: Option<&str>, item: Option<&str>) -> Result<Vec<(String, String)>> {
    let items: Vec<Option<kiwi_connector_sdk::Item>> =
        if a.source().is_some() { kiwi_runner::trigger::fetch(env, a)?.into_iter().map(Some).collect() } else { vec![None] };
    let mut out = vec![];
    for it in items {
        if let (Some(want), Some(i)) = (item, &it) {
            if i.id != want {
                continue;
            }
        }
        let ctx = serde_json::json!({ "item": it.as_ref().map(|i| { let mut m = i.fields.clone(); m.insert("id".into(), i.id.clone().into()); m }) });
        for p in a.target_projects(&env.cfg, &ctx)? {
            if project.is_some_and(|x| x != p) {
                continue;
            }
            let header = format!("{} · {}{}", a.name, p, it.as_ref().map(|i| format!(" · {}", i.id)).unwrap_or_default());
            let req = kiwi_runner::RunRequest { automation: a.clone(), project: p, item: it.clone(), trigger: "manual".into() };
            out.push((header, kiwi_runner::run::dry_run(env, &req)?));
        }
    }
    Ok(out)
}

fn toggle(dir: &Path, name: &str, enabled: bool) -> Result<()> {
    let a = automation::find(dir, name)?;
    Automation::set_enabled(&a.path, enabled)?;
    println!("{} {}", if enabled { "enabled" } else { "disabled" }, a.name);
    Ok(())
}

fn create(env: &Env, dir: &Path, a: CreateArgs) -> Result<()> {
    if !is_valid_name(&a.name) {
        bail!("name may only contain letters, digits, `-` and `_`");
    }
    let path = dir.join(format!("{}.md", a.name));
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    let mut m = Mapping::new();
    let s = |v: &str| Yaml::String(v.to_string());
    m.insert(s("name"), s(&a.name));
    let mut t = Mapping::new();
    if let Some(src) = &a.source {
        t.insert(s("source"), s(src));
    }
    if let Some(q) = &a.query {
        let v: serde_json::Value = serde_json::from_str(q).context("--query must be JSON")?;
        t.insert(s("query"), serde_yaml::to_value(v)?);
    }
    if let Some(p) = &a.poll {
        t.insert(s("poll"), s(&if p.starts_with("every") { p.clone() } else { format!("every {p}") }));
    }
    if let Some(sc) = &a.schedule {
        t.insert(s("schedule"), s(sc));
    }
    if !t.is_empty() {
        m.insert(s("trigger"), Yaml::Mapping(t));
    }
    if let Some(r) = &a.route {
        m.insert(s("route"), s(r));
    } else if a.projects.len() == 1 && a.projects[0] == "*" {
        m.insert(s("projects"), s("*"));
    } else if !a.projects.is_empty() {
        m.insert(s("projects"), Yaml::Sequence(a.projects.iter().map(|p| s(p)).collect()));
    } else {
        bail!("give --project (repeatable, or \"*\") or --route");
    }
    if let Some(p) = &a.precheck {
        m.insert(s("precheck"), s(p));
    }
    if let Some(g) = &a.missed_run_grace {
        m.insert(s("missed_run_grace"), s(g));
    }
    if !a.uses.is_empty() {
        m.insert(s("uses"), Yaml::Sequence(a.uses.iter().map(|p| s(p)).collect()));
    }
    if let Some(sk) = &a.skill {
        m.insert(s("skill"), s(sk));
    }
    if let Some(model) = &a.model {
        let mut c = Mapping::new();
        c.insert(s("model"), s(model));
        m.insert(s("claude"), Yaml::Mapping(c));
    }
    if a.push {
        m.insert(s("push"), Yaml::Bool(true));
    }
    m.insert(s("enabled"), Yaml::Bool(a.enabled));
    let text = format!("---\n{}---\n{}\n", serde_yaml::to_string(&m)?, a.prompt.trim());
    // Validate before writing.
    let parsed = Automation::parse(&path, &text)?;
    for p in parsed.connectors() {
        env.registry.require(&p)?;
    }
    std::fs::write(&path, text)?;
    println!("created {} ({})", path.display(), if a.enabled { "enabled" } else { "disabled" });
    if !a.enabled {
        println!("try it:   kiwi automations run {} --dry-run", a.name);
        println!("then:     kiwi automations enable {}", a.name);
    }
    Ok(())
}
