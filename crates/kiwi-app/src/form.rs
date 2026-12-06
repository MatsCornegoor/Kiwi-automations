//! The automation form: editable state ⇄ `automation::Meta` + prompt.

use anyhow::{bail, Result};
use kiwi_core::automation::{self, Automation, Cleanup, IsolationMode, Meta, NoChanges, ProjectSel, Retrigger, Route, RouteMap, RouteRule, SessionMode, Trigger};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Manual,
    Schedule,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleMode {
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Every,
    Custom,
}

impl ScheduleMode {
    pub const ALL: [ScheduleMode; 6] =
        [ScheduleMode::Hourly, ScheduleMode::Daily, ScheduleMode::Weekdays, ScheduleMode::Weekly, ScheduleMode::Every, ScheduleMode::Custom];
    pub fn label(self) -> &'static str {
        match self {
            ScheduleMode::Hourly => "Every hour",
            ScheduleMode::Daily => "Every day at",
            ScheduleMode::Weekdays => "Weekdays at",
            ScheduleMode::Weekly => "Every week on",
            ScheduleMode::Every => "Every (interval)",
            ScheduleMode::Custom => "Cron / RRULE",
        }
    }
}

/// Model aliases offered as tabs (`""` = Claude Code's default).
pub const MODEL_PRESETS: [&str; 4] = ["", "sonnet", "opus", "haiku"];

pub const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsMode {
    All,
    Selected,
    /// Map an item field's values to projects (`route: { field, map }`).
    Map,
    /// A template rendering to a project (`route: "{{ item.repo }}"`).
    Route,
}

#[derive(Debug, Clone, Default)]
pub struct ActionRow {
    /// `connector.action`
    pub target: String,
    /// Plain text, or JSON when it starts with `{` (actions without declared fields).
    pub args: String,
    /// Values for the action's declared fields (`key = value`, like the filter).
    pub fields: Vec<QueryRow>,
}

/// A form value as JSON: numbers, booleans, lists and objects are JSON,
/// everything else a string.
pub fn parse_value(v: &str) -> Value {
    serde_json::from_str::<Value>(v).ok().filter(|j| !j.is_string()).unwrap_or_else(|| Value::String(v.to_string()))
}

