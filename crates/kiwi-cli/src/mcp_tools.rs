//! The tools behind `kiwi mcp`. Each tool returns text (usually pretty JSON)
//! or an error that is shown to Claude as a failed tool call.

use crate::{automations, connectors, init};
use anyhow::{bail, ensure, Context, Result};
use kiwi_core::automation::{self, Automation};
use kiwi_core::builtin::{self, AUTOMATION_GUIDE, CONNECTOR_GUIDE};
use kiwi_core::config::{is_valid_name, ProjectConfig};
use kiwi_core::connector::Connector;
use kiwi_core::db::{Run, RunFilter, RunStatus};
use kiwi_core::{config_edit, dashboard, lookup, scripts, secret, skills};
use kiwi_engine::{login, Request};
use kiwi_runner::Env;
use serde_json::{json, Map, Value};
use std::path::{Component, Path, PathBuf};

/// Longest text a tool returns; logs and fetch results are cut to this.
const MAX_TEXT: usize = 80_000;

struct Tool {
    name: &'static str,
    description: &'static str,
    schema: Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

fn tools() -> Vec<Tool> {
    let t = |name, description, schema| Tool { name, description, schema };
    let none = || obj(json!({}), &[]);
    let name = || json!({ "type": "string", "description": "Automation name (its file name without .md)" });
    let run_id = || json!({ "type": "string", "description": "Run id" });
    let connector = || json!({ "type": "string", "description": "Connector id" });
    let files = || {
        json!({
            "type": "array",
            "description": "Files to write, relative to the connector folder",
            "items": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "e.g. connector.toml, bin/linear, skills/fix/SKILL.md" },
                    "content": { "type": "string" },
                    "executable": { "type": "boolean", "description": "chmod +x (automatic for bin/* and the manifest's command)" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        })
    };
    let files_skill = || {
        json!({
            "type": "array",
            "description": "Files to write, relative to the skill folder",
            "items": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "e.g. SKILL.md, scripts/check.sh, reference.md" },
                    "content": { "type": "string" },
                    "executable": { "type": "boolean", "description": "chmod +x (automatic for scripts/*, bin/* and files starting with #!)" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        })
    };
    let build = || json!({ "type": "boolean", "description": "Run `cargo build --release` if there is a Cargo.toml (default true)" });
    vec![
        // Engine.
        t("status", "Engine state (running, paused, active runs, next fire times per automation) and the most recent runs.", none()),
        t("set_paused", "Pause or resume scheduling in the running engine. Manual runs still work while paused.",
            obj(json!({ "paused": { "type": "boolean" } }), &["paused"])),
        t("doctor", "Check that claude, git, the sandbox, projects, connectors and automations are set up correctly.", none()),
        t("init", "Create kiwi.toml if missing, install the built-in connectors and example automations.",
            obj(json!({ "force": { "type": "boolean", "description": "Overwrite built-in connector files with the bundled versions" } }), &[])),
        t("start_at_login", "Turn starting kiwi at login on or off (the Kiwi app if installed, otherwise headless `kiwi up`).",
            obj(json!({ "enabled": { "type": "boolean" } }), &["enabled"])),
        // Automations.
        t("automation_guide", "The automation file format: every frontmatter option, triggers, templates. Read before writing an automation.", none()),
        t("automations_list", "All automations with enabled state, trigger, next fire time, last run and errors.", none()),
        t("automation_get", "One automation: its raw file, parsed settings, target projects, schedule and recent runs.",
            obj(json!({ "name": name() }), &["name"])),
        t("automation_write", "Create or replace an automation from its full markdown (YAML frontmatter + prompt body). Validated before it is saved, including the trigger query and action args against the fields the connectors declare (see connector_get). Create new automations with `enabled: false`.",
            obj(json!({
                "name": name(),
                "content": { "type": "string", "description": "The whole file: ---\\n<yaml>\\n---\\n<prompt>" },
                "replace": { "type": "boolean", "description": "Allow overwriting an existing automation (default false)" }
            }), &["name", "content"])),
        t("automation_set_enabled", "Enable or disable an automation. Only enable when the user agrees.",
            obj(json!({ "name": name(), "enabled": { "type": "boolean" } }), &["name", "enabled"])),
        t("automation_remove", "Delete an automation file and its dedupe state.",
            obj(json!({ "name": name(), "purge": { "type": "boolean", "description": "Also delete its run history" } }), &["name"])),
        t("automation_dry_run", "Render the prompts of the runs an automation would start now (fetches items but records nothing).",
            obj(json!({ "name": name(), "project": { "type": "string" }, "item": { "type": "string", "description": "Only this item id" } }), &["name"])),
        t("automation_run", "Start an automation now in the running engine. Returns the queued run ids.",
            obj(json!({
                "name": name(),
                "project": { "type": "string", "description": "Only this project" },
                "item": { "type": "string", "description": "Only this item id" },
                "all": { "type": "boolean", "description": "Include items that already ran" }
            }), &["name"])),
        // Runs.
        t("runs_list", "Recent runs, newest first.",
            obj(json!({
                "automation": { "type": "string" },
                "project": { "type": "string" },
                "status": { "type": "string", "enum": ["queued", "running", "succeeded", "failed", "skipped"] },
                "limit": { "type": "integer", "description": "Default 20" }
            }), &[])),
        t("run_get", "One run: status, reason, branch, worktree, PR, cost, the item and Claude's final result.",
            obj(json!({ "run": run_id() }), &["run"])),
        t("run_log", "A run's logs. `transcript` (default) is the whole conversation as Markdown; `claude` is a summary of Claude's events; `raw` is the stream-json; `kiwi`, `setup`, `stderr`, `network` and `prompt` are the other logs.",
            obj(json!({
                "run": run_id(),
                "log": { "type": "string", "enum": ["transcript", "claude", "raw", "kiwi", "setup", "stderr", "network", "prompt"] },
                "tail": { "type": "integer", "description": "Only the last N lines" }
            }), &["run"])),
        t("run_rerun", "Run a previous run again with the same inputs, in the running engine.", obj(json!({ "run": run_id() }), &["run"])),
        t("run_cancel_retry", "Cancel a failed run's pending automatic retry.", obj(json!({ "run": run_id() }), &["run"])),
        // Projects.
        t("projects_list", "Registered projects (git repos kiwi runs automations in).", none()),
        t("project_set", "Add a project or change fields of an existing one. Give `remote` (git URL) or `path` (local checkout). Omitted fields keep their value; null removes one.",
            obj(json!({
                "name": { "type": "string" },
                "remote": { "type": ["string", "null"], "description": "Git remote to mirror, e.g. git@github.com:me/webshop.git" },
                "path": { "type": ["string", "null"], "description": "Or a local checkout to mirror from" },
                "base": { "type": ["string", "null"], "description": "Base branch (default main)" },
                "setup": { "type": ["string", "null"], "description": "Shell script run in each fresh worktree" },
                "repo": { "type": ["string", "null"], "description": "owner/name on GitHub, used for routing items" },
                "allowed_domains": { "type": "array", "items": { "type": "string" }, "description": "Extra network domains for runs in this project" }
            }), &["name"])),
        t("project_remove", "Remove a project from kiwi.toml (its mirror and worktrees stay on disk).", obj(json!({ "name": { "type": "string" } }), &["name"])),
        // Settings.
        t("settings_get", "Global settings from kiwi.toml (concurrency, notifications, theme, Claude token, isolation lists) and kiwi's folders.", none()),
        t("settings_set", "Change one global setting. Keys: max_concurrent_runs (integer), notify (bool), theme (system|light|dark), claude_token, claude_bin, open_command, root (strings), protected_branches (string array: branches kiwi never pushes to; each project's base is always protected), dashboard_tones.<tone> (a color for a dashboard tone, e.g. \"#1ed760\", or \"#light/#dark\" for one per theme; null restores Kiwi's) or dashboard_tones (an object of them; replaces all), isolation.allow_read, isolation.allow_write, isolation.allowed_domains, isolation.deny_read (string arrays). null removes a top-level key.",
            obj(json!({
                "key": { "type": "string" },
                "value": { "description": "The new value; null to remove" },
                "store_in_keychain": { "type": "boolean", "description": "For claude_token: store it in the macOS Keychain (default true on macOS)" }
            }), &["key", "value"])),
        // Skills.
        t("skills_list", "Skills automations can use with `skill:`: your own skills in the config skills folder, the bundled ones (e.g. kiwi-pr, which writes pull request text; write your own version to change it) and those of connectors.", none()),
        t("skill_get", "One skill with all its files. Use `<connector>:<skill>` for a connector's skill.",
            obj(json!({ "name": { "type": "string", "description": "e.g. kiwi-pr, release-notes, github:fix-issue" } }), &["name"])),
        t("skill_write", "Create or change a skill in the config skills folder: SKILL.md (frontmatter with `name` and `description`, then instructions) plus any helper files, such as scripts Claude runs during the run (scripts/* and files starting with #! are made executable and Claude may run them). Writing a bundled skill's name (kiwi-pr) makes your own version that replaces it. Files not named keep their content. Use it in an automation with `skill: <name>`.",
            obj(json!({
                "name": { "type": "string", "description": "Skill name: letters, digits, - and _" },
                "files": files_skill(),
                "delete": { "type": "array", "items": { "type": "string" }, "description": "Paths to delete" }
            }), &["name"])),
        t("skill_remove", "Delete a skill from the config skills folder. Removing your version of a bundled skill brings the bundled one back. Refuses when automations use it unless `force`.",
            obj(json!({ "name": { "type": "string" }, "force": { "type": "boolean" } }), &["name"])),
        // Scripts.
        t("scripts_list", "Script actions: small programs in the config scripts folder that automations run as `script.<name>` steps in on_start / on_success / on_failure.", none()),
        t("script_get", "One script's code and the automations that use it.", obj(json!({ "name": { "type": "string" } }), &["name"])),
        t("script_write", "Create or replace a script action. The step's input arrives as JSON on stdin: `args` (the step's rendered arguments), `item`, `project`, `run` (status, pr_url, result, changed_files, …), `actions` (earlier results), `automation` and `now`. Print JSON (or text) as the result, readable later as `{{ actions.script.<name> }}`; exit non-zero to fail the step. Runs in the run's worktree with your normal permissions, not sandboxed, for up to 120s. Start with a comment line describing it. Use as `on_success: [ { script.<name>: { …args } } ]`.",
            obj(json!({
                "file": { "type": "string", "description": "File name with extension, e.g. notify-slack.py, tidy.sh, post.mjs (sh, bash, zsh, py, js/mjs/cjs and rb run with their interpreter; anything else needs a #! line)" },
                "content": { "type": "string" },
                "replace": { "type": "boolean", "description": "Allow overwriting an existing script (default false)" }
            }), &["file", "content"])),
        t("script_test", "Run a script with sample input, as a step would (no run is recorded).",
            obj(json!({
                "name": { "type": "string" },
                "args": { "description": "The step's args" },
                "item": { "type": "object", "description": "Item fields, e.g. {\"title\": \"Fix login\"}" },
                "run": { "type": "object", "description": "Run fields to fake, e.g. {\"status\": \"succeeded\", \"pr_url\": \"https://…\"}" }
            }), &["name"])),
        t("script_remove", "Delete a script. Refuses when automations use it unless `force`.",
            obj(json!({ "name": { "type": "string" }, "force": { "type": "boolean" } }), &["name"])),
        // Dashboards.
        t("dashboards_list", "Automations with a dashboard and their snapshots (newest first), sorted as the app shows them (pinned, then `order`, then title).", none()),
        t("snapshot_get", "One dashboard snapshot: title, summary, the expanded body and the components it used. Leave out `run` for the latest.",
            obj(json!({ "automation": { "type": "string" }, "run": { "type": "string" } }), &["automation"])),
        t("snapshot_remove", "Delete one dashboard snapshot (the run and its log stay). Ask the user first: it can't be undone.",
            obj(json!({ "automation": { "type": "string" }, "run": { "type": "string" } }), &["automation", "run"])),
        t("snapshot_rerender", "Expand a snapshot again with today's component library (e.g. after fixing a library component); local components stay as the run wrote them, and the data is not recomputed. Leave out `run` for the latest. To recompute the data, rerun the automation instead.",
            obj(json!({ "automation": { "type": "string" }, "run": { "type": "string" } }), &["automation"])),
        t("primitives_list", "The primitives dashboard snapshots are built from, with their fields and the style tokens.", none()),
        t("components_list", "The component library: Rhai components (`fn render(props)` returning nodes) every dashboard run can use.", none()),
        t("component_get", "A library component's Rhai source.", obj(json!({ "name": { "type": "string" } }), &["name"])),
        t("component_write", "Add or replace a library component. Only change the library when the user asks: runs can't, and existing snapshots keep their own copy. Start with a `//` comment describing it and its props; it must define `fn render(props)` returning a node or a list of nodes. Test it with component_test.",
            obj(json!({ "name": { "type": "string" }, "source": { "type": "string" } }), &["name", "source"])),
        t("component_promote", "Promote: copy a local component from a snapshot into the library.",
            obj(json!({ "automation": { "type": "string" }, "run": { "type": "string" }, "name": { "type": "string" } }), &["automation", "run", "name"])),
        t("component_test", "Render a component (from the library, or `source`) with sample props: an outline of the result, or its errors.",
            obj(json!({ "name": { "type": "string" }, "source": { "type": "string" }, "props": { "type": "object" } }), &["name"])),
        t("component_remove", "Delete a library component (snapshots that used it keep their copy).", obj(json!({ "name": { "type": "string" } }), &["name"])),
        // Lookup tables.
        t("lookups_list", "Lookup tables: small key → value tables (e.g. `teamleader-links`, repo → Teamleader task) that automations read as `lookups.<name>` when they list them in `lookups:`.", none()),
        t("lookup_get", "A lookup table's rows.", obj(json!({ "table": { "type": "string" } }), &["table"])),
        t("lookup_set", "Set one row of a lookup table (creates the table). `value` null removes the row. A value is usually an object with a `label` for display. Confirm with the user before changing rows they set.",
            obj(json!({ "table": { "type": "string" }, "key": { "type": "string" }, "value": { "description": "Any JSON; null removes the row" }, "description": { "type": "string", "description": "Set the table's description" } }), &["table", "key"])),
        t("lookup_remove", "Delete a whole lookup table.", obj(json!({ "table": { "type": "string" } }), &["table"])),
        // Connectors.
        t("connector_guide", "How to build a connector: the protocol, the manifest and the workflow with these tools. Read before connector_create.", none()),
        t("connectors_list", "Installed connectors with their sources, actions, skills and status.", none()),
        t("connector_get", "One connector: manifest, settings with their current values (secrets hidden), files and status.",
            obj(json!({ "id": connector() }), &["id"])),
        t("connector_choices", "The possible values of a connector field, as {value, label}: an item field for `route` mappings (e.g. Todoist projects for `project_id`), or with `context` a declared query field or action arg (e.g. `source.tasks` + `label`). Use them to fill in automations by name instead of guessing ids.",
            obj(json!({
                "id": connector(),
                "field": { "type": "string", "description": "e.g. project_id" },
                "context": { "type": "string", "description": "`source.<name>` or `action.<name>` for a declared query field or action arg; leave out for item_fields (routing)" },
                "values": { "type": "object", "description": "Values already chosen, for fields with depends_on (e.g. {\"project_id\": \"…\"} for sections)" }
            }), &["id", "field"])),
        t("connector_read_file", "Read a file from a connector's folder.",
            obj(json!({ "id": connector(), "path": { "type": "string" } }), &["id", "path"])),
        t("connector_create", "Create and install a new connector from its files (connector.toml, the executable, README, skills, mcp.json). Validates the manifest, makes the command executable, builds Rust connectors and pings it.",
            obj(json!({ "id": connector(), "files": files(), "build": build() }), &["id", "files"])),
        t("connector_update", "Write or delete files in an installed connector, then validate, rebuild and ping it.",
            obj(json!({
                "id": connector(),
                "files": files(),
                "delete": { "type": "array", "items": { "type": "string" }, "description": "Paths to delete" },
                "build": build()
            }), &["id"])),
        t("connector_configure", "Set one connector setting in [connectors.<id>]. Secrets go to the macOS Keychain by default. null removes the setting.",
            obj(json!({
                "id": connector(),
                "key": { "type": "string" },
                "value": { "type": ["string", "number", "boolean", "null"] },
                "store_in_keychain": { "type": "boolean", "description": "For secret settings (default true on macOS)" }
            }), &["id", "key", "value"])),
        t("connector_test", "Fetch items from a connector source, as an automation would.",
            obj(json!({ "id": connector(), "source": { "type": "string" }, "query": { "type": "object", "description": "Source query, e.g. {\"label\":\"claude\",\"limit\":3}" } }), &["id", "source"])),
        t("connector_act", "Call a connector action directly.",
            obj(json!({
                "id": connector(),
                "action": { "type": "string" },
                "item": { "type": "object", "description": "Item fields, e.g. {\"repo\":\"me/x\",\"number\":1}" },
                "args": { "description": "Action args" }
            }), &["id", "action"])),
        t("connector_fork", "Copy a connector (with source for built-ins) under a new id you can edit.",
            obj(json!({ "id": connector(), "new_id": { "type": "string" }, "build": build() }), &["id", "new_id"])),
        t("connector_add", "Install a connector from a local folder or `git+<url>`.",
            obj(json!({ "source": { "type": "string" }, "build": build() }), &["source"])),
        t("connector_remove", "Uninstall a connector. Refuses when automations use it unless `force`.",
            obj(json!({ "id": connector(), "force": { "type": "boolean" } }), &["id"])),
    ]
}

pub fn list() -> Vec<Value> {
    tools().into_iter().map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.schema })).collect()
}

