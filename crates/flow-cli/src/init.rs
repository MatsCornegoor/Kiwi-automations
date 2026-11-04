use anyhow::Result;
use flow_core::{builtin, config::DEFAULT_CONFIG, FlowConfig};
use std::path::Path;

pub const EXAMPLE_AUTOMATION: &str = r#"---
# A daily maintenance pass over every project. Disabled until you enable it:
#   flow automations run example-daily --dry-run
#   flow automations enable example-daily
description: Look for small, safe improvements every weekday morning
trigger:
  schedule: weekdays 09:00
missed_run_grace: 3h
projects: "*"
claude:
  model: sonnet
  max_budget_usd: 2
  timeout: 30m
cleanup: keep-if-changed
enabled: false
---
Look through {{ project.name }} for one small, safe improvement: a typo in the
docs, a missing test for an obvious edge case, or a confusing variable name.

Make at most one focused change, run the tests if you can, and commit it.
If nothing is worth changing, change nothing and say so.
"#;

pub const EXAMPLE_GITHUB: &str = r#"---
# Fix GitHub issues labelled `claude` in the matching project.
# Needs [connectors.github] in flow.toml (or `gh auth login`) and projects with `repo = "owner/name"`.
description: Draft fixes for issues labelled claude
trigger:
  source: github.issues
  query: { label: claude, state: open }
  poll: every 15m
route: "{{ item.repo }}"
uses: [github]
skill: github:fix-issue
push: true
claude:
  model: sonnet
  max_budget_usd: 5
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Skill", "TodoWrite",
                  "Bash(git status:*)", "Bash(git diff:*)", "Bash(git log:*)",
                  "Bash(git add:*)", "Bash(git commit:*)"]
on_success:
  - github.open_pr: { draft: true }
  - github.comment: "flow drafted a fix on `{{ run.branch }}`."
on_failure:
  - github.comment: "flow could not fix this automatically: {{ run.result }}"
enabled: false
---
# {{ item.title }}

{{ item.body }}

Issue: {{ item.url }}
"#;

pub fn run(config_dir: &Path, force: bool) -> Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let cfg_file = config_dir.join("flow.toml");
    if cfg_file.exists() {
        println!("kept      {}", cfg_file.display());
    } else {
        std::fs::write(&cfg_file, DEFAULT_CONFIG)?;
        println!("created   {}", cfg_file.display());
    }
    let cfg = FlowConfig::load(config_dir)?;
    let paths = cfg.paths(config_dir.to_path_buf());
    paths.ensure()?;
    for b in builtin::BUILTINS {
        let written = builtin::install(b, &paths.connectors_dir(), force)?;
        println!("{}  connector {}", if written { "installed" } else { "kept     " }, b.id);
    }
    for (name, text) in [("example-daily.md", EXAMPLE_AUTOMATION), ("example-github.md", EXAMPLE_GITHUB)] {
        let p = paths.automations_dir().join(name);
        if !p.exists() {
            std::fs::write(&p, text)?;
            println!("created   {}", p.display());
        }
    }
    println!("\nroot: {}", paths.root.display());
    println!("next: add a [projects.<name>] section to {}, then `flow doctor`.", cfg_file.display());
    Ok(())
}
