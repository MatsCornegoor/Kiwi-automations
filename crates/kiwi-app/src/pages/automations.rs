//! Automations: list + form editor.

use crate::app::{KiwiApp, Msg, Page};
use crate::form::{parse_value, show_value, AutomationForm, QueryRow, ScheduleMode, TriggerKind, WEEKDAYS};
use crate::pages::mcp::McpModal;
use crate::widgets::{self, card, section_title, settings_block, settings_row, settings_section, ERR};
use eframe::egui::{self, ComboBox, RichText, TextEdit, Ui};
use kiwi_core::automation::Automation;
use kiwi_core::connector::{Connector, Field};
use kiwi_core::db::RunFilter;

const MODELS: [(&str, &str); 5] = [("", "Default"), ("sonnet", "Sonnet"), ("opus", "Opus"), ("haiku", "Haiku"), ("\u{0}custom", "Custom")];

impl KiwiApp {
    pub fn page_automations(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                widgets::page_title(ui, "Automations", Some("What Claude should do, when, and where."));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if widgets::primary_button(ui, "+ New automation").clicked() {
                    self.automation_builder = true;
                }
            });
        });
        if self.automation_builder {
            let open = self.claude_modal(
                &ui.ctx().clone(),
                &McpModal {
                    id: "new-automation",
                    title: "New automation",
                    intro: "Ask Claude Code to make it. Claude writes the automation, picks the trigger, projects and \
                            actions, dry-runs it and saves it disabled for you to check.",
                    example: "Make a kiwi automation that fixes GitHub issues labelled claude in my webshop repo and opens a draft pull request",
                },
            );
            if !open {
                self.automation_builder = false;
            }
        }

        if self.automations.is_empty() && self.automation_errors.is_empty() {
            card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.label("No automations yet.");
                    ui.weak("Create one to have Claude work on a schedule or on new GitHub issues, Todoist tasks, …");
                    ui.add_space(20.0);
                });
            });
        }

        let statuses = self.snapshot.as_ref().map(|s| s.automations.clone()).unwrap_or_default();
        let db = self.env.as_ref().and_then(|e| e.db().ok());
        let mut toggle: Option<(std::path::PathBuf, bool)> = None;
        let mut run: Option<String> = None;
        let mut open: Option<String> = None;
        let mut open_run: Option<String> = None;
        let mut open_dashboard: Option<String> = None;
        for a in &self.automations {
            let status = statuses.iter().find(|s| s.name == a.name);
            let last = db.as_ref().and_then(|db| {
                db.list_runs(&RunFilter { automation: Some(a.name.clone()), limit: Some(1), ..Default::default() }).ok()?.into_iter().next()
            });
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut on = a.meta.enabled;
                    if widgets::toggle(ui, &mut on).on_hover_text(if on { "Enabled" } else { "Disabled" }).changed() {
                        toggle = Some((a.path.clone(), on));
                    }
                    ui.add_space(6.0);
                    // The text column ends where the buttons start (measured
                    // last frame), so a long description wraps instead of
                    // running under them.
                    let actions_id = egui::Id::unique(("automation-actions", &a.name));
                    let actions_w: f32 = ui.ctx().data(|d| d.get_temp(actions_id)).unwrap_or(300.0);
                    let text_w = (ui.available_width() - actions_w - 16.0).max(160.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(text_w);
                        let title = ui.add(egui::Label::new(RichText::new(&a.name).family(widgets::medium()).size(15.0)).sense(egui::Sense::click()));
                        if title.clicked() {
                            open = Some(a.name.clone());
                        }
                        if let Some(d) = &a.meta.description {
                            ui.weak(d);
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(kiwi_engine::describe_trigger(a)).monospace().small());
                            ui.weak("·");
                            let projects = if let Some(r) = &a.meta.route {
                                r.describe()
                            } else if let Some(env) = &self.env {
                                a.target_projects(&env.cfg, &serde_json::json!({ "item": {} })).unwrap_or_default().join(", ")
                            } else {
                                String::new()
                            };
                            ui.weak(projects);
                            if let Some(next) = status.and_then(|s| s.next).filter(|_| a.meta.enabled) {
                                ui.weak("·");
                                ui.weak(format!("next {}", widgets::ago(next)));
                            }
                        });
                        if let Some(err) = status.and_then(|s| s.error.clone()) {
                            ui.colored_label(ERR, RichText::new(format!("× {err}")).small());
                        }
                    });
                    let actions = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Run now").clicked() {
                            run = Some(a.name.clone());
                        }
                        if ui.button("Edit").clicked() {
                            open = Some(a.name.clone());
                        }
                        if a.meta.dashboard.is_some() && ui.button("Dashboard").clicked() {
                            open_dashboard = Some(a.name.clone());
                        }
                        if let Some(r) = &last {
                            if widgets::status_tag(ui, r.status).interact(egui::Sense::click()).on_hover_text(format!("Last run {}", widgets::ago(r.created_at))).clicked() {
                                open_run = Some(r.id.clone());
                            }
                        } else {
                            ui.weak("never ran");
                        }
                    });
                    // Width the buttons actually took, measured from the right edge.
                    let used = actions.response.rect.width();
                    ui.ctx().data_mut(|d| d.insert_temp(actions_id, used));
                });
            });
            ui.add_space(6.0);
        }
        for (p, e) in self.automation_errors.clone() {
            card(ui, |ui| {
                ui.label(RichText::new(p.display().to_string()).monospace().small());
                ui.colored_label(ERR, e);
            });
        }
        if let Some(id) = open_run {
            self.open_run(&id);
        }
        if let Some((path, on)) = toggle {
            match Automation::set_enabled(&path, on) {
                Ok(()) => {
                    if let Some(e) = &self.engine {
                        e.refresh();
                    }
                    self.refresh();
                }
                Err(e) => self.toast(format!("{e:#}"), true),
            }
        }
        if let Some(name) = run {
            self.trigger(&name, false);
        }
        if let Some(name) = open {
            self.edit_automation(Some(name));
        }
        if let Some(name) = open_dashboard {
            self.open_dashboard(&name);
        }
    }

    /// Options for a declared field: fixed ones, or the connector's `choices`
    /// (fetched once per field and the values it depends on). `None` while loading.
    fn field_options(&mut self, c: &Connector, context: &str, f: &Field, rows: &[QueryRow]) -> Option<Result<Vec<kiwi_connector_sdk::Choice>, String>> {
        if !f.choices {
            return Some(Ok(f.options.clone()));
        }
        // GitHub repositories come from the projects, not from everything the
        // account can see: an automation can only run in a registered project.
        if c.id() == "github" && f.key == "repos" {
            let projects = self.env.as_ref().map(|e| e.cfg.projects.clone()).unwrap_or_default();
            let mut out: Vec<kiwi_connector_sdk::Choice> = vec![];
            for (name, p) in &projects {
                if let Some(r) = p.repo.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                    if !out.iter().any(|o| o.value == r) {
                        // Name the project only when it isn't the repo's own name.
                        let same = r.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(name));
                        out.push(kiwi_connector_sdk::Choice::new(r, if same { r.to_string() } else { format!("{r} · {name}") }));
                    }
                }
            }
            return Some(Ok(out));
        }
        let values: serde_json::Map<String, serde_json::Value> = f
            .depends_on
            .iter()
            .filter_map(|d| rows.iter().find(|r| &r.key == d && !r.value.trim().is_empty()).map(|r| (d.clone(), parse_value(r.value.trim()))))
            .collect();
        let key = (c.id().to_string(), format!("{context}|{}|{}", f.key, serde_json::Value::Object(values.clone())));
        if !self.choices.contains_key(&key) {
            self.choices.insert(key.clone(), None);
            if let Some(env) = self.env.clone() {
                let (c2, ctx, field) = (c.clone(), context.to_string(), f.key.clone());
                let (k0, k1) = key.clone();
                self.spawn(move || {
                    let r = env.cfg.connector_config(c2.id()).and_then(|cfg| c2.field_choices(&ctx, &field, values, cfg)).map_err(|e| format!("{e:#}"));
                    Msg::Choices(k0, k1, r)
                });
            }
        }
        self.choices.get(&key).cloned().flatten()
    }

    /// Inputs for declared fields, stored as `key = value` rows (lists as JSON
    /// arrays).
    #[allow(clippy::too_many_arguments)]
    fn fields_editor(&mut self, ui: &mut Ui, salt: &str, c: &Connector, context: &str, fields: &[Field], rows: &mut Vec<QueryRow>, first: bool) {
        for f in fields {
            if !rows.iter().any(|r| r.key == f.key) {
                rows.push(QueryRow { key: f.key.clone(), value: String::new() });
            }
        }
        for (i, f) in fields.iter().enumerate() {
            let first = first && i == 0;
            let options = if matches!(f.kind.as_str(), "select" | "multi") && (f.choices || !f.options.is_empty()) {
                Some(self.field_options(c, context, f, rows))
            } else {
                None
            };
            let idx = rows.iter().position(|r| r.key == f.key).expect("row added above");
            let value = &mut rows[idx].value;
            let id = egui::Id::unique((salt, context, &f.key));
            let control = |ui: &mut Ui| field_input(ui, id, f, value, options.as_ref());
            let title = format!("{}{}", f.label(), if f.required { " *" } else { "" });
            // Text areas and pickable lists get the full width under their title.
            let wide = f.kind == "textarea" || (f.kind == "multi" && options.is_some());
            if wide {
                settings_block(ui, first, &title, f.help.as_deref(), control);
            } else {
                settings_row(ui, first, &title, f.help.as_deref(), control);
            }
        }
    }

    pub fn page_automation_form(&mut self, ui: &mut Ui) {
        let Some((path, mut form)) = self.form.take() else {
            self.page = Page::Automations;
            return;
        };
        let env = self.env.clone();
        let registry = env.as_ref().map(|e| e.registry.clone()).unwrap_or_default();

        // Header.
        let mut action: Option<&str> = None;
        // Opened from a dashboard: back returns there.
        let from = self.form_from.clone();
        let back_label = match &from {
            Some(d) => self.automations.iter().find(|a| &a.name == d).and_then(|a| a.dashboard_title()).unwrap_or_else(|| d.clone()),
            None => "Automations".to_string(),
        };
        let back_page = match &from {
            Some(d) => Page::Dashboard(d.clone()),
            None => Page::Automations,
        };
        ui.horizontal(|ui| {
            if widgets::back_link(ui, &back_label).clicked() {
                action = Some("back");
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(if form.is_new { "New automation".to_string() } else { form.name.clone() }).size(24.0).family(widgets::semibold()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !form.is_new {
                    if widgets::danger_button(ui, "Delete").clicked() {
                        action = Some("delete");
                    }
                    if ui.button("Run now").on_hover_text("Saves first").clicked() {
                        action = Some("run");
                    }
                }
                if widgets::primary_button(ui, "Save").clicked() {
                    action = Some("save");
                }
            });
        });
        if let Some(err) = &form.error {
            ui.colored_label(ERR, err);
        }
        ui.add_space(6.0);

        // General.
        settings_section(ui, "General", |ui| {
            settings_row(ui, true, "Name", Some("Used as the file name: letters, digits, - and _."), |ui| {
                ui.add_enabled(form.is_new, TextEdit::singleline(&mut form.name).hint_text("fix-issues").desired_width(300.0));
            });
            settings_row(ui, false, "Description", None, |ui| {
                ui.add(TextEdit::singleline(&mut form.description).hint_text("What this automation does").desired_width(420.0));
            });
            settings_row(ui, false, "Enabled", Some("Disabled automations only run when you press Run now."), |ui| {
                widgets::toggle(ui, &mut form.enabled);
            });
        });

        // When.
        let source_connectors: Vec<Connector> = registry.connectors.iter().filter(|c| !c.manifest.provides.sources.is_empty()).cloned().collect();
        settings_section(ui, "When", |ui| {
            settings_row(ui, true, "Trigger", None, |ui| {
                widgets::segmented(
                    ui,
                    &mut form.trigger,
                    &[(TriggerKind::Manual, "Manually"), (TriggerKind::Schedule, "On a schedule"), (TriggerKind::Source, "New items")],
                );
            });
            if form.trigger == TriggerKind::Source && form.source.is_empty() {
                if let Some(c) = source_connectors.first() {
                    form.source = format!("{}.{}", c.id(), c.manifest.provides.sources[0]);
                }
            }
            match form.trigger {
                TriggerKind::Manual => {}
                TriggerKind::Schedule => {
                    let next = (form.schedule_mode != ScheduleMode::Every)
                        .then(|| kiwi_core::schedule::Schedule::parse(&form.schedule_string()).ok())
                        .flatten()
                        .and_then(|s| s.next_after(chrono::Local::now()))
                        .map(|n| format!("Next run: {}", widgets::when(n)));
                    settings_row(ui, false, "Repeat", next.as_deref(), |ui| {
                        // Right-to-left: the last control added appears first.
                        match form.schedule_mode {
                            ScheduleMode::Daily | ScheduleMode::Weekdays => {
                                ui.add(TextEdit::singleline(&mut form.time).hint_text("09:00").desired_width(64.0));
                            }
                            ScheduleMode::Weekly => {
                                ui.add(TextEdit::singleline(&mut form.time).hint_text("09:00").desired_width(64.0));
                                ui.label("at");
                                ComboBox::from_id_salt("weekday").selected_text(WEEKDAYS[form.weekday]).show_ui(ui, |ui| {
                                    for (i, d) in WEEKDAYS.iter().enumerate() {
                                        ui.selectable_value(&mut form.weekday, i, *d);
                                    }
                                });
                            }
                            ScheduleMode::Every => {
                                ui.add(TextEdit::singleline(&mut form.interval).hint_text("1h, 30m, 2h30m").desired_width(100.0));
                            }
                            ScheduleMode::Custom => {
                                ui.add(TextEdit::singleline(&mut form.custom_schedule).hint_text("0 9 * * 1-5  or  RRULE:…").desired_width(260.0));
                            }
                            ScheduleMode::Hourly => {}
                        }
                        ComboBox::from_id_salt("sched_mode").selected_text(form.schedule_mode.label()).show_ui(ui, |ui| {
                            for m in ScheduleMode::ALL {
                                ui.selectable_value(&mut form.schedule_mode, m, m.label());
                            }
                        });
                    });
                }
                TriggerKind::Source => {
                    let current = form.source.split('.').next().unwrap_or("").to_string();
                    settings_row(ui, false, "From", None, |ui| {
                        let shown = registry.get(&current).map(connector_name).unwrap_or_else(|| if current.is_empty() { "Choose…".into() } else { current.clone() });
                        ComboBox::from_id_salt("trigger-connector").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                            for c in &source_connectors {
                                if ui.selectable_label(current == c.id(), connector_name(c)).clicked() && current != c.id() {
                                    form.source = format!("{}.{}", c.id(), c.manifest.provides.sources[0]);
                                    form.query.clear();
                                }
                            }
                        });
                    });
                }
            }
        });

        // The trigger connector's panel.
        let trigger_connector = (form.trigger == TriggerKind::Source).then(|| registry.get(form.source.split('.').next().unwrap_or(""))).flatten().cloned();
        if let Some(c) = &trigger_connector {
            self.connector_panel(ui, &mut form, c);
        }

        // Claude.
        settings_section(ui, "Claude", |ui| {
            settings_row(ui, true, "Model", None, |ui| {
                const CUSTOM: &str = "\u{0}custom";
                if form.custom_model {
                    ui.add(TextEdit::singleline(&mut form.model).hint_text("e.g. claude-sonnet-5-5").desired_width(190.0));
                }
                let opts: Vec<(String, &str)> = MODELS.iter().map(|(v, l)| (v.to_string(), *l)).collect();
                let mut choice = if form.custom_model { CUSTOM.to_string() } else { form.model.clone() };
                if widgets::segmented(ui, &mut choice, &opts) {
                    form.custom_model = choice == CUSTOM;
                    form.model = if form.custom_model { String::new() } else { choice };
                }
            });
            settings_row(ui, false, "Budget", Some("Stop a run when it has spent this much. 0 means no limit."), |ui| {
                ui.add(egui::DragValue::new(&mut form.budget).prefix("$").speed(0.1).range(0.0..=500.0).max_decimals(2));
            });
        });

        // Prompt.
        settings_section(ui, "Prompt", |ui| {
            settings_block(ui, true, "Instructions for Claude", Some("Variables are filled in for each run."), |ui| {
                ui.add(
                    TextEdit::multiline(&mut form.prompt)
                        .desired_rows(10)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace)
                        .margin(egui::Margin::symmetric(10, 8)),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak("Insert:");
                    for v in ["{{ item.title }}", "{{ item.body }}", "{{ item.url }}", "{{ project.name }}", "{{ run.branch }}", "{{ now }}"] {
                        if ui.small_button(v).clicked() {
                            form.prompt.push_str(v);
                        }
                    }
                });
            });
        });

        // Everything else: with Claude, through the MCP.
        finetune_section(ui, &form, trigger_connector.as_ref());

        // Lookup picks the dashboard's last run suggested.
        if !form.is_new && self.automations.iter().any(|a| a.name == form.name && a.meta.dashboard.is_some()) {
            let name = form.name.clone();
            self.suggestions_section(ui, &name);
        }

        // Recent runs.
        if !form.is_new {
            if let Some(db) = env.as_ref().and_then(|e| e.db().ok()) {
                let runs = db.list_runs(&RunFilter { automation: Some(form.name.clone()), limit: Some(10), ..Default::default() }).unwrap_or_default();
                if !runs.is_empty() {
                    section_title(ui, "Recent runs");
                    if let Some(id) = self.runs_table(ui, &runs, false) {
                        self.form = Some((path, form));
                        self.open_run(&id);
                        return;
                    }
                }
            }
        }

        match action {
            Some("back") => {
                self.form_from = None;
                self.page = back_page;
                return;
            }
            Some("delete") => {
                if let Some(p) = &path {
                    let _ = std::fs::remove_file(p);
                    if let Some(db) = env.as_ref().and_then(|e| e.db().ok()) {
                        let _ = db.forget_automation(&form.name);
                    }
                    self.toast(format!("Deleted {}", form.name), false);
                }
                self.refresh();
                self.form_from = None;
                self.page = Page::Automations;
                return;
            }
            Some(a @ ("save" | "run")) => {
                let dir = env.as_ref().map(|e| e.paths.automations_dir()).unwrap_or_default();
                let item_fields: Vec<String> = trigger_connector.as_ref().map(|c| c.manifest.item_fields.iter().map(|f| f.key.clone()).collect()).unwrap_or_default();
                form.route_new_by_repo(&item_fields);
                match form.save(&dir, path.as_deref()) {
                    Ok(name) => {
                        form.error = None;
                        if let Some(e) = &self.engine {
                            e.refresh();
                        }
                        self.refresh();
                        let new_path = path.clone().or_else(|| Some(dir.join(format!("{name}.md"))));
                        form.is_new = false;
                        // The file now holds what was saved; keep it as the base.
                        if let Ok(meta) = form.to_meta() {
                            form.base = meta;
                        }
                        self.page = Page::Automation(Some(name.clone()));
                        self.form = Some((new_path, form));
                        if a == "run" {
                            self.trigger(&name, false);
                        } else {
                            self.toast(format!("Saved {name}"), false);
                        }
                        return;
                    }
                    Err(e) => form.error = Some(format!("{e:#}")),
                }
            }
            _ => {}
        }
        self.form = Some((path, form));
    }

    /// The trigger connector's panel: which source, its primary filters and
    /// how often to check. Other filters stay in the file as they are.
    fn connector_panel(&mut self, ui: &mut Ui, form: &mut AutomationForm, c: &Connector) {
        let cid = c.id().to_string();
        let source_name = form.source.split_once('.').map(|(_, s)| s.to_string()).unwrap_or_default();
        settings_section(ui, &connector_name(c), |ui| {
            let sources = &c.manifest.provides.sources;
            let label = |s: &str| c.manifest.sources.get(s).and_then(|i| i.label.clone()).unwrap_or_else(|| s.to_string());
            if sources.len() > 1 {
                settings_row(ui, true, "Source", None, |ui| {
                    let mut chosen = source_name.clone();
                    ComboBox::from_id_salt("source").selected_text(label(&chosen)).width(220.0).show_ui(ui, |ui| {
                        for s in sources {
                            ui.selectable_value(&mut chosen, s.clone(), label(s));
                        }
                    });
                    if chosen != source_name {
                        form.source = format!("{cid}.{chosen}");
                        form.query.clear();
                    }
                });
            }
            let context = format!("source.{source_name}");
            let fields = c.primary_fields(&context);
            self.fields_editor(ui, "query", c, &context, &fields, &mut form.query, sources.len() <= 1);
            settings_row(ui, fields.is_empty() && sources.len() <= 1, "Check every", Some("How often Kiwi asks for new items."), |ui| {
                ui.add(TextEdit::singleline(&mut form.poll).hint_text("15m").desired_width(100.0));
            });
        });
    }
}