pub fn call(config_dir: &Path, name: &str, a: &Value) -> Result<String> {
    // Tools that work without a config.
    match name {
        "connector_guide" => return Ok(CONNECTOR_GUIDE.to_string()),
        "automation_guide" => return Ok(AUTOMATION_GUIDE.to_string()),
        "init" => return Ok(init::run_quiet(config_dir, flag(a, "force").unwrap_or(false))?.join("\n")),
        "doctor" => return run_self(config_dir, &["doctor"]),
        _ => {}
    }
    let env = Env::load(config_dir.to_path_buf())?;
    match name {
        "status" => status(&env),
        "set_paused" => {
            let paused = flag(a, "paused").context("`paused` is required")?;
            engine(&env, &Request::Pause { paused })?;
            Ok(if paused { "scheduling paused (manual runs still work)" } else { "scheduling resumed" }.into())
        }
        "start_at_login" => start_at_login(&env, config_dir, flag(a, "enabled").context("`enabled` is required")?),

        "automations_list" => automations_list(&env),
        "automation_get" => automation_get(&env, req(a, "name")?),
        "automation_write" => automation_write(&env, req(a, "name")?, req(a, "content")?, flag(a, "replace").unwrap_or(false)),
        "automation_set_enabled" => {
            let au = automation::find(&env.paths.automations_dir(), req(a, "name")?)?;
            let enabled = flag(a, "enabled").context("`enabled` is required")?;
            Automation::set_enabled(&au.path, enabled)?;
            Ok(format!("{} {}", if enabled { "enabled" } else { "disabled" }, au.name))
        }
        "automation_remove" => {
            let au = automation::find(&env.paths.automations_dir(), req(a, "name")?)?;
            std::fs::remove_file(&au.path)?;
            let db = env.db()?;
            db.forget_automation(&au.name)?;
            let mut out = format!("removed {}", au.path.display());
            if flag(a, "purge").unwrap_or(false) {
                out.push_str(&format!("; deleted {} run record(s)", db.delete_runs_for(&au.name)?));
            }
            Ok(out)
        }
        "automation_dry_run" => {
            let au = automation::find(&env.paths.automations_dir(), req(a, "name")?)?;
            let prompts = automations::dry_run_prompts(&env, &au, opt(a, "project").as_deref(), opt(a, "item").as_deref())?;
            if prompts.is_empty() {
                return Ok("no runs would be started".into());
            }
            Ok(cap_head(&prompts.iter().map(|(h, p)| format!("── {h}\n{}\n", p.trim())).collect::<Vec<_>>().join("\n")))
        }
        "automation_run" => {
            let au = automation::find(&env.paths.automations_dir(), req(a, "name")?)?;
            let v = engine(
                &env,
                &Request::Trigger { automation: au.name.clone(), project: opt(a, "project"), item: opt(a, "item"), all: flag(a, "all").unwrap_or(false) },
            )?;
            let runs = v["runs"].clone();
            if runs.as_array().is_none_or(|r| r.is_empty()) {
                return Ok("nothing new to run (pass all: true to include items that already ran)".into());
            }
            pretty(&json!({ "queued": runs, "follow": "run_get / run_log with these ids" }))
        }

        "runs_list" => {
            let status = match opt(a, "status") {
                Some(s) => {
                    ensure!(["queued", "running", "succeeded", "failed", "skipped"].contains(&s.as_str()), "unknown status `{s}`");
                    Some(RunStatus::parse(&s))
                }
                None => None,
            };
            let runs = env.db()?.list_runs(&RunFilter {
                automation: opt(a, "automation"),
                project: opt(a, "project"),
                status,
                limit: Some(a["limit"].as_u64().unwrap_or(20) as usize),
            })?;
            pretty(&runs.iter().map(run_summary).collect::<Vec<_>>())
        }
        "run_get" => run_get(&env, req(a, "run")?),
        "run_log" => run_log(&env, req(a, "run")?, opt(a, "log").as_deref().unwrap_or("transcript"), a["tail"].as_u64()),
        "run_rerun" => {
            let prev = find_run(&env, req(a, "run")?)?;
            ensure!(prev.project != "-", "run {} was a missed schedule; use automation_run instead", prev.id);
            let v = engine(&env, &Request::Rerun { run: prev.id.clone() })?;
            pretty(&json!({ "queued": v["runs"], "rerun_of": prev.id }))
        }
        "run_cancel_retry" => {
            let r = find_run(&env, req(a, "run")?)?;
            ensure!(r.retry_at.is_some(), "run {} has no pending retry", r.id);
            env.db()?.cancel_retry(&r.id, "retry cancelled")?;
            Ok(format!("cancelled the retry of {}", r.id))
        }

        "projects_list" => pretty(&json!({ "projects": env.cfg.projects, "config": env.paths.config_file() })),
        "project_set" => project_set(&env, a),
        "project_remove" => {
            let n = req(a, "name")?;
            env.cfg.project(n)?;
            config_edit::remove_project(&env.paths.config_file(), n)?;
            Ok(format!("removed project {n} (its mirror and worktrees are still in {})", env.paths.root.display()))
        }

        "settings_get" => settings_get(&env, config_dir),
        "settings_set" => settings_set(&env, req(a, "key")?, &a["value"], flag(a, "store_in_keychain")),

        "skills_list" => skills_list(&env),
        "skill_get" => skill_get(&env, req(a, "name")?),
        "skill_write" => skill_write(&env, req(a, "name")?, &a["files"], &a["delete"]),
        "skill_remove" => skill_remove(&env, req(a, "name")?, flag(a, "force").unwrap_or(false)),

        "dashboards_list" => {
            let (all, _) = kiwi_core::automation::load_all(&env.paths.automations_dir());
            let mut names: Vec<String> = all.iter().filter(|a| a.meta.dashboard.is_some()).map(|a| a.name.clone()).collect();
            for n in dashboard::automations_with_snapshots(&env.paths) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            let opts = |n: &str| all.iter().find(|a| a.name == n).and_then(|a| a.meta.dashboard.clone()).unwrap_or_default();
            let title = |n: &str| all.iter().find(|a| a.name == n).and_then(|a| a.dashboard_title()).unwrap_or_else(|| n.to_string());
            names.sort_by_cached_key(|n| dashboard::sort_key(&opts(n), &title(n)));
            let out: Vec<Value> = names
                .iter()
                .map(|n| {
                    let ids = dashboard::snapshot_ids(&env.paths, n);
                    let latest = ids.first().and_then(|id| dashboard::load(&env.paths, n, id).ok());
                    let o = opts(n);
                    json!({
                        "automation": n,
                        "title": title(n),
                        "pinned": o.pinned,
                        "order": o.order,
                        "keep": o.keep,
                        "snapshots": ids,
                        "latest": latest.map(|s| json!({ "run": s.run_id, "title": s.title, "summary": s.summary })),
                    })
                })
                .collect();
            pretty(&json!(out))
        }
        "snapshot_get" => {
            let automation = req(a, "automation")?;
            let run = match a["run"].as_str() {
                Some(r) => r.to_string(),
                None => dashboard::snapshot_ids(&env.paths, automation).into_iter().next().with_context(|| format!("`{automation}` has no snapshots"))?,
            };
            pretty(&serde_json::to_value(dashboard::load(&env.paths, automation, &run)?)?)
        }
        "snapshot_remove" => {
            let (automation, run) = (req(a, "automation")?, req(a, "run")?);
            dashboard::remove_snapshot(&env.paths, automation, run)?;
            Ok(format!("removed the snapshot of run {run} from `{automation}`"))
        }
        "snapshot_rerender" => {
            let automation = req(a, "automation")?;
            let run = match a["run"].as_str() {
                Some(r) => r.to_string(),
                None => dashboard::snapshot_ids(&env.paths, automation).into_iter().next().with_context(|| format!("`{automation}` has no snapshots"))?,
            };
            match dashboard::rerender(&env.paths, automation, &run) {
                Ok(snap) => {
                    let used: Vec<String> = snap.components.iter().map(|(n, c)| format!("{n} ({})", c.origin)).collect();
                    Ok(format!("re-rendered `{}` (run {run}). Components: {}\n\nOutline:\n{}", snap.title, if used.is_empty() { "none".into() } else { used.join(", ") }, dashboard::outline(&snap.body)))
                }
                Err(errors) => bail!("the snapshot was not changed:\n- {}", errors.join("\n- ")),
            }
        }
        "primitives_list" => Ok(crate::mcp_dashboard::primitives_text()),
        "components_list" => pretty(&json!(dashboard::library(&env.paths.components_dir())
            .into_iter()
            .map(|c| json!({ "name": c.name, "description": c.description }))
            .collect::<Vec<_>>())),
        "component_get" => {
            let n = req(a, "name")?;
            dashboard::library_source(&env.paths.components_dir(), n).with_context(|| format!("no component `{n}` in the library"))
        }
        "component_write" => {
            let n = req(a, "name")?;
            let p = dashboard::write_library(&env.paths.components_dir(), n, req(a, "source")?)?;
            Ok(format!("wrote {}", p.display()))
        }
        "component_promote" => {
            let snap = dashboard::load(&env.paths, req(a, "automation")?, req(a, "run")?)?;
            let n = req(a, "name")?;
            let c = snap.components.get(n).with_context(|| format!("the snapshot has no component `{n}`"))?;
            let p = dashboard::write_library(&env.paths.components_dir(), n, &c.source)?;
            Ok(format!("promoted `{n}` ({}) to {}", c.origin, p.display()))
        }
        "component_test" => match dashboard::render_component(&env.paths.components_dir(), req(a, "name")?, a["source"].as_str(), a.get("props").cloned().unwrap_or(json!({}))) {
            Ok(nodes) => Ok(dashboard::outline(&nodes)),
            Err(errors) => bail!("- {}", errors.join("\n- ")),
        },
        "component_remove" => {
            dashboard::remove_library(&env.paths.components_dir(), req(a, "name")?)?;
            Ok("removed".into())
        }
        "lookups_list" => {
            let dir = env.paths.lookups_dir();
            pretty(&json!(lookup::list(&dir)
                .into_iter()
                .map(|n| {
                    let t = lookup::load(&dir, &n).unwrap_or_default();
                    json!({ "table": n, "description": t.description, "rows": t.rows.len() })
                })
                .collect::<Vec<_>>()))
        }
        "lookup_get" => pretty(&serde_json::to_value(lookup::load(&env.paths.lookups_dir(), req(a, "table")?)?)?),
        "lookup_set" => {
            let dir = env.paths.lookups_dir();
            let table = req(a, "table")?;
            let value = a.get("value").cloned().filter(|v| !v.is_null());
            lookup::set(&dir, table, req(a, "key")?, value)?;
            if let Some(d) = a["description"].as_str() {
                let mut t = lookup::load(&dir, table)?;
                t.description = Some(d.to_string()).filter(|d| !d.trim().is_empty());
                lookup::save(&dir, table, &t)?;
            }
            Ok("saved".into())
        }
        "lookup_remove" => {
            lookup::remove(&env.paths.lookups_dir(), req(a, "table")?)?;
            Ok("removed".into())
        }
        "scripts_list" => scripts_list(&env),
        "script_get" => {
            let sc = scripts::find(&env.paths.scripts_dir(), req(a, "name")?)?;
            pretty(&json!({
                "name": sc.name,
                "file": sc.path,
                "description": sc.description,
                "content": std::fs::read_to_string(&sc.path)?,
                "used_by": script_users(&env, &sc.name),
            }))
        }
        "script_write" => script_write(&env, req(a, "file")?, req(a, "content")?, flag(a, "replace").unwrap_or(false)),
        "script_test" => script_test(&env, req(a, "name")?, a),
        "script_remove" => {
            let sc = scripts::find(&env.paths.scripts_dir(), req(a, "name")?)?;
            let users = script_users(&env, &sc.name);
            if !users.is_empty() && !flag(a, "force").unwrap_or(false) {
                bail!("script `{}` is used by: {} (pass force: true to remove it anyway)", sc.name, users.join(", "));
            }
            std::fs::remove_file(&sc.path)?;
            Ok(format!("removed {}", sc.path.display()))
        }

        "connectors_list" => connectors_list(&env),
        "connector_get" => connector_get(&env, req(a, "id")?),
        "connector_choices" => {
            let id = req(a, "id")?;
            let c = env.registry.require(id)?;
            let config = env.cfg.connector_config(id)?;
            let choices = match opt(a, "context") {
                Some(ctx) => c.field_choices(&ctx, req(a, "field")?, a["values"].as_object().cloned().unwrap_or_default(), config)?,
                None => c.choices(req(a, "field")?, config)?,
            };
            pretty(&choices)
        }
        "connector_read_file" => {
            let c = env.registry.require(req(a, "id")?)?;
            let p = c.dir.join(safe_rel(req(a, "path")?)?);
            let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
            Ok(cap_head(&text))
        }
        "connector_create" => connector_create(&env, req(a, "id")?, &a["files"], flag(a, "build").unwrap_or(true)),
        "connector_update" => connector_update(&env, req(a, "id")?, &a["files"], &a["delete"], flag(a, "build").unwrap_or(true)),
        "connector_configure" => connector_configure(&env, req(a, "id")?, req(a, "key")?, &a["value"], flag(a, "store_in_keychain")),
        "connector_test" => {
            let id = req(a, "id")?;
            let c = env.registry.require(id)?;
            let query = if a["query"].is_null() { json!({}) } else { a["query"].clone() };
            let items = c.fetch(req(a, "source")?, &query, env.cfg.connector_config(id)?)?;
            Ok(cap_head(&format!("{} item(s)\n{}", items.len(), serde_json::to_string_pretty(&items)?)))
        }
        "connector_act" => {
            let id = req(a, "id")?;
            let c = env.registry.require(id)?;
            let item = match &a["item"] {
                Value::Object(fields) => Some(kiwi_connector_sdk::Item { id: "manual".into(), rev: String::new(), fields: fields.clone() }),
                Value::Null => None,
                _ => bail!("`item` must be an object of item fields"),
            };
            let args = a.get("args").cloned().unwrap_or(json!({}));
            let r = c.act(req(a, "action")?, item, Default::default(), args, env.cfg.connector_config(id)?)?;
            pretty(&r)
        }
        "connector_fork" => {
            let c = connectors::fork(&env.paths.connectors_dir(), req(a, "id")?, req(a, "new_id")?, flag(a, "build").unwrap_or(true))?;
            Ok(format!("forked into {}; edit it with connector_update, use it as `{}.<source>` / `{}.<action>`", c.dir.display(), c.id(), c.id()))
        }
        "connector_add" => {
            let c = connectors::add(&env.paths.connectors_dir(), req(a, "source")?, flag(a, "build").unwrap_or(true))?;
            Ok(format!("installed {} → {}\n{}", c.id(), c.dir.display(), ping_line(&c)))
        }
        "connector_remove" => {
            let id = req(a, "id")?;
            let c = env.registry.require(id)?;
            let (all, _) = automation::load_all(&env.paths.automations_dir());
            let users: Vec<String> = all.iter().filter(|au| au.connectors().iter().any(|p| p == id)).map(|au| au.name.clone()).collect();
            if !users.is_empty() && !flag(a, "force").unwrap_or(false) {
                bail!("connector `{id}` is used by: {} (pass force: true to remove it anyway)", users.join(", "));
            }
            std::fs::remove_dir_all(&c.dir)?;
            Ok(format!("removed {id}"))
        }
        _ => bail!("unknown tool `{name}`"),
    }
}

