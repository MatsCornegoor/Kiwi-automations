use anyhow::Result;
use kiwi_core::{builtin, config::DEFAULT_CONFIG, KiwiConfig};
use std::path::Path;

pub const EXAMPLE_AUTOMATION: &str = r#"---
# A daily maintenance pass over every project. Disabled until you enable it:
#   kiwi automations run example-daily --dry-run
#   kiwi automations enable example-daily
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
# Needs [connectors.github] in kiwi.toml (or `gh auth login`) and projects with `repo = "owner/name"`.
description: Draft fixes for issues labelled claude
trigger:
  source: github.issues
  query: { label: claude, state: open }
  poll: every 15m
route: "{{ item.repo }}"
uses: [github]
skill: github:fix-issue
claude:
  model: sonnet
  max_budget_usd: 5
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Skill", "TodoWrite",
                  "Bash(git status:*)", "Bash(git diff:*)", "Bash(git log:*)",
                  "Bash(git add:*)", "Bash(git commit:*)"]
pull_request:
  draft: true
on_success:
  - github.comment: "kiwi opened a draft fix: {{ run.pr_url }}"
on_failure:
  - github.comment: "kiwi could not fix this automatically: {{ run.result }}"
enabled: false
---
# {{ item.title }}

{{ item.body }}

Issue: {{ item.url }}
"#;

pub fn run(config_dir: &Path, force: bool) -> Result<()> {
    for line in run_quiet(config_dir, force)? {
        println!("{line}");
    }
    Ok(())
}

/// Like [`run`], but returns the report instead of printing it.
pub fn run_quiet(config_dir: &Path, force: bool) -> Result<Vec<String>> {
    let mut out = vec![];
    std::fs::create_dir_all(config_dir)?;
    let cfg_file = config_dir.join("kiwi.toml");
    let fresh = !cfg_file.exists();
    if !fresh {
        out.push(format!("kept      {}", cfg_file.display()));
    } else {
        std::fs::write(&cfg_file, DEFAULT_CONFIG)?;
        out.push(format!("created   {}", cfg_file.display()));
    }
    let cfg = KiwiConfig::load(config_dir)?;
    let paths = cfg.paths(config_dir.to_path_buf());
    paths.ensure()?;
    for b in builtin::BUILTINS {
        let written = builtin::install(b, &paths.connectors_dir(), force)?;
        out.push(format!("{}  connector {}", if written { "installed" } else { "kept     " }, b.id));
    }
    // Examples only for a new setup, so refreshing connectors (`--force`)
    // never brings back automations you deleted.
    let examples: &[(&str, &str)] = if fresh { &[("example-daily.md", EXAMPLE_AUTOMATION), ("example-github.md", EXAMPLE_GITHUB)] } else { &[] };
    for (name, text) in examples {
        let p = paths.automations_dir().join(name);
        if !p.exists() {
            std::fs::write(&p, *text)?;
            out.push(format!("created   {}", p.display()));
        }
    }
    out.push(String::new());
    out.push(format!("root: {}", paths.root.display()));
    out.push(format!("next: add a [projects.<name>] section to {}, then `kiwi doctor`.", cfg_file.display()));
    Ok(out)
}