/// A connector's name for people: `GitHub`, `Todoist`, `Linear`.
fn connector_name(c: &Connector) -> String {
    match c.id() {
        "github" => "GitHub".into(),
        id => {
            let mut s = id.replace(['-', '_'], " ");
            if let Some(f) = s.get(..1) {
                s.replace_range(..1, &f.to_uppercase());
            }
            s
        }
    }
}

/// "Fine-tune this automation using the MCP": an example prompt for Claude
/// Code, fitting this automation, to copy.
fn finetune_section(ui: &mut Ui, form: &AutomationForm, connector: Option<&Connector>) {
    let name = if form.name.trim().is_empty() { "my new".to_string() } else { format!("the \u{201c}{}\u{201d}", form.name.trim()) };
    let what = match (form.trigger, connector.map(|c| c.id())) {
        (TriggerKind::Source, Some("github")) => {
            "label the issue in-progress when it starts, open a draft pull request, comment the link on the issue when it's done, and retry twice if it fails"
        }
        (TriggerKind::Source, Some("todoist")) => {
            "run tasks from my Todoist project \u{201c}App\u{201d} in the app project, open a draft pull request, comment the link on the task and complete it when it's done"
        }
        (TriggerKind::Source, _) => "open a draft pull request and post a message to Slack with the link when it's done",
        _ => "only run in the webshop project, open a draft pull request, and post a message to Slack with the link when it's done",
    };
    let example = format!("Change {name} Kiwi automation: {what}.");
    settings_section(ui, "Fine-tune this automation using the MCP", |ui| {
        settings_block(
            ui,
            true,
            "Ask Claude Code",
            Some("Projects, pull requests, actions on the item, scripts, skills, retries, timeouts and tool rules are set by Claude with Kiwi's tools."),
            |ui| widgets::example_prompt(ui, &example),
        );
    });
}