// ── helpers ─────────────────────────────────────────────────────────────

fn req<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    a[k].as_str().filter(|s| !s.trim().is_empty()).with_context(|| format!("`{k}` is required"))
}

fn opt(a: &Value, k: &str) -> Option<String> {
    a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

fn flag(a: &Value, k: &str) -> Option<bool> {
    a[k].as_bool()
}

fn pretty(v: &impl serde::Serialize) -> Result<String> {
    Ok(cap_head(&serde_json::to_string_pretty(v)?))
}

/// Keep the start of long text.
fn cap_head(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.to_string();
    }
    let mut end = MAX_TEXT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… (cut at {MAX_TEXT} characters)", &s[..end])
}

/// Keep the end of long text (logs).
fn cap_tail(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.to_string();
    }
    let mut start = s.len() - MAX_TEXT;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("… (showing the last {MAX_TEXT} characters; use `tail` for less)\n{}", &s[start..])
}

fn engine(env: &Env, r: &Request) -> Result<Value> {
    kiwi_engine::request(&env.paths.socket(), r)
}

/// Run this binary as a CLI command and return what it printed.
fn run_self(config_dir: &Path, args: &[&str]) -> Result<String> {
    let exe = std::env::current_exe()?;
    let out = std::process::Command::new(exe).arg("--config-dir").arg(config_dir).args(args).output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        text.push_str(&format!("\n{}", err.trim()));
    }
    Ok(text)
}

