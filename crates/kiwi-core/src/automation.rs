//! Automation files: markdown with YAML frontmatter.

use crate::config::{is_valid_name, KiwiConfig};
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
    /// Pick the project per item: a template rendering to a project name or
    /// `repo` (e.g. `{{item.repo}}`), or a mapping from an item field.
    #[serde(default)]
    pub route: Option<Route>,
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
    /// Connectors of the user's claude.ai account the run may use, with the
    /// tools allowed per connector: `{ "Google Calendar": [list_events] }`.
    #[serde(default)]
    pub claude_ai_connectors: BTreeMap<String, Vec<String>>,
    /// Lookup tables handed to the prompt and actions as `lookups.<name>`,
    /// read when the run starts.
    #[serde(default)]
    pub lookups: Vec<String>,
    /// Runs publish a snapshot to this automation's dashboard.
    #[serde(default)]
    pub dashboard: Option<DashboardOpts>,
    #[serde(default)]
    pub isolation: IsolationMode,
    /// Push the branch to the project's remote when the run made commits.
    #[serde(default)]
    pub push: bool,
    /// Commit changes Claude left uncommitted (default true).
    #[serde(default = "yes")]
    pub autocommit: bool,
    /// Open a pull request with the `kiwi-pr` skill when the run made commits.
    #[serde(default)]
    pub pull_request: Option<PullRequest>,
    /// What a run that made no commits counts as.
    #[serde(default)]
    pub no_changes: NoChanges,
    /// Retry failed runs automatically.
    #[serde(default)]
    pub retry: Option<Retry>,
    /// Actions when a run starts (after the precheck), e.g. mark a task as
    /// in progress. Their results are available to the prompt and later
    /// actions as `actions.<connector>.<action>`.
    #[serde(default)]
    pub on_start: Vec<BTreeMap<String, Value>>,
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
#[serde(deny_unknown_fields)]
pub struct DashboardOpts {
    /// The dashboard's name in the app (default: the automation's name).
    #[serde(default)]
    pub title: Option<String>,
    /// Pinned dashboards come first on the Dashboards page and get their
    /// own entry in the sidebar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Sort position on the Dashboards page (lower first; then by title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
    /// Keep only this many snapshots; older ones are deleted when a new one
    /// is saved. Unset keeps them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PullRequest {
    /// Open as a draft (default true).
    #[serde(default = "yes")]
    pub draft: bool,
}

impl Default for PullRequest {
    fn default() -> Self {
        PullRequest { draft: true }
    }
}

/// What a run counts as when Claude made no commits and left no changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum NoChanges {
    /// Succeed anyway (automations that only comment, triage, ...).
    #[default]
    Succeed,
    /// Mark the run skipped: no actions, no notification.
    Skip,
    /// Mark the run failed (and retry it when `retry` is set).
    Fail,
}

/// Automatic retries for failed runs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    /// Extra attempts after the first run.
    pub max: u32,
    /// Wait before the first retry; doubles for every further attempt.
    #[serde(default)]
    pub delay: Option<String>,
}

pub const DEFAULT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(60);
pub const MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
pub const DEFAULT_STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The skill used for pull requests.
pub const PR_SKILL: &str = "kiwi-pr";
/// Bundled skill for runs that publish a dashboard snapshot.
pub const DASHBOARD_SKILL: &str = "kiwi-dashboard";

/// The MCP server name Claude Code gives a claude.ai connector:
/// `Google Calendar` → `claude_ai_Google_Calendar`.
pub fn claude_ai_server(name: &str) -> String {
    let name = name.trim().strip_prefix("claude.ai ").unwrap_or(name.trim());
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("claude_ai_{clean}")
}

/// `projects: none`: the automation runs in an empty folder, not a project.
pub const PROJECTS_NONE: &str = "none";

/// The project recorded for runs of a project-less automation.
pub const NO_PROJECT: &str = "none";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Retrigger {
    #[default]
    Never,
    OnChange,
}

/// How an item picks its project.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Route {
    /// `route: "{{ item.repo }}"`: renders to a project name or a project's repo.
    Template(String),
    /// `route: { field, map, otherwise }`.
    Map(RouteMap),
}