/// The input for one declared field; `options` is set for select/multi
/// fields that have options (`None` inside while loading).
fn field_input(ui: &mut Ui, id: egui::Id, f: &Field, value: &mut String, options: Option<&Option<Result<Vec<kiwi_connector_sdk::Choice>, String>>>) {
    let placeholder = f.placeholder.clone().or_else(|| f.default.as_ref().map(show_value)).unwrap_or_default();
    let list = |v: &str| -> Vec<String> {
        match parse_value(v.trim()) {
            serde_json::Value::Array(a) => a.iter().map(show_value).collect(),
            serde_json::Value::String(s) if s.trim().is_empty() => vec![],
            other => vec![show_value(&other)],
        }
    };
    let loaded: Option<&Vec<kiwi_connector_sdk::Choice>> = match options {
        Some(Some(Ok(o))) => Some(o),
        _ => None,
    };
    if let Some(Some(Err(e))) = options {
        ui.colored_label(ERR, RichText::new("couldn't load options").small()).on_hover_text(e);
    }
    if let Some(None) = options {
        ui.spinner();
    }
    match f.kind.as_str() {
        "textarea" => {
            ui.add(TextEdit::multiline(value).hint_text(placeholder).desired_rows(3).desired_width(f32::INFINITY));
        }
        "number" => {
            ui.add(TextEdit::singleline(value).hint_text(placeholder).desired_width(100.0));
        }
        "bool" => {
            let default_on = f.default.as_ref().and_then(|d| d.as_bool()).unwrap_or(false);
            let mut on = match value.trim() {
                "" => default_on,
                v => v == "true",
            };
            if widgets::toggle(ui, &mut on).changed() {
                *value = if on == default_on && !default_on { String::new() } else { on.to_string() };
            }
        }
        "select" if loaded.is_some_and(|o| !o.is_empty()) => {
            let opts = loaded.unwrap();
            let current = value.trim().to_string();
            let shown = opts.iter().find(|o| o.value == current).map(|o| o.label.clone()).unwrap_or_else(|| if current.is_empty() { if placeholder.is_empty() { "—".into() } else { placeholder.clone() } } else { current.clone() });
            ComboBox::from_id_salt(id).selected_text(shown).width(260.0).show_ui(ui, |ui| {
                if ui.selectable_label(current.is_empty(), "—").clicked() {
                    value.clear();
                }
                for o in opts {
                    if ui.selectable_label(o.value == current, &o.label).clicked() {
                        *value = o.value.clone();
                    }
                }
            });
        }
        "multi" => {
            let mut items = list(value);
            let before = items.clone();
            match loaded.filter(|o| !o.is_empty()) {
                None if f.choices && loaded.is_some() => {
                    ui.weak("Nothing to choose from yet.");
                }
                Some(opts) => {
                    // Searchable multi-select; the search text lives in egui's memory.
                    let pairs: Vec<(String, String)> = opts.iter().map(|o| (o.value.clone(), o.label.clone())).collect();
                    let search_id = id.with("search");
                    let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
                    let placeholder = format!("Select {}…", f.label().to_lowercase());
                    widgets::multi_select_labeled(ui, &format!("{id:?}"), &mut items, &pairs, &mut search, &placeholder);
                    ui.data_mut(|d| d.insert_temp(search_id, search));
                }
                None => {
                    // Free text, comma separated; keep the raw text while typing.
                    let mut buf: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| items.join(", "));
                    let r = ui.add(TextEdit::singleline(&mut buf).hint_text("comma separated").desired_width(300.0));
                    if r.changed() {
                        items = buf.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
                    }
                    if r.has_focus() {
                        ui.data_mut(|d| d.insert_temp(id, buf));
                    } else {
                        ui.data_mut(|d| d.remove::<String>(id));
                    }
                }
            }
            if items != before {
                *value = if items.is_empty() { String::new() } else { serde_json::to_string(&items).unwrap_or_default() };
            }
        }
        _ => {
            ui.add(TextEdit::singleline(value).hint_text(placeholder).desired_width(300.0));
        }
    }
}