/// Relative path with no `..`, root or prefix components.
fn safe_rel(p: &str) -> Result<PathBuf> {
    let path = Path::new(p);
    ensure!(!p.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_))), "path `{p}` must be relative and stay inside the folder");
    Ok(path.to_path_buf())
}

fn find_run(env: &Env, id: &str) -> Result<Run> {
    env.db()?.get_run(id)?.with_context(|| format!("no run `{id}`"))
}

fn run_summary(r: &Run) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_default();
    if let Value::Object(m) = &mut v {
        m.remove("item_json");
        m.remove("session_id");
        if let Some(Value::String(res)) = m.get_mut("result") {
            if res.chars().count() > 300 {
                *res = format!("{}…", res.chars().take(300).collect::<String>());
            }
        }
        if let (Some(s), Some(f)) = (r.started_at, r.finished_at) {
            m.insert("seconds".into(), json!((f - s).num_seconds()));
        }
    }
    v
}

// ── engine ──────────────────────────────────────────────────────────────

fn status(env: &Env) -> Result<String> {
    let engine = match engine(env, &Request::Status) {
        Ok(mut v) => {
            if let Value::Object(m) = &mut v {
                m.remove("ok");
            }
            json!({ "running": true, "state": v })
        }
        Err(_) => json!({ "running": false, "hint": "open the Kiwi app, or run `kiwi up` for headless" }),
    };
    let runs = env.db()?.list_runs(&RunFilter { limit: Some(5), ..Default::default() })?;
    pretty(&json!({
        "engine": engine,
        "start_at_login": login::is_installed(),
        "recent_runs": runs.iter().map(run_summary).collect::<Vec<_>>(),
    }))
}

fn start_at_login(env: &Env, config_dir: &Path, enabled: bool) -> Result<String> {
    if !enabled {
        login::uninstall(true)?;
        return Ok("kiwi no longer starts at login".into());
    }
    let log = env.paths.logs_dir().join("kiwi.log");
    let (program, args, what) = match login::find_app() {
        Some(app) => (app, vec!["--background".to_string()], "the Kiwi app (menu bar)"),
        None => (
            std::env::current_exe()?,
            vec!["--config-dir".into(), config_dir.to_string_lossy().into_owned(), "up".into(), "--no-check".into()],
            "headless `kiwi up` (no Kiwi app found)",
        ),
    };
    let p = login::install(&program, &args, &log, true)?;
    Ok(format!("kiwi now starts at login: {what} ({})", p.display()))
}

// ── automations ─────────────────────────────────────────────────────────

fn automations_list(env: &Env) -> Result<String> {
    let (all, errors) = automation::load_all(&env.paths.automations_dir());
    let db = env.db()?;
    let next: Map<String, Value> = engine(env, &Request::Status)
        .ok()
        .and_then(|v| v["automations"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| Some((s["name"].as_str()?.to_string(), s["next"].clone())))
        .collect();
    let mut out = vec![];
    for a in &all {
        let last = db.list_runs(&RunFilter { automation: Some(a.name.clone()), limit: Some(1), ..Default::default() })?;
        out.push(json!({
            "name": a.name,
            "enabled": a.meta.enabled,
            "description": a.meta.description,
            "trigger": kiwi_engine::describe_trigger(a),
            "next": next.get(&a.name),
            "last_run": last.first().map(|r| json!({ "id": r.id, "status": r.status, "at": r.created_at })),
            "error": db.last_error(&a.name)?,
        }));
    }
    pretty(&json!({
        "automations": out,
        "invalid_files": errors.iter().map(|(p, e)| json!({ "file": p, "error": format!("{e:#}") })).collect::<Vec<_>>(),
        "folder": env.paths.automations_dir(),
    }))
}

fn automation_get(env: &Env, name: &str) -> Result<String> {
    let a = automation::find(&env.paths.automations_dir(), name)?;
    let db = env.db()?;
    let schedule = a.schedule().map(|s| json!({ "describe": s.describe(), "next": s.next_after(chrono::Local::now()) }));
    let projects = if let Some(r) = &a.meta.route {
        json!(r.describe())
    } else {
        json!(a.target_projects(&env.cfg, &json!({ "item": {} })).unwrap_or_default())
    };
    let runs = db.list_runs(&RunFilter { automation: Some(a.name.clone()), limit: Some(10), ..Default::default() })?;
    pretty(&json!({
        "name": a.name,
        "file": a.path,
        "content": std::fs::read_to_string(&a.path)?,
        "enabled": a.meta.enabled,
        "trigger": kiwi_engine::describe_trigger(&a),
        "schedule": schedule,
        "projects": projects,
        "connectors": a.connectors(),
        "allowed_tools": a.allowed_tools(),
        "error": db.last_error(&a.name)?,
        "seen_items": db.seen_count(&a.name)?,
        "recent_runs": runs.iter().map(run_summary).collect::<Vec<_>>(),
    }))
}

fn automation_write(env: &Env, name: &str, content: &str, replace: bool) -> Result<String> {
    ensure!(is_valid_name(name), "name may only contain letters, digits, `-` and `_`");
    let dir = env.paths.automations_dir();
    let path = dir.join(format!("{name}.md"));
    let existed = path.exists();
    ensure!(!existed || replace, "automation `{name}` already exists (pass replace: true to overwrite it)");
    if !existed {
        // Another file may already use this name in its frontmatter.
        let (all, _) = automation::load_all(&dir);
        if let Some(other) = all.iter().find(|a| a.name == name) {
            bail!("{} already defines an automation named `{name}`", other.path.display());
        }
    }
    let content = if content.ends_with('\n') { content.to_string() } else { format!("{content}\n") };
    let a = Automation::parse(&path, &content)?;
    ensure!(a.name == name, "the frontmatter names it `{}`, but the file would be `{name}.md`; drop `name:` or make them match", a.name);
    for c in a.connectors() {
        env.registry.require(&c)?;
    }
    let mut warnings = vec![];
    let named = match &a.meta.route {
        Some(r) => r.projects(),
        None => a.target_projects(&env.cfg, &json!({ "item": {} })).unwrap_or_default(),
    };
    {
        for p in named {
            if !env.cfg.projects.contains_key(&p) {
                warnings.push(format!("project `{p}` is not in kiwi.toml (add it with project_set)"));
            }
        }
    }
    for sc in a.scripts() {
        scripts::find(&env.paths.scripts_dir(), &sc).context("write it first with script_write")?;
    }
    let check = kiwi_core::connector::check_automation(&a, &env.registry);
    if !check.errors.is_empty() {
        bail!("{} (see connector_get for the declared fields)", check.errors.join("; "));
    }
    warnings.extend(check.warnings);
    std::fs::write(&path, &content)?;
    let mut out = json!({
        "saved": path,
        "action": if existed { "replaced" } else { "created" },
        "enabled": a.meta.enabled,
        "trigger": kiwi_engine::describe_trigger(&a),
        "warnings": warnings,
    });
    if !a.meta.enabled {
        out["next"] = json!("check it with automation_dry_run, then automation_set_enabled when the user agrees");
    }
    pretty(&out)
}

// ── runs ────────────────────────────────────────────────────────────────

fn run_get(env: &Env, id: &str) -> Result<String> {
    let r = find_run(env, id)?;
    let mut v = serde_json::to_value(&r)?;
    if let Some(item) = r.item_json.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()) {
        v["item"] = item;
    }
    if let Value::Object(m) = &mut v {
        m.remove("item_json");
    }
    let logs: Vec<&str> = log_files(env, &r.id).into_iter().filter(|(_, p)| p.exists()).map(|(k, _)| k).collect();
    v["logs"] = json!(logs);
    if let Some(wt) = &r.worktree {
        v["worktree_exists"] = json!(Path::new(wt).exists());
    }
    if let Ok(s) = engine(env, &Request::Status) {
        if let Some(active) = s["active"].as_array().and_then(|a| a.iter().find(|x| x["id"] == r.id.as_str())) {
            v["engine_state"] = active["state"].clone();
        }
    }
    pretty(&v)
}