/// Map the values of one item field to projects:
///
/// ```yaml
/// route:
///   field: project_id
///   map:
///     - { value: 6cqCW2H23RGPCVFP, label: The Youth - APP, project: app-heartheyouth }
///   otherwise: website         # leave out to skip items that match nothing
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RouteMap {
    /// The item field to look at, e.g. `project_id` or `repo`.
    pub field: String,
    #[serde(default)]
    pub map: Vec<RouteRule>,
    /// Project for items whose value has no rule; `None` skips them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RouteRule {
    #[serde(deserialize_with = "string_or_number")]
    pub value: String,
    /// The value's display name (e.g. the Todoist project's name), kept so
    /// the mapping stays readable without asking the connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub project: String,
}

impl RouteMap {
    /// The item's value for `field`, as a string (numbers included).
    pub fn value_of(&self, item_ctx: &Value) -> Option<String> {
        match &item_ctx["item"][&self.field] {
            Value::String(s) => Some(s.clone()),
            Value::Null => None,
            v => Some(v.to_string()),
        }
    }

    /// The rule for a value (case-insensitive, so `HearTheYouth/x` matches `heartheyouth/x`).
    pub fn rule(&self, value: &str) -> Option<&RouteRule> {
        self.map.iter().find(|r| r.value.eq_ignore_ascii_case(value))
    }
}

// By hand, so a mistake in a mapping reports what's wrong instead of
// "did not match any variant".
impl<'de> Deserialize<'de> for Route {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        match serde_yaml::Value::deserialize(d)? {
            serde_yaml::Value::String(t) => Ok(Route::Template(t)),
            v @ serde_yaml::Value::Mapping(_) => serde_yaml::from_value(v).map(Route::Map).map_err(D::Error::custom),
            _ => Err(D::Error::custom("route must be a template string or a mapping with `field` and `map`")),
        }
    }
}

/// Accept `value: 42` as well as `value: "42"`.
fn string_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    use serde::de::Error;
    match serde_yaml::Value::deserialize(d)? {
        serde_yaml::Value::String(s) => Ok(s),
        serde_yaml::Value::Number(n) => Ok(n.to_string()),
        serde_yaml::Value::Bool(b) => Ok(b.to_string()),
        _ => Err(D::Error::custom("value must be text or a number")),
    }
}

impl From<&str> for Route {
    fn from(t: &str) -> Self {
        Route::Template(t.to_string())
    }
}

impl Route {
    /// The template, for template routes.
    pub fn template(&self) -> Option<&str> {
        match self {
            Route::Template(t) => Some(t),
            Route::Map(_) => None,
        }
    }

    /// Every project the route can send items to (for validation).
    pub fn projects(&self) -> Vec<String> {
        match self {
            Route::Template(_) => vec![],
            Route::Map(m) => m.map.iter().map(|r| r.project.clone()).chain(m.otherwise.clone()).collect(),
        }
    }

