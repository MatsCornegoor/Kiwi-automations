//! The automation form: editable state ⇄ `automation::Meta` + prompt.

use anyhow::{bail, Result};
use kiwi_core::automation::{self, Automation, Meta, ProjectSel, Route, Trigger};
use serde_json::Value;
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

/// What the editor shows: the basics, the trigger, the connector's main
/// filters, model, budget and prompt. Everything else in the file (projects,
/// pull requests, actions, retries, …) lives in `base` and is written back
/// unchanged; it is changed through the kiwi MCP or in the file.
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
    /// Every query key in the file; the editor shows the connector's
    /// primary fields, the rest are kept as they are.
    pub query: Vec<QueryRow>,
    pub poll: String,

    pub model: String,
    /// A model id that isn't one of the presets (shows the text field).
    pub custom_model: bool,
    /// Max spend per run in USD; 0 means no limit.
    pub budget: f64,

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
            Value::Object(o) => o.iter().map(|(k, v)| QueryRow { key: k.clone(), value: show_value(v) }).collect(),
            _ => vec![],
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
            model: c.model.clone().unwrap_or_default(),
            custom_model: c.model.as_deref().is_some_and(|m| !MODEL_PRESETS.contains(&m)),
            budget: c.max_budget_usd.unwrap_or(0.0),
            prompt: prompt.trim().to_string(),
            base: m.clone(),
            error: None,
        }
    }

    /// A new automation on a source whose items name their repo (GitHub)
    /// runs each item in that repo's project instead of in every project.
    pub fn route_new_by_repo(&mut self, item_fields: &[String]) {
        let all = matches!(&self.base.projects, Some(ProjectSel::One(p)) if p == "*");
        if self.is_new && self.trigger == TriggerKind::Source && self.base.route.is_none() && all && item_fields.iter().any(|f| f == "repo") {
            self.base.projects = None;
            self.base.route = Some(Route::Template("{{ item.repo }}".into()));
        }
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
                    // Empty inputs (an unset field) are left out.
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
        m.claude.model = Self::opt(&self.model);
        m.claude.max_budget_usd = (self.budget > 0.0).then_some(self.budget);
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
    use kiwi_core::automation::IsolationMode;

    #[test]
    fn form_roundtrip() {
        let dir = std::env::temp_dir().join(format!("kiwi-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut f = AutomationForm::new_default();
        f.name = "fix-issues".into();
        f.trigger = TriggerKind::Source;
        f.source = "github.issues".into();
        f.query = vec![QueryRow { key: "labels".into(), value: r#"["claude"]"#.into() }, QueryRow { key: "limit".into(), value: "10".into() }];
        f.poll = "10m".into();
        f.route_new_by_repo(&["repo".to_string()]);
        f.prompt = "Fix {{ item.title }}".into();
        let name = f.save(&dir, None).unwrap();
        let a = Automation::load(&dir.join(format!("{name}.md"))).unwrap();
        assert_eq!(a.meta.trigger.query["limit"], 10, "keys without a field in the editor are kept");
        assert_eq!(a.meta.trigger.query["labels"][0], "claude");
        assert_eq!(a.meta.trigger.poll.as_deref(), Some("every 10m"));
        assert_eq!(a.meta.route.as_ref().and_then(Route::template), Some("{{ item.repo }}"), "new GitHub automations route by repo");
        assert!(a.meta.projects.is_none());

        // Settings the editor doesn't show are kept on save.
        let mut keep = a.meta.clone();
        keep.claude.timeout = Some("45m".into());
        keep.retry = Some(kiwi_core::automation::Retry { max: 2, delay: None });
        keep.isolation = IsolationMode::Strict;
        keep.trigger.backfill = false;
        keep.skill = Some("github:fix-issue".into());
        keep.pull_request = Some(kiwi_core::automation::PullRequest { draft: true });
        keep.uses = vec!["github".into()];
        keep.on_success = vec![[("script.notify".to_string(), serde_json::json!({ "text": "hi" }))].into_iter().collect()];
        let mut kf = AutomationForm::from_meta("fix-issues", &keep, "Fix {{ item.title }}");
        kf.model = "opus".into();
        let m = kf.to_meta().unwrap();
        assert_eq!(m.claude.model.as_deref(), Some("opus"));
        assert_eq!(m.claude.timeout.as_deref(), Some("45m"));
        assert_eq!(m.retry.as_ref().map(|r| r.max), Some(2));
        assert_eq!(m.isolation, IsolationMode::Strict);
        assert_eq!(m.skill.as_deref(), Some("github:fix-issue"));
        assert!(m.pull_request.is_some() && m.uses == ["github"] && m.on_success.len() == 1);
        assert!(m.route.is_some());
        assert!(!m.trigger.backfill);
        kf.trigger = TriggerKind::Manual;
        assert!(kf.to_meta().unwrap().trigger.source.is_none(), "switching trigger clears the old one");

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