fn log_files(env: &Env, id: &str) -> Vec<(&'static str, PathBuf)> {
    let dir = env.paths.run_dir(id);
    vec![
        ("transcript", env.paths.transcript_file(id)),
        ("claude", env.paths.log_file(id)),
        ("kiwi", kiwi_runner::run::kiwi_log_file(&env.paths, id)),
        ("setup", dir.join("setup.log")),
        ("stderr", env.paths.stderr_file(id)),
        ("network", dir.join("proxy.log")),
        ("prompt", dir.join("prompt.md")),
    ]
}

fn run_log(env: &Env, id: &str, log: &str, tail: Option<u64>) -> Result<String> {
    let r = find_run(env, id)?;
    let files = log_files(env, &r.id);
    let path = |k: &str| files.iter().find(|(n, _)| *n == k).map(|(_, p)| p.clone()).expect("known log");
    let text = match log {
        "transcript" => match std::fs::read_to_string(path("transcript")) {
            Ok(md) => md,
            Err(_) => {
                // Runs in progress and older runs: render from the stream-json.
                let raw = std::fs::read_to_string(path("claude")).with_context(|| format!("run {} has no Claude log yet", r.id))?;
                let prompt = std::fs::read_to_string(path("prompt")).unwrap_or_default();
                kiwi_runner::transcript::render(&format!("Run {} · {} · {}", r.id, r.automation, r.project), &prompt, &raw)
            }
        },
        "claude" => {
            let raw = std::fs::read_to_string(path("claude")).with_context(|| format!("run {} has no Claude log yet", r.id))?;
            raw.lines().filter_map(crate::pretty::event).collect::<Vec<_>>().join("\n")
        }
        "raw" => std::fs::read_to_string(path("claude")).with_context(|| format!("run {} has no Claude log yet", r.id))?,
        other => {
            ensure!(files.iter().any(|(n, _)| *n == other), "unknown log `{other}`");
            std::fs::read_to_string(path(other)).with_context(|| format!("run {} has no {other} log", r.id))?
        }
    };
    let text = match tail {
        Some(n) => {
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(n as usize)..].join("\n")
        }
        None => text,
    };
    Ok(cap_tail(&text))
}

// ── projects & settings ─────────────────────────────────────────────────

fn project_set(env: &Env, a: &Value) -> Result<String> {
    let name = req(a, "name")?;
    let existing = env.cfg.projects.get(name).cloned();
    let mut p = existing.clone().unwrap_or(ProjectConfig {
        remote: None,
        path: None,
        base: "main".into(),
        setup: None,
        repo: None,
        allowed_domains: vec![],
    });
    let field = |k: &str, cur: Option<String>| -> Option<String> {
        match a.get(k) {
            None => cur,
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        }
    };
    p.remote = field("remote", p.remote.take());
    p.path = field("path", p.path.take());
    p.setup = field("setup", p.setup.take());
    p.repo = field("repo", p.repo.take());
    if let Some(b) = field("base", Some(p.base.clone())) {
        p.base = b;
    } else {
        p.base = "main".into();
    }
    if let Some(d) = a.get("allowed_domains") {
        p.allowed_domains = d.as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    }
    ensure!(p.remote.is_some() || p.path.is_some(), "a project needs `remote` (git URL) or `path` (local checkout)");
    config_edit::set_project(&env.paths.config_file(), name, &p)?;
    let saved = kiwi_core::KiwiConfig::load(&env.paths.config_dir)?.projects.get(name).cloned();
    pretty(&json!({ "action": if existing.is_some() { "updated" } else { "added" }, "project": name, "config": saved }))
}

fn mask(v: &Option<String>) -> Value {
    match v {
        Some(s) if secret::is_reference(s) => json!(s),
        Some(_) => json!("<set, hidden>"),
        None => Value::Null,
    }
}

fn settings_get(env: &Env, config_dir: &Path) -> Result<String> {
    let mut v = serde_json::to_value(&env.cfg)?;
    if let Value::Object(m) = &mut v {
        m.remove("connectors");
        m.remove("projects");
        m.insert("claude_token".into(), mask(&env.cfg.claude_token));
    }
    pretty(&json!({
        "settings": v,
        "config_file": env.paths.config_file(),
        "config_dir": config_dir,
        "root": env.paths.root,
        "start_at_login": login::is_installed(),
        "note": "projects: projects_list; connector settings: connector_get",
    }))
}

fn settings_set(env: &Env, key: &str, value: &Value, keychain: Option<bool>) -> Result<String> {
    let file = env.paths.config_file();
    if let Some(list) = key.strip_prefix("isolation.") {
        ensure!(["allow_read", "allow_write", "allowed_domains", "deny_read"].contains(&list), "unknown isolation list `{list}`");
        let items: Vec<String> = value
            .as_array()
            .context("isolation lists take an array of strings")?
            .iter()
            .map(|x| x.as_str().map(String::from).context("isolation lists take an array of strings"))
            .collect::<Result<_>>()?;
        config_edit::set_isolation_list(&file, list, &items)?;
        return Ok(format!("set isolation.{list} = {items:?}"));
    }
    if let Some(tone) = key.strip_prefix("dashboard_tones.") {
        ensure!(dashboard::TONES.contains(&tone), "`{tone}` is not a tone; tones are {}", dashboard::TONES.join(", "));
        let color = match value {
            Value::Null => None,
            v => {
                let c = v.as_str().context("a tone color is a string like \"#1ed760\" or \"#light/#dark\"")?;
                dashboard::parse_tone_color(c)?;
                Some(c.trim())
            }
        };
        config_edit::set_table_string(&file, "dashboard_tones", tone, color)?;
        return Ok(match color {
            Some(c) => format!("set dashboard_tones.{tone} = {c} (every dashboard uses it from now on)"),
            None => format!("removed dashboard_tones.{tone}: the tone is Kiwi's own color again"),
        });
    }
    if key == "dashboard_tones" {
        let map: std::collections::BTreeMap<String, String> = match value {
            Value::Null => Default::default(),
            v => serde_json::from_value(v.clone()).context("dashboard_tones takes an object: tone → \"#rrggbb\" or \"#light/#dark\"")?,
        };
        dashboard::check_tone_colors(&map)?;
        for t in dashboard::TONES {
            config_edit::set_table_string(&file, "dashboard_tones", t, map.get(*t).map(|c| c.trim()))?;
        }
        return Ok(if map.is_empty() { "removed every dashboard tone color: Kiwi's own colors again".into() } else { format!("set dashboard_tones to {map:?}") });
    }
    if key == "protected_branches" {
        let items: Vec<String> = value
            .as_array()
            .context("protected_branches takes an array of strings")?
            .iter()
            .map(|x| x.as_str().map(String::from).context("protected_branches takes an array of strings"))
            .collect::<Result<_>>()?;
        config_edit::set_global(&file, key, Some(items.iter().collect::<toml_edit::Array>().into()))?;
        return Ok(format!("set protected_branches = {items:?} (each project's base branch is always protected)"));
    }
    let new: Option<toml_edit::Value> = match (key, value) {
        (_, Value::Null) => None,
        ("max_concurrent_runs", v) => Some(v.as_i64().context("max_concurrent_runs takes an integer")?.into()),
        ("notify", v) => Some(v.as_bool().context("notify takes true or false")?.into()),
        ("theme", v) => {
            let t = v.as_str().context("theme takes a string")?;
            ensure!(["system", "light", "dark"].contains(&t), "theme is system, light or dark");
            Some(t.into())
        }
        ("claude_token", v) => {
            let t = v.as_str().context("claude_token takes a string")?;
            let use_kc = keychain.unwrap_or(cfg!(target_os = "macos"));
            Some(if use_kc && !secret::is_reference(t) { secret::store_keychain("kiwi-claude", t)? } else { t.to_string() }.into())
        }
        ("claude_bin" | "open_command" | "root", v) => Some(v.as_str().with_context(|| format!("{key} takes a string"))?.into()),
        _ => bail!("unknown setting `{key}`"),
    };
    let shown = match (key, &new) {
        ("claude_token", Some(v)) if !v.as_str().is_some_and(secret::is_reference) => "<hidden>".to_string(),
        (_, Some(v)) => v.to_string(),
        (_, None) => "(removed)".into(),
    };
    config_edit::set_global(&file, key, new)?;
    let mut out = format!("set {key} = {}", shown.trim());
    if key == "max_concurrent_runs" || key == "root" {
        out.push_str(" (takes effect when the engine restarts)");
    }
    Ok(out)
}

// ── connectors ──────────────────────────────────────────────────────────

fn ping_line(c: &Connector) -> String {
    match c.command_path().and_then(|_| c.ping()) {
        Ok(v) => format!("ping ok (protocol {v})"),
        Err(e) => format!("ping failed: {e:#}"),
    }
}