    /// One line for lists: `The Youth - APP → app-heartheyouth, … · others skipped`.
    pub fn describe(&self) -> String {
        match self {
            Route::Template(t) => format!("route {t}"),
            Route::Map(m) => {
                let rules: Vec<String> =
                    m.map.iter().map(|r| format!("{} → {}", r.label.as_deref().unwrap_or(&r.value), r.project)).collect();
                let rest = match &m.otherwise {
                    Some(p) => format!("others → {p}"),
                    None => "others skipped".into(),
                };
                if rules.is_empty() {
                    rest
                } else {
                    format!("{} · {rest}", rules.join(", "))
                }
            }
        }
    }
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
    /// Stop a session that produced no output for this long (default 15m,
    /// `off` disables it).
    #[serde(default)]
    pub stall_timeout: Option<String>,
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

fn is_off(s: &str) -> bool {
    matches!(s.trim(), "off" | "0" | "none" | "never")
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
        if self.meta.dashboard.as_ref().and_then(|d| d.keep) == Some(0) {
            bail!("dashboard.keep must be at least 1 (leave it out to keep every snapshot)");
        }
        if let Some(t) = &self.meta.claude.timeout {
            humantime::parse_duration(t).context("claude.timeout")?;
        }
        if let Some(t) = self.meta.claude.stall_timeout.as_deref().filter(|t| !is_off(t)) {
            humantime::parse_duration(t).context("claude.stall_timeout")?;
        }
        if let Some(d) = self.meta.retry.as_ref().and_then(|r| r.delay.as_deref()) {
            humantime::parse_duration(d).context("retry.delay")?;
        }
        if self.meta.projects.is_none() && self.meta.route.is_none() {
            bail!("set `projects` (list, \"*\" or `none`) or `route`");
        }
        if self.is_project_less() {
            let m = &self.meta;
            if m.route.is_some() {
                bail!("`projects: none` can't be combined with `route`");
            }
            if m.pull_request.is_some() || m.push {
                bail!("`projects: none` runs have no git repo: remove `pull_request` and `push`");
            }
            if m.no_changes != NoChanges::Succeed {
                bail!("`projects: none` runs have no git repo: remove `no_changes`");
            }
            if m.session == SessionMode::Reuse {
                bail!("`projects: none` runs always start a fresh session: remove `session: reuse`");
            }
        }
        if let Some(Route::Map(m)) = &self.meta.route {
            if m.field.trim().is_empty() {
                bail!("route.field is empty (the item field to map, e.g. `project_id`)");
            }
            if m.map.is_empty() && m.otherwise.is_none() {
                bail!("route.map is empty: add a rule, or `otherwise` for all items");
            }
            for r in &m.map {
                if r.value.trim().is_empty() || r.project.trim().is_empty() {
                    bail!("every route.map rule needs a `value` and a `project`");
                }
            }
        }
        if let Some(l) = self.meta.lookups.iter().find(|l| !is_valid_name(l)) {
            bail!("lookups: `{l}` is not a lookup table name");
        }
        for (name, tools) in &self.meta.claude_ai_connectors {
            if name.trim().is_empty() {
                bail!("claude_ai_connectors: a connector name is empty");
            }
            if tools.is_empty() {
                bail!("claude_ai_connectors.{name}: list the tools the run may use, e.g. [list_events]");
            }
            if let Some(t) = tools.iter().find(|t| t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
                bail!("claude_ai_connectors.{name}: `{t}` is not a tool name");
            }
        }
        self.on_start()?;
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

    /// `None` when stall detection is off.
    pub fn stall_timeout(&self) -> Option<std::time::Duration> {
        match self.meta.claude.stall_timeout.as_deref() {
            Some(t) if is_off(t) => None,
            Some(t) => humantime::parse_duration(t).ok().or(Some(DEFAULT_STALL_TIMEOUT)),
            None => Some(DEFAULT_STALL_TIMEOUT),
        }
    }

    /// How long to wait before retrying a run that failed on `attempt`
    /// (1-based), or `None` when no retry is left. The delay doubles per
    /// attempt and gets ±10% jitter derived from `seed` (the run id), so
    /// the same run always gets the same delay.
    pub fn retry_delay(&self, attempt: u32, seed: &str) -> Option<std::time::Duration> {
        let r = self.meta.retry.as_ref()?;
        if attempt == 0 || attempt > r.max {
            return None;
        }
        let base = r.delay.as_deref().and_then(|d| humantime::parse_duration(d).ok()).unwrap_or(DEFAULT_RETRY_DELAY);
        let grown = base.saturating_mul(1u32 << (attempt - 1).min(20)).min(MAX_RETRY_DELAY);
        // FNV-1a → a factor in [0.9, 1.1].
        let mut h: u64 = 0xcbf29ce484222325;
        for b in seed.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let factor = 0.9 + (h % 2001) as f64 / 10_000.0;
        Some(grown.mul_f64(factor))
    }

    pub fn on_start(&self) -> Result<Vec<ActionSpec>> {
        ActionSpec::parse_list(&self.meta.on_start).context("on_start")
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
        for a in self.actions() {
            if a.connector != crate::scripts::PREFIX {
                out.push(a.connector);
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Every action in on_start, on_success and on_failure (unparsable lists skipped).
    pub fn actions(&self) -> Vec<ActionSpec> {
        let mut out = self.on_start().unwrap_or_default();
        out.extend(self.on_success().unwrap_or_default());
        out.extend(self.on_failure().unwrap_or_default());
        out
    }

    /// Scripts this automation runs as `script.<name>` actions.
    pub fn scripts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.actions().into_iter().filter(|a| a.connector == crate::scripts::PREFIX).map(|a| a.action).collect();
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

    /// Full tool names of the allowed claude.ai connector tools, e.g.
    /// `mcp__claude_ai_Google_Calendar__list_events`.
    pub fn claude_ai_tools(&self) -> Vec<String> {
        self.meta
            .claude_ai_connectors
            .iter()
            .flat_map(|(name, tools)| {
                let server = claude_ai_server(name);
                tools.iter().map(move |t| format!("mcp__{server}__{t}"))
            })
            .collect()
    }

    /// The dashboard's name in the app.
    pub fn dashboard_title(&self) -> Option<String> {
        self.meta.dashboard.as_ref().map(|d| d.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| self.name.clone()))
    }

    /// `projects: none`: runs work in an empty folder without git.
    pub fn is_project_less(&self) -> bool {
        self.meta.route.is_none() && matches!(&self.meta.projects, Some(ProjectSel::One(s)) if s == PROJECTS_NONE)
    }

    /// Resolve the projects an item should run in.
    pub fn target_projects(&self, cfg: &KiwiConfig, item_ctx: &Value) -> Result<Vec<String>> {
        if let Some(Route::Map(m)) = &self.meta.route {
            let rule = m.value_of(item_ctx).and_then(|v| m.rule(&v).map(|r| r.project.clone()));
            return Ok(rule.or_else(|| m.otherwise.clone()).into_iter().collect());
        }
        if let Some(Route::Template(route)) = &self.meta.route {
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
            Some(ProjectSel::One(s)) if s == PROJECTS_NONE => Ok(vec![NO_PROJECT.to_string()]),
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
    fn route_map() {
        let cfg = KiwiConfig::parse("[projects.app]\npath = \"/a\"\n[projects.book]\npath = \"/b\"\n").unwrap();
        let text = "---\ntrigger:\n  source: todoist.tasks\nroute:\n  field: project_id\n  map:\n    - { value: P1, label: The App, project: app }\n    - { value: 42, project: book }\n---\nDo it\n";
        let a = Automation::parse(Path::new("m.md"), text).unwrap();
        let to = |v: serde_json::Value| a.target_projects(&cfg, &serde_json::json!({ "item": { "project_id": v } })).unwrap();
        assert_eq!(to("P1".into()), ["app"]);
        assert_eq!(to("p1".into()), ["app"], "case-insensitive");
        assert_eq!(to(42.into()), ["book"], "numbers match their text");
        assert!(to("other".into()).is_empty(), "unmatched items are skipped by default");
        assert!(to(serde_json::Value::Null).is_empty());
        assert_eq!(a.meta.route.as_ref().unwrap().describe(), "The App → app, 42 → book · others skipped");

        // `otherwise` catches the rest; the file round-trips.
        let with = text.replace("---\nDo it", "  otherwise: book\n---\nDo it");
        let b = Automation::parse(Path::new("m.md"), &with).unwrap();
        assert_eq!(b.target_projects(&cfg, &serde_json::json!({ "item": { "project_id": "x" } })).unwrap(), ["book"]);
        let again = Automation::parse(Path::new("m.md"), &to_markdown(&b.meta, &b.prompt)).unwrap();
        assert_eq!(again.meta.route, b.meta.route);

        // Templates still work.
        let t = Automation::parse(Path::new("t.md"), "---\nroute: \"{{ item.p }}\"\n---\nx\n").unwrap();
        assert!(matches!(t.meta.route, Some(Route::Template(_))));

        for bad in [
            "route:\n  field: \"\"\n  map: [{ value: a, project: app }]\n",
            "route:\n  field: project_id\n",
            "route:\n  field: project_id\n  map: [{ value: a, project: \"\" }]\n",
            "route:\n  field: project_id\n  map: [{ value: a, project: app, extra: 1 }]\n",
        ] {
            assert!(Automation::parse(Path::new("x.md"), &format!("---\n{bad}---\nx\n")).is_err(), "{bad}");
        }
    }

    #[test]
    fn routing() {
        let cfg = KiwiConfig::parse(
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

impl Default for Meta {
    fn default() -> Self {
        Meta {
            name: None,
            description: None,
            trigger: Trigger { backfill: true, ..Default::default() },
            retrigger: Retrigger::Never,
            projects: Some(ProjectSel::One("*".into())),
            route: None,
            precheck: None,
            missed_run_grace: None,
            session: SessionMode::Fresh,
            uses: vec![],
            skill: None,
            claude: ClaudeOpts::default(),
            claude_ai_connectors: BTreeMap::new(),
            dashboard: None,
            lookups: vec![],
            isolation: IsolationMode::Standard,
            push: false,
            autocommit: true,
            pull_request: None,
            no_changes: NoChanges::Succeed,
            retry: None,
            on_start: vec![],
            on_success: vec![],
            on_failure: vec![],
            cleanup: Cleanup::KeepIfChanged,
            enabled: false,
        }
    }
}

fn kebab<T: Serialize>(v: &T) -> serde_yaml::Value {
    serde_yaml::to_value(v).unwrap_or(serde_yaml::Value::Null)
}

/// Write frontmatter + prompt, leaving out everything that equals the
/// default so files written by the app stay short and readable.
pub fn to_markdown(meta: &Meta, prompt: &str) -> String {
    use serde_yaml::{Mapping, Value as Y};
    let s = |v: &str| Y::String(v.to_string());
    let opt = |m: &mut Mapping, k: &str, v: &Option<String>| {
        if let Some(v) = v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            m.insert(s(k), s(v));
        }
    };
    let mut m = Mapping::new();
    opt(&mut m, "name", &meta.name);
    opt(&mut m, "description", &meta.description);

    let t = &meta.trigger;
    let mut tm = Mapping::new();
    opt(&mut tm, "source", &t.source);
    if t.source.is_some() && !t.query.is_null() && t.query.as_object().is_none_or(|o| !o.is_empty()) {
        tm.insert(s("query"), serde_yaml::to_value(&t.query).unwrap_or(Y::Null));
    }
    opt(&mut tm, "poll", &t.poll);
    opt(&mut tm, "schedule", &t.schedule);
    if t.source.is_some() && !t.backfill {
        tm.insert(s("backfill"), Y::Bool(false));
    }
    if !tm.is_empty() {
        m.insert(s("trigger"), Y::Mapping(tm));
    }
    if meta.retrigger != Retrigger::Never {
        m.insert(s("retrigger"), kebab(&meta.retrigger));
    }
    if let Some(Route::Template(r)) = meta.route.as_ref().filter(|r| !matches!(r, Route::Template(t) if t.trim().is_empty())) {
        m.insert(s("route"), s(r));
    } else if let Some(Route::Map(rm)) = &meta.route {
        m.insert(s("route"), serde_yaml::to_value(rm).unwrap_or(Y::Null));
    } else {
        match &meta.projects {
            Some(ProjectSel::One(p)) => {
                m.insert(s("projects"), s(p));
            }
            Some(ProjectSel::List(l)) => {
                m.insert(s("projects"), Y::Sequence(l.iter().map(|p| s(p)).collect()));
            }
            None => {}
        }
    }
    opt(&mut m, "precheck", &meta.precheck);
    opt(&mut m, "missed_run_grace", &meta.missed_run_grace);
    if meta.session != SessionMode::Fresh {
        m.insert(s("session"), kebab(&meta.session));
    }
    if !meta.uses.is_empty() {
        m.insert(s("uses"), Y::Sequence(meta.uses.iter().map(|u| s(u)).collect()));
    }
    opt(&mut m, "skill", &meta.skill);

    let c = &meta.claude;
    let mut cm = Mapping::new();
    opt(&mut cm, "model", &c.model);
    if let Some(b) = c.max_budget_usd {
        cm.insert(s("max_budget_usd"), serde_yaml::to_value(b).unwrap_or(Y::Null));
    }
    opt(&mut cm, "timeout", &c.timeout);
    opt(&mut cm, "stall_timeout", &c.stall_timeout);
    if let Some(tools) = &c.allowed_tools {
        cm.insert(s("allowed_tools"), Y::Sequence(tools.iter().map(|t| s(t)).collect()));
    }
    if !c.denied_tools.is_empty() {
        cm.insert(s("denied_tools"), Y::Sequence(c.denied_tools.iter().map(|t| s(t)).collect()));
    }
    if !c.allowed_domains.is_empty() {
        cm.insert(s("allowed_domains"), Y::Sequence(c.allowed_domains.iter().map(|t| s(t)).collect()));
    }
    opt(&mut cm, "append_system_prompt", &c.append_system_prompt);
    if !cm.is_empty() {
        m.insert(s("claude"), Y::Mapping(cm));
    }
    if !meta.lookups.is_empty() {
        m.insert(s("lookups"), Y::Sequence(meta.lookups.iter().map(|l| s(l)).collect()));
    }
    if let Some(d) = &meta.dashboard {
        let mut dm = Mapping::new();
        opt(&mut dm, "title", &d.title);
        if d.pinned {
            dm.insert(s("pinned"), Y::Bool(true));
        }
        if let Some(o) = d.order {
            dm.insert(s("order"), Y::Number(o.into()));
        }
        if let Some(k) = d.keep {
            dm.insert(s("keep"), Y::Number(k.into()));
        }
        m.insert(s("dashboard"), Y::Mapping(dm));
    }
    if !meta.claude_ai_connectors.is_empty() {
        m.insert(s("claude_ai_connectors"), serde_yaml::to_value(&meta.claude_ai_connectors).unwrap_or(Y::Null));
    }
    if meta.isolation != IsolationMode::Standard {
        m.insert(s("isolation"), kebab(&meta.isolation));
    }
    if meta.push {
        m.insert(s("push"), Y::Bool(true));
    }
    if !meta.autocommit {
        m.insert(s("autocommit"), Y::Bool(false));
    }
    if let Some(pr) = &meta.pull_request {
        let mut pm = Mapping::new();
        pm.insert(s("draft"), Y::Bool(pr.draft));
        m.insert(s("pull_request"), Y::Mapping(pm));
    }
    if meta.no_changes != NoChanges::Succeed {
        m.insert(s("no_changes"), kebab(&meta.no_changes));
    }
    if let Some(r) = meta.retry.as_ref().filter(|r| r.max > 0) {
        let mut rm = Mapping::new();
        rm.insert(s("max"), Y::Number(r.max.into()));
        opt(&mut rm, "delay", &r.delay);
        m.insert(s("retry"), Y::Mapping(rm));
    }
    for (key, list) in [("on_start", &meta.on_start), ("on_success", &meta.on_success), ("on_failure", &meta.on_failure)] {
        if !list.is_empty() {
            m.insert(s(key), serde_yaml::to_value(list).unwrap_or(Y::Null));
        }
    }
    if meta.cleanup != Cleanup::KeepIfChanged {
        m.insert(s("cleanup"), kebab(&meta.cleanup));
    }
    m.insert(s("enabled"), Y::Bool(meta.enabled));
    let yaml = serde_yaml::to_string(&m).unwrap_or_default();
    format!("---\n{yaml}---\n{}\n", prompt.trim())
}

#[cfg(test)]
mod form_tests {
    use super::*;

    #[test]
    fn roundtrips_through_markdown() {
        let mut meta = Meta::default();
        meta.description = Some("Fix issues".into());
        meta.trigger.source = Some("github.issues".into());
        meta.trigger.query = serde_json::json!({ "label": "claude" });
        meta.trigger.poll = Some("every 15m".into());
        meta.route = Some("{{ item.repo }}".into());
        meta.uses = vec!["github".into()];
        meta.skill = Some("github:fix-issue".into());
        meta.claude.model = Some("sonnet".into());
        meta.claude.max_budget_usd = Some(2.5);
        meta.push = true;
        meta.pull_request = Some(PullRequest { draft: false });
        meta.isolation = IsolationMode::Strict;
        meta.on_success = vec![[("github.comment".to_string(), Value::String("done {{ run.branch }}".into()))].into_iter().collect()];
        meta.enabled = true;
        let text = to_markdown(&meta, "Fix {{ item.title }}");
        let a = Automation::parse(Path::new("x.md"), &text).unwrap();
        assert_eq!(a.meta.trigger.query["label"], "claude");
        assert_eq!(a.meta.route.as_ref().and_then(Route::template), Some("{{ item.repo }}"));
        assert_eq!(a.meta.claude.max_budget_usd, Some(2.5));
        assert_eq!(a.meta.isolation, IsolationMode::Strict);
        assert_eq!(a.on_success().unwrap()[0].action, "comment");
        assert!(a.meta.enabled && a.meta.push && a.meta.autocommit);
        assert_eq!(a.meta.pull_request, Some(PullRequest { draft: false }));
        assert_eq!(a.prompt.trim(), "Fix {{ item.title }}");
        // Defaults are omitted.
        assert!(!text.contains("cleanup") && !text.contains("session") && !text.contains("autocommit"));
    }

    #[test]
    fn claude_ai_connectors() {
        let text = "---\nprojects: none\nclaude_ai_connectors:\n  Google Calendar: [list_events]\n---\nGo\n";
        let a = Automation::parse(Path::new("w.md"), text).unwrap();
        assert_eq!(a.claude_ai_tools(), ["mcp__claude_ai_Google_Calendar__list_events"]);
        let back = Automation::parse(Path::new("w.md"), &to_markdown(&a.meta, &a.prompt)).unwrap();
        assert_eq!(back.claude_ai_tools(), a.claude_ai_tools());
        assert!(Automation::parse(Path::new("w.md"), &text.replace("[list_events]", "[]")).is_err());
        assert!(Automation::parse(Path::new("w.md"), &text.replace("[list_events]", "[\"*\"]")).is_err());
        assert_eq!(claude_ai_server("claude.ai Google Calendar"), "claude_ai_Google_Calendar");
    }

    #[test]
    fn dashboard_options_roundtrip() {
        let text = "---\nprojects: none\ndashboard:\n  title: Weekly\n  pinned: true\n  order: 2\n  keep: 12\n---\nGo\n";
        let a = Automation::parse(Path::new("w.md"), text).unwrap();
        let d = a.meta.dashboard.clone().unwrap();
        assert!(d.pinned);
        assert_eq!((d.order, d.keep), (Some(2), Some(12)));
        let back = Automation::parse(Path::new("w.md"), &to_markdown(&a.meta, &a.prompt)).unwrap();
        assert_eq!(back.meta.dashboard, a.meta.dashboard);
        assert!(Automation::parse(Path::new("w.md"), &text.replace("keep: 12", "keep: 0")).is_err());
        assert!(Automation::parse(Path::new("w.md"), &text.replace("keep: 12", "colour: red")).is_err());
    }

    #[test]
    fn project_less() {
        let text = "---\ntrigger:\n  schedule: weekly mon 08:00\nprojects: none\n---\nSummarise last week\n";
        let a = Automation::parse(Path::new("w.md"), text).unwrap();
        assert!(a.is_project_less());
        let cfg = KiwiConfig::parse("[projects.app]\npath = \"/a\"\n").unwrap();
        assert_eq!(a.target_projects(&cfg, &serde_json::json!({})).unwrap(), [NO_PROJECT]);
        for bad in ["pull_request: {}\n", "push: true\n", "no_changes: fail\n", "session: reuse\n"] {
            let t = text.replace("projects: none\n", &format!("projects: none\n{bad}"));
            assert!(Automation::parse(Path::new("w.md"), &t).is_err(), "{bad}");
        }
    }

    #[test]
    fn retry_and_no_changes_roundtrip() {
        let mut meta = Meta::default();
        meta.trigger.schedule = Some("daily 09:00".into());
        meta.no_changes = NoChanges::Fail;
        meta.retry = Some(Retry { max: 2, delay: Some("2m".into()) });
        meta.claude.stall_timeout = Some("off".into());
        let text = to_markdown(&meta, "Hi");
        assert!(text.contains("no_changes: fail") && text.contains("max: 2") && text.contains("delay: 2m"), "{text}");
        let a = Automation::parse(Path::new("x.md"), &text).unwrap();
        assert_eq!(a.meta.no_changes, NoChanges::Fail);
        assert_eq!(a.meta.retry, meta.retry);
        assert_eq!(a.stall_timeout(), None);

        // Retries are dropped from the file when max is 0.
        meta.retry = Some(Retry { max: 0, delay: None });
        assert!(!to_markdown(&meta, "Hi").contains("retry"));
    }

    #[test]
    fn retry_delay_doubles_with_stable_jitter() {
        let mut meta = Meta::default();
        meta.retry = Some(Retry { max: 3, delay: Some("1m".into()) });
        let a = Automation { name: "a".into(), path: "a.md".into(), meta, prompt: "x".into() };
        let d1 = a.retry_delay(1, "run-1").unwrap().as_secs_f64();
        let d2 = a.retry_delay(2, "run-1").unwrap().as_secs_f64();
        assert!((54.0..=66.0).contains(&d1), "{d1}");
        assert!((d2 / d1 - 2.0).abs() < 1e-9);
        assert_eq!(a.retry_delay(1, "run-1"), a.retry_delay(1, "run-1"));
        assert!(a.retry_delay(4, "run-1").is_none(), "no attempts left");
        assert!(a.retry_delay(0, "run-1").is_none());
        assert_eq!(a.stall_timeout(), Some(DEFAULT_STALL_TIMEOUT));
    }

    #[test]
    fn minimal_schedule() {
        let mut meta = Meta::default();
        meta.trigger.schedule = Some("weekdays 09:00".into());
        let text = to_markdown(&meta, "Hi");
        assert_eq!(text, "---\ntrigger:\n  schedule: weekdays 09:00\nprojects: '*'\nenabled: false\n---\nHi\n");
        Automation::parse(Path::new("x.md"), &text).unwrap();
    }
}
