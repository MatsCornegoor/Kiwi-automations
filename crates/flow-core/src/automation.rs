//! Automation files: markdown with YAML frontmatter.

use crate::config::{is_valid_name, FlowConfig};
use crate::schedule::{parse_duration, Schedule};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Automation {
    pub name: String,
    pub path: PathBuf,
    pub meta: Meta,
    /// The prompt template (the markdown body).
    pub prompt: String,
}

/// Frontmatter.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub trigger: Trigger,
    #[serde(default)]
    pub retrigger: Retrigger,
    /// `[a, b]`, `"*"` or a single project name.
    #[serde(default)]
    pub projects: Option<ProjectSel>,
    /// Template rendering to a project name or `repo` (e.g. `{{item.repo}}`).
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub precheck: Option<String>,
    #[serde(default)]
    pub missed_run_grace: Option<String>,
    #[serde(default)]
    pub session: SessionMode,
    /// Connectors whose skills and MCP servers are attached to the run.
    #[serde(default)]
    pub uses: Vec<String>,
    /// `connector:skill` or a skill name already available to Claude.
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub claude: ClaudeOpts,
    #[serde(default)]
    pub isolation: IsolationMode,
    /// Push the branch to the project's remote when the run made commits.
    #[serde(default)]
    pub push: bool,
    /// Commit changes Claude left uncommitted (default true).
    #[serde(default = "yes")]
    pub autocommit: bool,
    #[serde(default)]
    pub on_success: Vec<BTreeMap<String, Value>>,
    #[serde(default)]
    pub on_failure: Vec<BTreeMap<String, Value>>,
    #[serde(default)]
    pub cleanup: Cleanup,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    /// `<connector>.<source>`; omit for a pure schedule.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub query: Value,
    /// Polling interval for sources, e.g. `every 15m`.
    #[serde(default)]
    pub poll: Option<String>,
    /// Preset, cron or RRULE.
    #[serde(default)]
    pub schedule: Option<String>,
    /// On the first poll, run for items that already exist (default) or only
    /// remember them.
    #[serde(default = "yes")]
    pub backfill: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Retrigger {
    #[default]
    Never,
    OnChange,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ProjectSel {
    List(Vec<String>),
    One(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SessionMode {
    #[default]
    Fresh,
    Reuse,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum IsolationMode {
    #[default]
    Standard,
    Strict,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Cleanup {
    Keep,
    #[default]
    KeepIfChanged,
    Delete,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaudeOpts {
    #[serde(default)]
    pub model: Option<String>,
    /// Maximum spend for one run in USD (`--max-budget-usd`).
    #[serde(default)]
    pub max_budget_usd: Option<f64>,
    /// Permission allow rules. Bare `Edit`/`Write` are scoped to the worktree.
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// Extra deny rules.
    #[serde(default)]
    pub denied_tools: Vec<String>,
    /// Extra network domains for this automation.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Appended to Claude's system prompt.
    #[serde(default)]
    pub append_system_prompt: Option<String>,
    /// Maximum wall-clock time for one run (e.g. `30m`).
    #[serde(default)]
    pub timeout: Option<String>,
}

pub const DEFAULT_ALLOWED_TOOLS: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "Edit",
    "Write",
    "TodoWrite",
    "Skill",
    "Bash(git status:*)",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(git add:*)",
    "Bash(git commit:*)",
    "Bash(ls:*)",
];

/// A post-run action, e.g. `github.comment: "Done"`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionSpec {
    pub connector: String,
    pub action: String,
    pub args: Value,
}

impl ActionSpec {
    fn parse_list(list: &[BTreeMap<String, Value>]) -> Result<Vec<ActionSpec>> {
        let mut out = vec![];
        for entry in list {
            if entry.len() != 1 {
                bail!("each action must have exactly one key like `github.comment`");
            }
            let (key, args) = entry.iter().next().unwrap();
            let (connector, action) =
                key.split_once('.').with_context(|| format!("action `{key}` must look like `<connector>.<action>`"))?;
            out.push(ActionSpec { connector: connector.into(), action: action.into(), args: args.clone() });
        }
        Ok(out)
    }
}

/// Split `---\nyaml\n---\nbody`.
pub fn split_frontmatter(text: &str) -> Result<(&str, &str)> {
    let text = text.trim_start_matches('\u{feff}');
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .context("automation must start with a `---` frontmatter block")?;
    let end = rest.find("\n---").context("unterminated frontmatter (missing closing `---`)")?;
    let yaml = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['-']).trim_start_matches(['\r', '\n']);
    Ok((yaml, body))
}

impl Automation {
    pub fn parse(path: &Path, text: &str) -> Result<Self> {
        let (yaml, body) = split_frontmatter(text)?;
        let meta: Meta = serde_yaml::from_str(yaml).context("invalid frontmatter")?;
        let file_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("automation").to_string();
        let name = meta.name.clone().unwrap_or(file_stem);
        if !is_valid_name(&name) {
            bail!("automation name `{name}` may only contain letters, digits, `-` and `_`");
        }
        let a = Automation { name, path: path.to_path_buf(), meta, prompt: body.to_string() };
        a.validate()?;
        Ok(a)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(path, &text).with_context(|| format!("in {}", path.display()))
    }

    fn validate(&self) -> Result<()> {
        let t = &self.meta.trigger;
        if let Some(src) = &t.source {
            if !src.contains('.') {
                bail!("trigger.source must look like `<connector>.<source>`, got `{src}`");
            }
        }
        if t.poll.is_some() && t.schedule.is_some() {
            bail!("use either trigger.poll or trigger.schedule, not both");
        }
        if t.source.is_some() && t.poll.is_none() && t.schedule.is_none() {
            // Manual-only source triggers are allowed but unusual; nothing to validate.
        }
        if let Some(p) = &t.poll {
            parse_duration(p).context("trigger.poll")?;
        }
        if let Some(s) = &t.schedule {
            Schedule::parse(s).context("trigger.schedule")?;
        }
        if let Some(g) = &self.meta.missed_run_grace {
            humantime::parse_duration(g).context("missed_run_grace")?;
        }
        if let Some(t) = &self.meta.claude.timeout {
            humantime::parse_duration(t).context("claude.timeout")?;
        }
        if self.meta.projects.is_none() && self.meta.route.is_none() {
            bail!("set `projects` (list or \"*\") or `route`");
        }
        self.on_success()?;
        self.on_failure()?;
        if self.prompt.trim().is_empty() {
            bail!("the prompt (markdown body) is empty");
        }
        Ok(())
    }

    /// The source connector id and source name, if this is a data-driven automation.
    pub fn source(&self) -> Option<(&str, &str)> {
        self.meta.trigger.source.as_deref().and_then(|s| s.split_once('.'))
    }

    /// The schedule that drives this automation (poll interval or schedule).
    pub fn schedule(&self) -> Option<Schedule> {
        let t = &self.meta.trigger;
        if let Some(p) = &t.poll {
            return parse_duration(p).ok().map(Schedule::Every);
        }
        t.schedule.as_deref().and_then(|s| Schedule::parse(s).ok())
    }

    pub fn grace(&self) -> Option<chrono::Duration> {
        self.meta
            .missed_run_grace
            .as_deref()
            .and_then(|g| humantime::parse_duration(g).ok())
            .and_then(|d| chrono::Duration::from_std(d).ok())
    }

    pub fn timeout(&self) -> std::time::Duration {
        self.meta
            .claude
            .timeout
            .as_deref()
            .and_then(|t| humantime::parse_duration(t).ok())
            .unwrap_or(std::time::Duration::from_secs(60 * 60))
    }

    pub fn on_success(&self) -> Result<Vec<ActionSpec>> {
        ActionSpec::parse_list(&self.meta.on_success).context("on_success")
    }

    pub fn on_failure(&self) -> Result<Vec<ActionSpec>> {
        ActionSpec::parse_list(&self.meta.on_failure).context("on_failure")
    }

    /// Connectors this automation depends on (source, uses, skill, actions).
    pub fn connectors(&self) -> Vec<String> {
        let mut out: Vec<String> = self.meta.uses.clone();
        if let Some((p, _)) = self.source() {
            out.push(p.to_string());
        }
        if let Some((p, _)) = self.meta.skill.as_deref().and_then(|s| s.split_once(':')) {
            out.push(p.to_string());
        }
        for a in self.on_success().unwrap_or_default().into_iter().chain(self.on_failure().unwrap_or_default()) {
            out.push(a.connector);
        }
        out.sort();
        out.dedup();
        out
    }

    pub fn allowed_tools(&self) -> Vec<String> {
        self.meta
            .claude
            .allowed_tools
            .clone()
            .unwrap_or_else(|| DEFAULT_ALLOWED_TOOLS.iter().map(|s| s.to_string()).collect())
    }

    /// Resolve the projects an item should run in.
    pub fn target_projects(&self, cfg: &FlowConfig, item_ctx: &Value) -> Result<Vec<String>> {
        if let Some(route) = &self.meta.route {
            let value = crate::template::render(route, item_ctx)?;
            let value = value.trim();
            if value.is_empty() {
                return Ok(vec![]);
            }
            if cfg.projects.contains_key(value) {
                return Ok(vec![value.to_string()]);
            }
            let matches: Vec<String> = cfg
                .projects
                .iter()
                .filter(|(_, p)| p.repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(value)))
                .map(|(n, _)| n.clone())
                .collect();
            return Ok(matches);
        }
        match &self.meta.projects {
            Some(ProjectSel::One(s)) if s == "*" => Ok(cfg.projects.keys().cloned().collect()),
            Some(ProjectSel::One(s)) => Ok(vec![s.clone()]),
            Some(ProjectSel::List(l)) => Ok(l.clone()),
            None => Ok(vec![]),
        }
    }

    /// Set `enabled:` in the file, preserving everything else.
    pub fn set_enabled(path: &Path, enabled: bool) -> Result<()> {
        let text = std::fs::read_to_string(path)?;
        let (yaml, _) = split_frontmatter(&text)?;
        let mut lines: Vec<String> = yaml.lines().map(String::from).collect();
        let line = format!("enabled: {enabled}");
        if let Some(l) = lines.iter_mut().find(|l| l.starts_with("enabled:")) {
            *l = line;
        } else {
            lines.push(line);
        }
        let new_yaml = lines.join("\n");
        let start = text.find(yaml).context("frontmatter not found")?;
        let new_text = format!("{}{}{}", &text[..start], new_yaml, &text[start + yaml.len()..]);
        Automation::parse(path, &new_text)?;
        std::fs::write(path, new_text)?;
        Ok(())
    }
}

/// Load every `*.md` in the automations folder. Files that fail to parse are
/// returned as errors next to the good ones so one typo doesn't stop the rest.
pub fn load_all(dir: &Path) -> (Vec<Automation>, Vec<(PathBuf, anyhow::Error)>) {
    let mut ok = vec![];
    let mut bad = vec![];
    let Ok(entries) = std::fs::read_dir(dir) else { return (ok, bad) };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    for p in paths {
        match Automation::load(&p) {
            Ok(a) => ok.push(a),
            Err(e) => bad.push((p, e)),
        }
    }
    // Names must be unique.
    let mut seen = std::collections::HashSet::new();
    ok.retain(|a| {
        if seen.insert(a.name.clone()) {
            true
        } else {
            bad.push((a.path.clone(), anyhow::anyhow!("duplicate automation name `{}`", a.name)));
            false
        }
    });
    (ok, bad)
}

pub fn find(dir: &Path, name: &str) -> Result<Automation> {
    let direct = dir.join(format!("{name}.md"));
    if direct.exists() {
        return Automation::load(&direct);
    }
    let path = Path::new(name);
    if path.extension().is_some_and(|e| e == "md") && path.exists() {
        return Automation::load(path);
    }
    let (all, _) = load_all(dir);
    all.into_iter().find(|a| a.name == name).with_context(|| format!("no automation named `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"---
name: fix-labelled-issues
trigger:
  source: github.issues
  query: { label: claude, state: open }
  poll: every 15m
retrigger: on-change
projects: [webshop, api]
precheck: "gh auth status"
missed_run_grace: 2h
uses: [github]
skill: github:fix-issue
claude:
  model: sonnet
  allowed_tools: ["Read", "Edit"]
on_success:
  - github.comment: "Draft fix on branch {{run.branch}}"
cleanup: keep-if-changed
enabled: false
---
Fix {{item.title}}.
"#;

    #[test]
    fn parses_sample() {
        let a = Automation::parse(Path::new("x.md"), SAMPLE).unwrap();
        assert_eq!(a.name, "fix-labelled-issues");
        assert_eq!(a.source(), Some(("github", "issues")));
        assert_eq!(a.meta.retrigger, Retrigger::OnChange);
        assert!(!a.meta.enabled);
        assert_eq!(a.prompt.trim(), "Fix {{item.title}}.");
        assert_eq!(a.meta.trigger.query["label"], "claude");
        let acts = a.on_success().unwrap();
        assert_eq!(acts[0].connector, "github");
        assert_eq!(acts[0].action, "comment");
        assert_eq!(a.connectors(), vec!["github".to_string()]);
        assert!(matches!(a.schedule(), Some(Schedule::Every(_))));
        assert_eq!(a.grace(), Some(chrono::Duration::hours(2)));
    }

    #[test]
    fn rejects_bad_input() {
        let bad = SAMPLE.replace("github.issues", "github");
        assert!(Automation::parse(Path::new("x.md"), &bad).is_err());
        let bad = SAMPLE.replace("poll: every 15m", "poll: every 15m\n  schedule: daily");
        assert!(Automation::parse(Path::new("x.md"), &bad).is_err());
        let bad = SAMPLE.replace("cleanup: keep-if-changed", "cleanup: sometimes");
        assert!(Automation::parse(Path::new("x.md"), &bad).is_err());
        assert!(Automation::parse(Path::new("x.md"), "no frontmatter").is_err());
    }

    #[test]
    fn routing() {
        let cfg = FlowConfig::parse(
            "[projects.webshop]\npath='/x'\nrepo='me/webshop'\n[projects.api]\npath='/y'",
        )
        .unwrap();
        let a = Automation::parse(Path::new("x.md"), SAMPLE).unwrap();
        let ctx = serde_json::json!({"item": {"repo": "me/webshop"}});
        assert_eq!(a.target_projects(&cfg, &ctx).unwrap(), vec!["webshop", "api"]);

        let routed = SAMPLE.replace("projects: [webshop, api]", "route: \"{{item.repo}}\"");
        let a = Automation::parse(Path::new("x.md"), &routed).unwrap();
        assert_eq!(a.target_projects(&cfg, &ctx).unwrap(), vec!["webshop"]);

        let all = SAMPLE.replace("projects: [webshop, api]", "projects: \"*\"");
        let a = Automation::parse(Path::new("x.md"), &all).unwrap();
        assert_eq!(a.target_projects(&cfg, &ctx).unwrap(), vec!["api", "webshop"]);
    }

    #[test]
    fn toggles_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.md");
        std::fs::write(&p, SAMPLE).unwrap();
        Automation::set_enabled(&p, true).unwrap();
        assert!(Automation::load(&p).unwrap().meta.enabled);
        let no_flag = SAMPLE.replace("enabled: false\n", "");
        std::fs::write(&p, no_flag).unwrap();
        Automation::set_enabled(&p, false).unwrap();
        assert!(!Automation::load(&p).unwrap().meta.enabled);
    }
}