fn connectors_list(env: &Env) -> Result<String> {
    let reg = &env.registry;
    let list: Vec<Value> = reg
        .connectors
        .iter()
        .map(|c| {
            let m = &c.manifest;
            json!({
                "id": m.id,
                "version": m.version,
                "description": m.description,
                "builtin": builtin::get(&m.id).is_some(),
                "item_fields": m.item_fields,
                "sources": m.provides.sources,
                "actions": m.provides.actions,
                "skills": m.provides.skills,
                "mcp": m.provides.mcp,
                "status": ping_line(c),
            })
        })
        .collect();
    pretty(&json!({
        "connectors": list,
        "invalid": reg.errors.iter().map(|(d, e)| json!({ "dir": d, "error": e })).collect::<Vec<_>>(),
        "folder": env.paths.connectors_dir(),
    }))
}

fn connector_get(env: &Env, id: &str) -> Result<String> {
    let c = env.registry.require(id)?;
    let configured = env.cfg.connectors.get(id).cloned().unwrap_or_default();
    let settings: Vec<Value> = c
        .manifest
        .settings
        .iter()
        .map(|s| {
            let val = configured.get(&s.key).map(|v| match v.as_str() {
                Some(t) if s.kind == "secret" && !secret::is_reference(t) => json!("<set, hidden>"),
                Some(t) => json!(t),
                None => serde_json::to_value(v).unwrap_or_default(),
            });
            json!({ "key": s.key, "label": s.label, "kind": s.kind, "required": s.required, "help": s.help, "value": val })
        })
        .collect();
    let extra: Vec<&String> = configured.keys().filter(|k| !c.manifest.settings.iter().any(|s| &s.key == *k)).collect();
    let mut files = vec![];
    skills::list_files(&c.dir, &c.dir, &mut files);
    pretty(&json!({
        "manifest": c.manifest,
        "dir": c.dir,
        "builtin": builtin::get(id).is_some(),
        "settings": settings,
        "other_configured_keys": extra,
        "files": files,
        "status": ping_line(c),
    }))
}

struct FileSpec {
    path: PathBuf,
    content: String,
    executable: bool,
}