/// The text a form input shows for a JSON value.
pub fn show_value(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

#[derive(Debug, Clone)]
pub struct QueryRow {
    pub key: String,
    pub value: String,
}

/// What the editor shows. Everything else in the file (timeouts, retries,
/// isolation, tool lists, …) lives in `base` and is written back unchanged;
/// it is changed in the file or through the kiwi MCP.
#[derive(Debug, Clone)]
pub struct AutomationForm {
    pub is_new: bool,
    pub name: String,
    pub description: String,
    pub enabled: bool,

    pub trigger: TriggerKind,
    pub schedule_mode: ScheduleMode,
    pub time: String,
    pub weekday: usize,
    pub interval: String,
    pub custom_schedule: String,
    pub source: String,
    pub query: Vec<QueryRow>,
    pub poll: String,

    pub projects_mode: ProjectsMode,
    pub selected_projects: Vec<String>,
    /// Search text in the project picker (UI only).
    pub project_search: String,
    pub route: String,
    /// `ProjectsMode::Map`: the item field, its rules, and where other items go.
    pub route_field: String,
    pub route_rules: Vec<RouteRule>,
    pub route_otherwise: Option<String>,

    /// Connectors whose tools (MCP server, skills) Claude gets.
    pub uses: Vec<String>,

    pub model: String,
    /// A model id that isn't one of the presets (shows the text field).
    pub custom_model: bool,
    /// Max spend per run in USD; 0 means no limit.
    pub budget: f64,

    pub pull_request: bool,
    pub pr_draft: bool,

    pub on_start: Vec<ActionRow>,
    pub on_success: Vec<ActionRow>,
    pub on_failure: Vec<ActionRow>,

    pub prompt: String,
    /// The frontmatter as loaded: settings the editor doesn't show.
    pub base: Meta,
    pub error: Option<String>,
}

fn parse_schedule(s: &str) -> (ScheduleMode, String, usize, String) {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let time = |p: Option<&&str>| p.map(|t| t.to_string()).unwrap_or_else(|| "09:00".into());
    match parts.as_slice() {
        ["hourly"] => (ScheduleMode::Hourly, "09:00".into(), 0, String::new()),
        ["daily"] | ["daily", _] => (ScheduleMode::Daily, time(parts.get(1)), 0, String::new()),
        ["weekdays"] | ["weekdays", _] => (ScheduleMode::Weekdays, time(parts.get(1)), 0, String::new()),
        ["weekly", day, t] if WEEKDAYS.contains(&&day[..day.len().min(3)]) => {
            let i = WEEKDAYS.iter().position(|d| *d == &day[..3]).unwrap_or(0);
            (ScheduleMode::Weekly, t.to_string(), i, String::new())
        }
        ["weekly"] => (ScheduleMode::Weekly, "09:00".into(), 0, String::new()),
        _ => (ScheduleMode::Custom, "09:00".into(), 0, s.to_string()),
    }
}

pub fn action_rows(list: &[BTreeMap<String, Value>]) -> Vec<ActionRow> {
    list.iter()
        .filter_map(|m| m.iter().next())
        .map(|(k, v)| match v {
            Value::Object(o) => ActionRow {
                target: k.clone(),
                args: String::new(),
                fields: o.iter().map(|(k, v)| QueryRow { key: k.clone(), value: show_value(v) }).collect(),
            },
            Value::String(s) => ActionRow { target: k.clone(), args: s.clone(), fields: vec![] },
            Value::Null => ActionRow { target: k.clone(), ..Default::default() },
            other => ActionRow { target: k.clone(), args: other.to_string(), fields: vec![] },
        })
        .collect()
}

/// The args a row stands for: its filled fields, or its raw text / JSON.
pub fn row_args(r: &ActionRow) -> Result<Value> {
    let filled: Vec<&QueryRow> = r.fields.iter().filter(|f| !f.key.trim().is_empty() && !f.value.trim().is_empty()).collect();
    if !filled.is_empty() {
        return Ok(Value::Object(filled.iter().map(|f| (f.key.trim().to_string(), parse_value(f.value.trim()))).collect()));
    }
    let args = r.args.trim();
    // `{{ … }}` is a template string; a JSON object can never start with `{{`.
    Ok(if args.starts_with('{') && !args.starts_with("{{") {
        serde_json::from_str(args).map_err(|e| anyhow::anyhow!("arguments for `{}` are not valid JSON: {e}", r.target.trim()))?
    } else if args.is_empty() {
        Value::Object(Default::default())
    } else {
        Value::String(args.to_string())
    })
}

fn action_list(rows: &[ActionRow]) -> Result<Vec<BTreeMap<String, Value>>> {
    let mut out = vec![];
    for r in rows {
        let target = r.target.trim();
        if target.is_empty() {
            continue;
        }
        if !target.contains('.') {
            bail!("action `{target}` must look like `connector.action`");
        }
        out.push([(target.to_string(), row_args(r)?)].into_iter().collect());
    }
    Ok(out)
}

impl AutomationForm {
    pub fn new_default() -> Self {
        let mut base = Meta::default();
        base.claude.timeout = Some("30m".into());
        let mut f = Self::from_meta("", &base, "Describe the task for {{ project.name }} here.\n");
        f.is_new = true;
        f.trigger = TriggerKind::Schedule;
        f.schedule_mode = ScheduleMode::Weekdays;
        f.budget = 2.0;
        f
    }

    pub fn from_automation(a: &Automation) -> Self {
        Self::from_meta(&a.name, &a.meta, &a.prompt)
    }

    pub fn from_meta(name: &str, m: &Meta, prompt: &str) -> Self {
        let t = &m.trigger;
        let (trigger, sched) = if t.source.is_some() {
            (TriggerKind::Source, None)
        } else if let Some(p) = &t.poll {
            (TriggerKind::Schedule, Some((ScheduleMode::Every, "09:00".into(), 0, p.trim_start_matches("every").trim().to_string())))
        } else if let Some(s) = &t.schedule {
            let (mode, time, wd, custom) = parse_schedule(s);
            (TriggerKind::Schedule, Some((mode, time, wd, custom)))
        } else {
            (TriggerKind::Manual, None)
        };
        let (schedule_mode, time, weekday, sched_extra) = sched.unwrap_or((ScheduleMode::Weekdays, "09:00".into(), 0, String::new()));
        let (interval, custom_schedule) = if schedule_mode == ScheduleMode::Every { (sched_extra, String::new()) } else { ("1h".into(), sched_extra) };
        let query = match &t.query {
            Value::Object(o) => o
                .iter()
                .map(|(k, v)| QueryRow { key: k.clone(), value: show_value(v) })
                .collect(),
            _ => vec![],
        };
        let (projects_mode, selected) = if let Some(r) = &m.route {
            (if matches!(r, Route::Map(_)) { ProjectsMode::Map } else { ProjectsMode::Route }, vec![])
        } else {
            match &m.projects {
                Some(ProjectSel::One(p)) if p == "*" => (ProjectsMode::All, vec![]),
                Some(ProjectSel::One(p)) => (ProjectsMode::Selected, vec![p.clone()]),
                Some(ProjectSel::List(l)) => (ProjectsMode::Selected, l.clone()),
                None => (ProjectsMode::All, vec![]),
            }
        };
        let c = &m.claude;
        AutomationForm {
            is_new: false,
            name: name.to_string(),
            description: m.description.clone().unwrap_or_default(),
            enabled: m.enabled,
            trigger,
            schedule_mode,
            time,
            weekday,
            interval,
            custom_schedule,
            source: t.source.clone().unwrap_or_default(),
            query,
            poll: t.poll.clone().map(|p| p.trim_start_matches("every").trim().to_string()).unwrap_or_else(|| "15m".into()),
            projects_mode,
            selected_projects: selected,
            project_search: String::new(),
            route: m.route.as_ref().and_then(Route::template).unwrap_or_default().to_string(),
            route_field: match &m.route {
                Some(Route::Map(rm)) => rm.field.clone(),
                _ => String::new(),
            },
            route_rules: match &m.route {
                Some(Route::Map(rm)) => rm.map.clone(),
                _ => vec![],
            },
            route_otherwise: match &m.route {
                Some(Route::Map(rm)) => rm.otherwise.clone(),
                _ => None,
            },
            uses: m.uses.clone(),
            model: c.model.clone().unwrap_or_default(),
            custom_model: c.model.as_deref().is_some_and(|m| !MODEL_PRESETS.contains(&m)),
            budget: c.max_budget_usd.unwrap_or(0.0),
            pull_request: m.pull_request.is_some(),
            pr_draft: m.pull_request.as_ref().map(|p| p.draft).unwrap_or(true),
            on_start: action_rows(&m.on_start),
            on_success: action_rows(&m.on_success),
            on_failure: action_rows(&m.on_failure),
            prompt: prompt.trim().to_string(),
            base: m.clone(),
            error: None,
        }
    }

    /// Settings kept from the file that differ from the defaults, as short
    /// phrases ("timeout 45m", "2 retries"), for the editor's summary.
    pub fn file_only_settings(&self) -> Vec<String> {
        let m = &self.base;
        let c = &m.claude;
        let d = Meta::default();
        let mut out = vec![];
        let mut add = |cond: bool, s: String| {
            if cond {
                out.push(s);
            }
        };
        if let Some(sk) = &m.skill {
            add(true, format!("skill {sk}"));
        }
        if let Some(t) = &c.timeout {
            add(true, format!("timeout {t}"));
        }
        if let Some(t) = &c.stall_timeout {
            add(true, format!("stall timeout {t}"));
        }
        if let Some(r) = &m.retry {
            add(r.max > 0, format!("{} {}", r.max, if r.max == 1 { "retry" } else { "retries" }));
        }
        add(m.isolation == IsolationMode::Strict, "strict isolation".into());
        add(m.session == SessionMode::Reuse, "continues the previous session".into());
        add(c.allowed_tools.is_some(), "custom tool allowlist".into());
        add(!c.denied_tools.is_empty(), format!("{} denied tool rule(s)", c.denied_tools.len()));
        add(!c.allowed_domains.is_empty(), format!("extra domains: {}", c.allowed_domains.join(", ")));
        add(c.append_system_prompt.is_some(), "extra system prompt".into());
        if let Some(p) = &m.precheck {
            add(true, format!("precheck `{p}`"));
        }
        if let Some(g) = &m.missed_run_grace {
            add(self.trigger == TriggerKind::Schedule, format!("catch up {g}"));
        }
        add(self.trigger == TriggerKind::Source && !m.trigger.backfill, "skips items that existed before".into());
        add(self.trigger == TriggerKind::Source && m.retrigger == Retrigger::OnChange, "runs again when an item changes".into());
        add(m.push && !self.pull_request, "pushes the branch".into());
        add(!m.autocommit, "no autocommit".into());
        add(m.no_changes != d.no_changes, format!("no changes counts as {}", match m.no_changes { NoChanges::Skip => "skipped", NoChanges::Fail => "failed", NoChanges::Succeed => "succeeded" }));
        add(m.cleanup != d.cleanup, match m.cleanup { Cleanup::Keep => "always keeps the worktree".into(), Cleanup::Delete => "deletes the worktree".into(), Cleanup::KeepIfChanged => String::new() });
        out
    }

    pub fn schedule_string(&self) -> String {
        match self.schedule_mode {
            ScheduleMode::Hourly => "hourly".into(),
            ScheduleMode::Daily => format!("daily {}", self.time.trim()),
            ScheduleMode::Weekdays => format!("weekdays {}", self.time.trim()),
            ScheduleMode::Weekly => format!("weekly {} {}", WEEKDAYS[self.weekday], self.time.trim()),
            ScheduleMode::Every => format!("every {}", self.interval.trim()),
            ScheduleMode::Custom => self.custom_schedule.trim().to_string(),
        }
    }

    fn opt(s: &str) -> Option<String> {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    pub fn to_meta(&self) -> Result<Meta> {
        // Start from the file so settings the editor doesn't show survive.
        let mut m = self.base.clone();
        m.description = Self::opt(&self.description);
        m.enabled = self.enabled;
        let backfill = m.trigger.backfill;
        m.trigger = Trigger { backfill, ..Default::default() };
        match self.trigger {
            TriggerKind::Manual => {}
            TriggerKind::Schedule => {
                if self.schedule_mode == ScheduleMode::Every {
                    m.trigger.poll = Some(self.schedule_string());
                } else {
                    m.trigger.schedule = Some(self.schedule_string());
                }
            }
            TriggerKind::Source => {
                if self.source.trim().is_empty() {
                    bail!("pick a source for the trigger");
                }
                m.trigger.source = Some(self.source.trim().to_string());
                let mut q = serde_json::Map::new();
                for r in &self.query {
                    let (k, v) = (r.key.trim(), r.value.trim());
                    // Empty inputs (an unset declared field) are left out.
                    if k.is_empty() || v.is_empty() {
                        continue;
                    }
                    q.insert(k.to_string(), parse_value(v));
                }
                m.trigger.query = Value::Object(q);
                let poll = self.poll.trim();
                m.trigger.poll = Some(format!("every {}", if poll.is_empty() { "15m" } else { poll }));
            }
        }
        m.projects = None;
        m.route = None;
        match self.projects_mode {
            ProjectsMode::All => m.projects = Some(ProjectSel::One("*".into())),
            ProjectsMode::Selected => {
                if self.selected_projects.is_empty() {
                    bail!("select at least one project");
                }
                m.projects = Some(ProjectSel::List(self.selected_projects.clone()));
            }
            ProjectsMode::Route => {
                if self.route.trim().is_empty() {
                    bail!("enter a route template, e.g. {{{{ item.repo }}}}");
                }
                m.route = Some(Route::Template(self.route.trim().to_string()));
            }
            ProjectsMode::Map => {
                if self.route_field.trim().is_empty() {
                    bail!("choose the item field to map");
                }
                let map: Vec<RouteRule> = self
                    .route_rules
                    .iter()
                    .filter(|r| !r.value.trim().is_empty() && !r.project.trim().is_empty())
                    .map(|r| RouteRule { value: r.value.trim().to_string(), label: r.label.clone().filter(|l| !l.trim().is_empty()), project: r.project.clone() })
                    .collect();
                if map.is_empty() && self.route_otherwise.is_none() {
                    bail!("add at least one mapping, or send other items to a project");
                }
                m.route = Some(Route::Map(RouteMap { field: self.route_field.trim().to_string(), map, otherwise: self.route_otherwise.clone() }));
            }
        }
        m.uses = self.uses.clone();
        m.claude.model = Self::opt(&self.model);
        m.claude.max_budget_usd = (self.budget > 0.0).then_some(self.budget);
        m.pull_request = self.pull_request.then_some(kiwi_core::automation::PullRequest { draft: self.pr_draft });
        m.on_start = action_list(&self.on_start)?;
        m.on_success = action_list(&self.on_success)?;
        m.on_failure = action_list(&self.on_failure)?;
        Ok(m)
    }

    /// Validate and write the automation file. Returns the saved name.
    pub fn save(&mut self, dir: &Path, existing: Option<&Path>) -> Result<String> {
        let name = self.name.trim().to_string();
        if !kiwi_core::config::is_valid_name(&name) {
            bail!("name may only contain letters, digits, `-` and `_`");
        }
        if self.prompt.trim().is_empty() {
            bail!("the prompt is empty");
        }
        let meta = self.to_meta()?;
        let text = automation::to_markdown(&meta, &self.prompt);
        let path = existing.map(Path::to_path_buf).unwrap_or_else(|| dir.join(format!("{name}.md")));
        if existing.is_none() && path.exists() {
            bail!("an automation named `{name}` already exists");
        }
        Automation::parse(&path, &text)?;
        std::fs::write(&path, text)?;
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_roundtrip() {
        let dir = std::env::temp_dir().join(format!("kiwi-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut f = AutomationForm::new_default();
        f.name = "fix-issues".into();
        f.trigger = TriggerKind::Source;
        f.source = "github.issues".into();
        f.query = vec![QueryRow { key: "label".into(), value: "claude".into() }, QueryRow { key: "limit".into(), value: "10".into() }];
        f.poll = "10m".into();
        f.projects_mode = ProjectsMode::Route;
        f.route = "{{ item.repo }}".into();
        f.uses = vec!["github".into()];
        f.base.skill = Some("github:fix-issue".into());
        f.on_start = vec![ActionRow {
            target: "github.label".into(),
            args: String::new(),
            fields: vec![QueryRow { key: "labels".into(), value: r#"["working"]"#.into() }, QueryRow { key: "remove".into(), value: "".into() }],
        }];
        f.on_success = vec![
            ActionRow { target: "github.comment".into(), args: "Done on {{ run.branch }}".into(), fields: vec![] },
            ActionRow { target: "github.comment".into(), args: "{{ run.result }}".into(), fields: vec![] },
        ];
        f.on_failure = vec![ActionRow { target: "github.label".into(), args: r#"{"labels":["needs-human"]}"#.into(), fields: vec![] }];
        f.prompt = "Fix {{ item.title }}".into();
        let name = f.save(&dir, None).unwrap();
        let a = Automation::load(&dir.join(format!("{name}.md"))).unwrap();
        assert_eq!(a.meta.trigger.query["limit"], 10);
        assert_eq!(a.meta.trigger.query["label"], "claude");
        assert_eq!(a.meta.trigger.poll.as_deref(), Some("every 10m"));
        assert_eq!(a.on_failure().unwrap()[0].args["labels"][0], "needs-human");

        let back = AutomationForm::from_automation(&a);
        assert_eq!(back.trigger, TriggerKind::Source);
        assert_eq!(back.poll, "10m");
        assert_eq!(back.projects_mode, ProjectsMode::Route);
        assert_eq!(back.on_success[0].args, "Done on {{ run.branch }}");
        assert_eq!(back.on_success[1].args, "{{ run.result }}", "a template that starts with `{{` is not JSON");
        assert_eq!(a.on_start().unwrap()[0].args, serde_json::json!({ "labels": ["working"] }), "empty fields are left out");
        assert_eq!(back.on_start[0].fields.len(), 1);

        // Settings the editor doesn't show are kept on save.
        let mut keep = a.meta.clone();
        keep.claude.timeout = Some("45m".into());
        keep.retry = Some(kiwi_core::automation::Retry { max: 2, delay: None });
        keep.isolation = IsolationMode::Strict;
        keep.trigger.backfill = false;
        let mut kf = AutomationForm::from_meta("fix-issues", &keep, "Fix {{ item.title }}");
        kf.model = "opus".into();
        let m = kf.to_meta().unwrap();
        assert_eq!(m.claude.model.as_deref(), Some("opus"));
        assert_eq!(m.claude.timeout.as_deref(), Some("45m"));
        assert_eq!(m.retry.as_ref().map(|r| r.max), Some(2));
        assert_eq!(m.isolation, IsolationMode::Strict);
        assert_eq!(m.skill.as_deref(), Some("github:fix-issue"));
        assert!(!m.trigger.backfill);
        assert!(kf.file_only_settings().iter().any(|s| s == "timeout 45m"), "{:?}", kf.file_only_settings());
        kf.trigger = TriggerKind::Manual;
        assert!(kf.to_meta().unwrap().trigger.source.is_none(), "switching trigger clears the old one");

        // A field mapping survives the round trip; half-filled rows are dropped.
        let mut mf = AutomationForm::new_default();
        mf.name = "todo-pr".into();
        mf.trigger = TriggerKind::Source;
        mf.source = "todoist.tasks".into();
        mf.projects_mode = ProjectsMode::Map;
        mf.route_field = "project_id".into();
        mf.route_rules = vec![
            RouteRule { value: "P1".into(), label: Some("The App".into()), project: "app".into() },
            RouteRule { value: "".into(), label: None, project: "app".into() },
        ];
        let name = mf.save(&dir, None).unwrap();
        let back = AutomationForm::from_automation(&Automation::load(&dir.join(format!("{name}.md"))).unwrap());
        assert_eq!(back.projects_mode, ProjectsMode::Map);
        assert_eq!(back.route_field, "project_id");
        assert_eq!(back.route_rules.len(), 1);
        assert_eq!(back.route_rules[0].label.as_deref(), Some("The App"));
        assert!(back.route_otherwise.is_none());

        // Schedules map onto the preset controls.
        let mut s = AutomationForm::new_default();
        s.schedule_mode = ScheduleMode::Weekly;
        s.weekday = 4;
        s.time = "17:30".into();
        assert_eq!(s.schedule_string(), "weekly fri 17:30");
        let parsed = parse_schedule("weekly fri 17:30");
        assert_eq!((parsed.0, parsed.2), (ScheduleMode::Weekly, 4));
        assert!(f.save(&dir, None).is_err(), "duplicate names are refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