fn parse_files(v: &Value) -> Result<Vec<FileSpec>> {
    let Some(list) = v.as_array() else {
        ensure!(v.is_null(), "`files` must be an array of {{path, content}}");
        return Ok(vec![]);
    };
    list.iter()
        .map(|f| {
            Ok(FileSpec {
                path: safe_rel(f["path"].as_str().context("each file needs a `path`")?)?,
                content: f["content"].as_str().context("each file needs a `content` string")?.to_string(),
                executable: f["executable"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

fn write_files(dir: &Path, files: &[FileSpec]) -> Result<()> {
    for f in files {
        let p = dir.join(&f.path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, &f.content).with_context(|| format!("writing {}", p.display()))?;
        if f.executable || f.path.starts_with("bin") || f.path.starts_with("scripts") || f.content.starts_with("#!") {
            make_executable(&p)?;
        }
    }
    Ok(())
}

fn make_executable(p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(p)?.permissions();
        perm.set_mode(perm.mode() | 0o755);
        std::fs::set_permissions(p, perm)?;
    }
    Ok(())
}

/// After writing: the manifest's command is executable, Rust builds, ping.
fn finish_connector(dir: &Path, build: bool) -> Result<String> {
    let c = Connector::load(dir)?;
    let cmd = c.dir.join(&c.manifest.command);
    if cmd.is_file() {
        make_executable(&cmd)?;
    }
    let mut out = vec![];
    if build && connectors::build(dir)? {
        out.push("built with cargo".to_string());
    }
    out.push(ping_line(&c));
    let m = &c.manifest;
    out.push(format!(
        "sources: {} · actions: {} · settings: {}",
        if m.provides.sources.is_empty() { "-".into() } else { m.provides.sources.join(", ") },
        if m.provides.actions.is_empty() { "-".into() } else { m.provides.actions.join(", ") },
        if m.settings.is_empty() { "-".into() } else { m.settings.iter().map(|s| s.key.as_str()).collect::<Vec<_>>().join(", ") },
    ));
    for s in &m.provides.skills {
        if !c.skill_dir(s).join("SKILL.md").exists() {
            out.push(format!("warning: skill `{s}` has no skills/{s}/SKILL.md"));
        }
    }
    if m.provides.mcp && !c.dir.join("mcp.json").exists() {
        out.push("warning: provides.mcp is true but there is no mcp.json".into());
    }
    Ok(out.join("\n"))
}

fn connector_create(env: &Env, id: &str, files: &Value, build: bool) -> Result<String> {
    ensure!(is_valid_name(id), "id may only contain letters, digits, `-` and `_`");
    let dir = env.paths.connectors_dir();
    let dest = dir.join(id);
    ensure!(!dest.exists() && env.registry.get(id).is_none(), "connector `{id}` already exists; change it with connector_update");
    let files = parse_files(files)?;
    ensure!(files.iter().any(|f| f.path == Path::new("connector.toml")), "include a connector.toml (see connector_guide)");
    // Stage, validate, then move into place so a bad manifest installs nothing.
    let stage = dir.join(format!(".incoming-{id}"));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage)?;
    let staged = write_files(&stage, &files).and_then(|_| Connector::load(&stage));
    let c = match staged {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(e.context("nothing was installed"));
        }
    };
    if c.id() != id {
        let _ = std::fs::remove_dir_all(&stage);
        bail!("connector.toml says id = \"{}\" but the connector is `{id}`", c.id());
    }
    std::fs::rename(&stage, &dest)?;
    let report = finish_connector(&dest, build).map_err(|e| e.context(format!("installed in {}, but", dest.display())))?;
    Ok(format!(
        "installed {id} → {}\n{report}\nnext: connector_configure for its settings, then connector_test / connector_act",
        dest.display()
    ))
}

fn connector_update(env: &Env, id: &str, files: &Value, delete: &Value, build: bool) -> Result<String> {
    // Also allow fixing a connector whose manifest no longer parses.
    let dir = match env.registry.get(id) {
        Some(c) => c.dir.clone(),
        None => {
            let d = env.paths.connectors_dir().join(safe_rel(id)?);
            ensure!(d.join("connector.toml").exists(), "connector `{id}` is not installed; create it with connector_create");
            d
        }
    };
    let files = parse_files(files)?;
    write_files(&dir, &files)?;
    let mut deleted = vec![];
    for p in delete.as_array().map(|l| l.as_slice()).unwrap_or_default() {
        let rel = safe_rel(p.as_str().context("`delete` takes paths")?)?;
        let full = dir.join(&rel);
        if full.is_dir() {
            std::fs::remove_dir_all(&full)?;
        } else if full.exists() {
            std::fs::remove_file(&full)?;
        } else {
            continue;
        }
        deleted.push(rel.to_string_lossy().into_owned());
    }
    let c = Connector::load(&dir).context("files were written, but connector.toml is invalid")?;
    ensure!(c.id() == id, "connector.toml now says id = \"{}\"; keep it `{id}` (use connector_fork for a new id)", c.id());
    let report = finish_connector(&dir, build)?;
    Ok(format!("updated {id}: wrote {} file(s), deleted {}\n{report}", files.len(), if deleted.is_empty() { "none".into() } else { deleted.join(", ") }))
}

fn connector_configure(env: &Env, id: &str, key: &str, value: &Value, keychain: Option<bool>) -> Result<String> {
    let c = env.registry.require(id)?;
    let setting = c.manifest.settings.iter().find(|s| s.key == key);
    let file = env.paths.config_file();
    let val = match value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => bail!("`value` must be a string, number, boolean or null"),
    };
    let Some(mut v) = val.filter(|v| !v.trim().is_empty()) else {
        config_edit::set_connector_setting(&file, id, key, None)?;
        return Ok(format!("removed [connectors.{id}].{key}"));
    };
    let is_secret = setting.is_some_and(|s| s.kind == "secret");
    let mut shown = v.clone();
    if is_secret && !secret::is_reference(&v) {
        if keychain.unwrap_or(cfg!(target_os = "macos")) {
            v = secret::store_keychain(&format!("kiwi-{id}-{key}"), &v)?;
            shown = v.clone();
        } else {
            shown = "<hidden, stored in kiwi.toml>".into();
        }
    }
    config_edit::set_connector_setting(&file, id, key, Some(&v))?;
    let mut out = format!("set [connectors.{id}].{key} = {shown}");
    if setting.is_none() {
        out.push_str(&format!("\nnote: `{key}` is not one of the connector's declared settings"));
    }
    Ok(out)
}

// ── skills ──────────────────────────────────────────────────────────────

/// Automations whose `skill:` is `name` (a skill in the skills folder).
fn skill_users(env: &Env, name: &str) -> Vec<String> {
    let (all, _) = automation::load_all(&env.paths.automations_dir());
    all.iter().filter(|a| a.meta.skill.as_deref() == Some(name)).map(|a| a.name.clone()).collect()
}

fn skills_list(env: &Env) -> Result<String> {
    let own: Vec<Value> = skills::list(&env.paths.skills_dir())
        .into_iter()
        .map(|s| {
            let used_by = skill_users(env, &s.name);
            let mut v = serde_json::to_value(&s).unwrap_or_default();
            v["use_as"] = json!(if s.kind == "own" { format!("skill: {}", s.name) } else { "used automatically".to_string() });
            v["used_by"] = json!(used_by);
            v
        })
        .collect();
    let connector: Vec<Value> = env
        .registry
        .connectors
        .iter()
        .flat_map(|c| {
            c.manifest.provides.skills.iter().map(move |sk| {
                let description = std::fs::read_to_string(c.skill_dir(sk).join("SKILL.md")).ok().and_then(|t| skills::frontmatter(&t).ok()).and_then(|(_, d)| d);
                json!({ "name": format!("{}:{sk}", c.id()), "description": description, "use_as": format!("skill: {}:{sk}", c.id()) })
            })
        })
        .collect();
    pretty(&json!({
        "skills": own,
        "connector_skills": connector,
        "folder": env.paths.skills_dir(),
        "note": "kiwi-pr is used automatically for pull requests. Change a connector's skill with connector_fork + connector_update, or write your own skill.",
    }))
}

fn skill_get(env: &Env, name: &str) -> Result<String> {
    let read_dir = |dir: &Path| -> Vec<Value> {
        let mut files = vec![];
        skills::list_files(dir, dir, &mut files);
        files
            .into_iter()
            .map(|f| match std::fs::read_to_string(dir.join(&f)) {
                Ok(c) => json!({ "path": f, "content": c }),
                Err(_) => json!({ "path": f, "content": null, "note": "not text" }),
            })
            .collect()
    };
    if let Some((cid, sk)) = name.split_once(':') {
        let c = env.registry.require(cid)?;
        ensure!(c.manifest.provides.skills.iter().any(|s| s == sk), "connector `{cid}` has no skill `{sk}` (has: {})", c.manifest.provides.skills.join(", "));
        return pretty(&json!({ "name": name, "kind": "connector", "dir": c.skill_dir(sk), "files": read_dir(&c.skill_dir(sk)) }));
    }
    let info = skills::list(&env.paths.skills_dir()).into_iter().find(|s| s.name == name).with_context(|| format!("no skill `{name}` (see skills_list)"))?;
    let files = match &info.dir {
        Some(d) => read_dir(d),
        None => skills::bundled(name).map(|b| b.files.iter().map(|(p, c)| json!({ "path": p, "content": c })).collect()).unwrap_or_default(),
    };
    pretty(&json!({ "name": name, "kind": info.kind, "dir": info.dir, "files": files, "used_by": skill_users(env, name) }))
}

fn skill_write(env: &Env, name: &str, files: &Value, delete: &Value) -> Result<String> {
    ensure!(is_valid_name(name), "name may only contain letters, digits, `-` and `_` (connector skills are changed with connector_fork + connector_update)");
    let dir = env.paths.skills_dir().join(name);
    let files = parse_files(files)?;
    let deletes: Vec<PathBuf> = delete
        .as_array()
        .map(|l| l.iter().map(|p| safe_rel(p.as_str().context("`delete` takes paths")?)).collect::<Result<Vec<_>>>())
        .transpose()?
        .unwrap_or_default();
    ensure!(!deletes.iter().any(|d| d == Path::new("SKILL.md")), "a skill needs its SKILL.md; use skill_remove to delete the skill");
    let existed = dir.join("SKILL.md").is_file();
    // Check the SKILL.md the skill will have before touching anything.
    let skill_md = match files.iter().find(|f| f.path == Path::new("SKILL.md")) {
        Some(f) => f.content.clone(),
        None if existed => std::fs::read_to_string(dir.join("SKILL.md"))?,
        None => match skills::bundled(name) {
            Some(b) => b.files.iter().find(|(p, _)| *p == "SKILL.md").map(|(_, c)| c.to_string()).unwrap_or_default(),
            None => bail!("a new skill needs a SKILL.md: frontmatter with `name: {name}` and a `description`, then the instructions"),
        },
    };
    skills::validate(name, &skill_md)?;
    let mut notes = vec![];
    if !existed {
        // Your version of a bundled skill starts from the bundled files.
        if skills::write_bundled(name, &dir)? {
            notes.push(format!("made your own version of the bundled `{name}`; it replaces the bundled one (skill_remove brings it back)"));
        }
    }
    std::fs::create_dir_all(&dir)?;
    write_files(&dir, &files)?;
    let mut deleted = vec![];
    for rel in deletes {
        let full = dir.join(&rel);
        if full.is_dir() {
            std::fs::remove_dir_all(&full)?;
        } else if full.exists() {
            std::fs::remove_file(&full)?;
        } else {
            continue;
        }
        deleted.push(rel.to_string_lossy().into_owned());
    }
    let mut all = vec![];
    skills::list_files(&dir, &dir, &mut all);
    let exec = skills::executables(&dir);
    pretty(&json!({
        "saved": dir,
        "action": if existed { "updated" } else { "created" },
        "files": all,
        "deleted": deleted,
        "runnable_by_claude": exec,
        "notes": notes,
        "use_as": if skills::bundled(name).is_some() { "used automatically".to_string() } else { format!("skill: {name}") },
        "used_by": skill_users(env, name),
    }))
}

fn skill_remove(env: &Env, name: &str, force: bool) -> Result<String> {
    ensure!(is_valid_name(name), "connector skills are removed with connector_update");
    let dir = env.paths.skills_dir().join(name);
    if !dir.join("SKILL.md").is_file() {
        if skills::bundled(name).is_some() {
            bail!("`{name}` is bundled with kiwi and has no version of yours to remove");
        }
        bail!("no skill `{name}` in {}", env.paths.skills_dir().display());
    }
    let bundled = skills::bundled(name).is_some();
    let users = skill_users(env, name);
    if !bundled && !users.is_empty() && !force {
        bail!("skill `{name}` is used by: {} (pass force: true to remove it anyway)", users.join(", "));
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(if bundled { format!("removed your version of {name}; the bundled one is used again") } else { format!("removed {}", dir.display()) })
}

// ── scripts ─────────────────────────────────────────────────────────────

/// Automations with a `script.<name>` action.
fn script_users(env: &Env, name: &str) -> Vec<String> {
    let (all, _) = automation::load_all(&env.paths.automations_dir());
    all.iter().filter(|a| a.scripts().iter().any(|s| s == name)).map(|a| a.name.clone()).collect()
}

fn scripts_list(env: &Env) -> Result<String> {
    let dir = env.paths.scripts_dir();
    let list: Vec<Value> = scripts::list(&dir)
        .into_iter()
        .map(|sc| {
            json!({
                "name": sc.name,
                "file": sc.path,
                "description": sc.description,
                "use_as": format!("script.{}", sc.name),
                "used_by": script_users(env, &sc.name),
            })
        })
        .collect();
    pretty(&json!({ "scripts": list, "folder": dir }))
}

fn script_write(env: &Env, file: &str, content: &str, replace: bool) -> Result<String> {
    let path = Path::new(file);
    ensure!(path.components().count() == 1 && !file.starts_with('.'), "`file` is a plain file name like notify-slack.py");
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    ensure!(is_valid_name(&stem), "the name before the extension may only contain letters, digits, `-` and `_`");
    let dir = env.paths.scripts_dir();
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(file);
    let existed = dest.exists();
    ensure!(!existed || replace, "script `{file}` already exists (pass replace: true to overwrite it)");
    if let Some(other) = scripts::list(&dir).into_iter().find(|sc| sc.name == stem && sc.path != dest) {
        bail!("{} already uses the name `{stem}`; remove it or pick another name", other.path.display());
    }
    let mut warnings = vec![];
    if scripts::interpreter(&dest).is_none() && !content.starts_with("#!") {
        warnings.push("no known extension and no #! line: kiwi can't tell how to run it".to_string());
    }
    if scripts::description(content).is_none() {
        warnings.push("start with a comment line saying what it does; it is shown in scripts_list".to_string());
    }
    let content = if content.ends_with('\n') { content.to_string() } else { format!("{content}\n") };
    std::fs::write(&dest, &content)?;
    make_executable(&dest)?;
    pretty(&json!({
        "saved": dest,
        "action": if existed { "replaced" } else { "created" },
        "use_as": format!("on_success:\n  - script.{stem}: {{ …args }}"),
        "warnings": warnings,
        "next": "try it with script_test",
        "used_by": script_users(env, &stem),
    }))
}

fn script_test(env: &Env, name: &str, a: &Value) -> Result<String> {
    let dir = env.paths.scripts_dir();
    let sc = scripts::find(&dir, name)?;
    let mut run = json!({
        "id": "test", "branch": "kiwi/test/test", "worktree": null, "status": "succeeded", "changed": false,
        "pushed": false, "pr_url": null, "result": null, "cost_usd": null, "attempt": 1, "retry_of": null,
        "commits": [], "changed_files": [], "diff_stat": "",
    });
    if let Some(o) = a["run"].as_object() {
        for (k, v) in o {
            run[k] = v.clone();
        }
    }
    let input = json!({
        "args": a.get("args").cloned().unwrap_or(json!({})),
        "item": a.get("item").cloned().unwrap_or(json!({})),
        "project": { "name": "test", "base": "main", "repo": null },
        "run": run,
        "actions": {},
        "automation": { "name": "test", "trigger": "test" },
        "now": chrono::Local::now().to_rfc3339(),
    });
    let started = std::time::Instant::now();
    let result = scripts::run(&sc, &input, &dir, scripts::TIMEOUT)?;
    pretty(&json!({ "result": result, "seconds": started.elapsed().as_secs_f32(), "input": input }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("kiwi.toml"), format!("root = \"{}\"\nnotify = false\n", dir.path().join("root").display())).unwrap();
        (dir, cfg)
    }

    const SCRIPT: &str = "#!/bin/sh\nread line\ncase \"$line\" in\n  *'\"op\":\"fetch\"'*) echo '{\"ok\":true,\"items\":[{\"id\":\"hello:1\",\"rev\":\"1\",\"fields\":{\"title\":\"Hello\"}}]}' ;;\n  *) echo '{\"ok\":true,\"protocol\":1}' ;;\nesac\n";

    #[test]
    fn create_configure_test_and_automate_a_connector() {
        let (_d, cfg) = setup();
        let files = json!([
            { "path": "connector.toml", "content": "id = \"hello\"\ncommand = \"bin/hello\"\n[provides]\nsources = [\"things\"]\n[[settings]]\nkey = \"token\"\nkind = \"secret\"\n" },
            { "path": "bin/hello", "content": SCRIPT },
        ]);
        let out = call(&cfg, "connector_create", &json!({ "id": "hello", "files": files })).unwrap();
        assert!(out.contains("ping ok"), "{out}");
        assert!(call(&cfg, "connector_create", &json!({ "id": "hello", "files": files })).is_err());

        let out = call(&cfg, "connector_configure", &json!({ "id": "hello", "key": "token", "value": "s3cret", "store_in_keychain": false })).unwrap();
        assert!(!out.contains("s3cret"), "{out}");
        let got = call(&cfg, "connector_get", &json!({ "id": "hello" })).unwrap();
        assert!(got.contains("<set, hidden>") && !got.contains("s3cret"), "{got}");

        let items = call(&cfg, "connector_test", &json!({ "id": "hello", "source": "things" })).unwrap();
        assert!(items.contains("hello:1"), "{items}");

        // Unsafe paths are refused.
        let bad = json!([{ "path": "../escape", "content": "x" }]);
        assert!(call(&cfg, "connector_update", &json!({ "id": "hello", "files": bad })).is_err());

        call(&cfg, "project_set", &json!({ "name": "demo", "path": "/tmp/demo" })).unwrap();
        let content = "---\ntrigger:\n  source: hello.things\n  poll: every 15m\nprojects: [demo]\nuses: [hello]\nenabled: false\n---\nDo {{ item.title }}\n";
        let out = call(&cfg, "automation_write", &json!({ "name": "greet", "content": content })).unwrap();
        assert!(out.contains("created"), "{out}");
        assert!(call(&cfg, "automation_write", &json!({ "name": "greet", "content": content })).is_err());
        let prompts = call(&cfg, "automation_dry_run", &json!({ "name": "greet" })).unwrap();
        assert!(prompts.contains("Do Hello"), "{prompts}");
        call(&cfg, "automation_set_enabled", &json!({ "name": "greet", "enabled": true })).unwrap();
        assert!(call(&cfg, "automations_list", &json!({})).unwrap().contains("\"enabled\": true"));

        // A connector in use isn't removed without force.
        assert!(call(&cfg, "connector_remove", &json!({ "id": "hello" })).is_err());
        call(&cfg, "connector_remove", &json!({ "id": "hello", "force": true })).unwrap();
    }

    #[test]
    fn bad_manifest_installs_nothing() {
        let (_d, cfg) = setup();
        let files = json!([{ "path": "connector.toml", "content": "id = \"x\"\n" }]);
        assert!(call(&cfg, "connector_create", &json!({ "id": "x", "files": files })).is_err());
        let env = Env::load(cfg.clone()).unwrap();
        assert!(!env.paths.connectors_dir().join("x").exists());
        assert!(!env.paths.connectors_dir().join(".incoming-x").exists());
    }

    #[test]
    fn skills_override_and_scripts() {
        let (_d, cfg) = setup();
        let env = Env::load(cfg.clone()).unwrap();
        let list = call(&cfg, "skills_list", &json!({})).unwrap();
        assert!(list.contains("\"kiwi-pr\"") && list.contains("\"bundled\""), "{list}");

        // A new skill needs a valid SKILL.md; nothing is written otherwise.
        let bad = json!([{ "path": "SKILL.md", "content": "---\nname: other\ndescription: x\n---\nhi" }]);
        assert!(call(&cfg, "skill_write", &json!({ "name": "notes", "files": bad })).is_err());
        assert!(!env.paths.skills_dir().join("notes").exists());
        let good = json!([
            { "path": "SKILL.md", "content": "---\nname: notes\ndescription: Write release notes\n---\nRun scripts/count.sh" },
            { "path": "scripts/count.sh", "content": "echo 3" },
        ]);
        let out = call(&cfg, "skill_write", &json!({ "name": "notes", "files": good })).unwrap();
        assert!(out.contains("scripts/count.sh") && out.contains("skill: notes"), "{out}");
        assert!(skills::executables(&env.paths.skills_dir().join("notes")).contains(&"scripts/count.sh".to_string()));
        assert!(call(&cfg, "skill_get", &json!({ "name": "notes" })).unwrap().contains("echo 3"));

        // Changing one file of kiwi-pr makes your own version from the bundled one.
        let extra = json!([{ "path": "style.md", "content": "Use emoji" }]);
        let out = call(&cfg, "skill_write", &json!({ "name": "kiwi-pr", "files": extra })).unwrap();
        assert!(out.contains("own version"), "{out}");
        let got = call(&cfg, "skill_get", &json!({ "name": "kiwi-pr" })).unwrap();
        assert!(got.contains("\"override\"") && got.contains("Use emoji") && got.contains("name: kiwi-pr"), "{got}");
        assert!(call(&cfg, "skill_remove", &json!({ "name": "kiwi-pr" })).unwrap().contains("bundled one is used again"));
        assert!(call(&cfg, "skill_remove", &json!({ "name": "kiwi-pr" })).is_err());

        // Scripts: write, test, use in an automation, refuse removal while used.
        let code = "# Echo the args back\nread input\necho \"$input\"\n";
        call(&cfg, "script_write", &json!({ "file": "echo.sh", "content": code })).unwrap();
        assert!(call(&cfg, "script_write", &json!({ "file": "echo.py", "content": "# x\n" })).is_err(), "same name twice");
        let out = call(&cfg, "script_test", &json!({ "name": "echo", "args": { "to": "me" }, "run": { "status": "failed" } })).unwrap();
        assert!(out.contains("\"to\": \"me\"") && out.contains("\"failed\""), "{out}");
        call(&cfg, "project_set", &json!({ "name": "demo", "path": "/tmp/demo" })).unwrap();
        let au = "---\nprojects: [demo]\nskill: notes\non_success:\n  - script.echo: { to: me }\nenabled: false\n---\nGo\n";
        call(&cfg, "automation_write", &json!({ "name": "rel", "content": au })).unwrap();
        let missing = au.replace("script.echo", "script.nope");
        assert!(call(&cfg, "automation_write", &json!({ "name": "rel2", "content": missing })).is_err());
        assert!(call(&cfg, "scripts_list", &json!({})).unwrap().contains("\"rel\""));
        assert!(call(&cfg, "script_remove", &json!({ "name": "echo" })).is_err());
        assert!(call(&cfg, "skill_remove", &json!({ "name": "notes" })).is_err());
    }

    #[test]
    fn dashboards_components_and_lookups() {
        let (_d, cfg) = setup();
        let src = "// A KPI tile: label, n\nfn render(props) { #{ type: \"stat\", label: props.label, value: props.n } }";
        call(&cfg, "component_write", &json!({ "name": "kpi", "source": src })).unwrap();
        assert!(call(&cfg, "components_list", &json!({})).unwrap().contains("A KPI tile"));
        assert_eq!(call(&cfg, "component_test", &json!({ "name": "kpi", "props": { "label": "Hours", "n": 3 } })).unwrap(), "stat Hours · 3\n");
        assert!(call(&cfg, "component_test", &json!({ "name": "kpi", "props": { "label": [1] } })).is_err());
        assert!(call(&cfg, "primitives_list", &json!({})).unwrap().contains("lookup_pick"));

        call(&cfg, "lookup_set", &json!({ "table": "links", "key": "app", "value": { "label": "2933 › Dev" }, "description": "repo → task" })).unwrap();
        assert!(call(&cfg, "lookups_list", &json!({})).unwrap().contains("\"rows\": 1"));
        assert!(call(&cfg, "lookup_get", &json!({ "table": "links" })).unwrap().contains("2933"));
        call(&cfg, "lookup_set", &json!({ "table": "links", "key": "app", "value": null })).unwrap();
        assert!(!call(&cfg, "lookup_get", &json!({ "table": "links" })).unwrap().contains("2933"));
        assert_eq!(call(&cfg, "dashboards_list", &json!({})).unwrap().trim(), "[]");
    }

    #[test]
    fn snapshots_rerender_and_remove() {
        let (_d, cfg) = setup();
        let env = Env::load(cfg.clone()).unwrap();
        call(&cfg, "component_write", &json!({ "name": "kpi", "source": "fn render(props) { #{ type: \"stat\", label: props.label, value: 1 } }" })).unwrap();
        let draft = dashboard::Draft { title: "Week".into(), body: vec![json!({ "type": "kpi", "label": "Hours" })], ..Default::default() };
        dashboard::publish(&env.paths, "weekly", "261208-090000-aaaa", draft).unwrap();
        dashboard::finalize(&env.paths, "weekly", "261208-090000-aaaa").unwrap();
        call(&cfg, "component_write", &json!({ "name": "kpi", "source": "fn render(props) { #{ type: \"text\", text: props.label } }" })).unwrap();
        let out = call(&cfg, "snapshot_rerender", &json!({ "automation": "weekly" })).unwrap();
        assert!(out.contains("text Hours"), "{out}");
        assert!(call(&cfg, "snapshot_get", &json!({ "automation": "weekly" })).unwrap().contains("rerendered_at"));
        call(&cfg, "snapshot_remove", &json!({ "automation": "weekly", "run": "261208-090000-aaaa" })).unwrap();
        assert!(call(&cfg, "snapshot_get", &json!({ "automation": "weekly" })).is_err());
        assert!(call(&cfg, "snapshot_remove", &json!({ "automation": "weekly", "run": "261208-090000-aaaa" })).is_err());
    }

    #[test]
    fn settings_round_trip() {
        let (_d, cfg) = setup();
        call(&cfg, "settings_set", &json!({ "key": "max_concurrent_runs", "value": 3 })).unwrap();
        call(&cfg, "settings_set", &json!({ "key": "isolation.allowed_domains", "value": ["pypi.org"] })).unwrap();
        call(&cfg, "settings_set", &json!({ "key": "claude_token", "value": "tok", "store_in_keychain": false })).unwrap();
        let s = call(&cfg, "settings_get", &json!({})).unwrap();
        assert!(s.contains("\"max_concurrent_runs\": 3") && s.contains("pypi.org") && !s.contains("\"tok\""), "{s}");
        assert!(call(&cfg, "settings_set", &json!({ "key": "max_concurrent_runs", "value": 0 })).is_err());
        assert!(call(&cfg, "settings_set", &json!({ "key": "nope", "value": 1 })).is_err());

        call(&cfg, "settings_set", &json!({ "key": "dashboard_tones.c1", "value": "#112233" })).unwrap();
        call(&cfg, "settings_set", &json!({ "key": "dashboard_tones.bad", "value": "#ff0000/#ff8888" })).unwrap();
        assert!(call(&cfg, "settings_set", &json!({ "key": "dashboard_tones.purple", "value": "#112233" })).is_err());
        assert!(call(&cfg, "settings_set", &json!({ "key": "dashboard_tones.c2", "value": "blue" })).is_err());
        let s = call(&cfg, "settings_get", &json!({})).unwrap();
        assert!(s.contains("#112233") && s.contains("#ff0000/#ff8888"), "{s}");
        call(&cfg, "settings_set", &json!({ "key": "dashboard_tones", "value": { "warn": "#abcdef" } })).unwrap();
        let s = call(&cfg, "settings_get", &json!({})).unwrap();
        assert!(s.contains("#abcdef") && !s.contains("#112233"), "{s}");
        call(&cfg, "settings_set", &json!({ "key": "dashboard_tones", "value": null })).unwrap();
        assert!(!call(&cfg, "settings_get", &json!({})).unwrap().contains("dashboard_tones"));
    }
}
