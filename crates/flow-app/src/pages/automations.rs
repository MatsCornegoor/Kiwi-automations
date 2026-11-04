//! Automations: list + form editor.

use crate::app::{FlowApp, Page};
use crate::form::{ActionRow, ProjectsMode, QueryRow, ScheduleMode, TriggerKind, WEEKDAYS};
use crate::widgets::{self, card, field_label, section, ERR};
use eframe::egui::{self, ComboBox, Grid, RichText, TextEdit, Ui};
use flow_core::automation::{Automation, Cleanup, IsolationMode, SessionMode};
use flow_core::db::RunFilter;

const MODELS: [(&str, &str); 4] = [("", "Default"), ("sonnet", "Sonnet"), ("opus", "Opus"), ("haiku", "Haiku")];

impl FlowApp {
    pub fn page_automations(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                widgets::page_title(ui, "Automations", Some("What Claude should do, when, and where."));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if widgets::primary_button(ui, "+ New automation").clicked() {
                    self.edit_automation(None);
                }
            });
        });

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
                    ui.vertical(|ui| {
                        let title = ui.add(egui::Label::new(RichText::new(&a.name).strong().size(15.0)).sense(egui::Sense::click()));
                        if title.clicked() {
                            open = Some(a.name.clone());
                        }
                        if let Some(d) = &a.meta.description {
                            ui.weak(d);
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(flow_engine::describe_trigger(a)).monospace().small());
                            ui.weak("·");
                            let projects = if let Some(r) = &a.meta.route {
                                format!("route {r}")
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
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Run now").clicked() {
                            run = Some(a.name.clone());
                        }
                        if ui.button("Edit").clicked() {
                            open = Some(a.name.clone());
                        }
                        if let Some(r) = &last {
                            if widgets::status_pill(ui, r.status).interact(egui::Sense::click()).on_hover_text(format!("Last run {}", widgets::ago(r.created_at))).clicked() {
                                open_run = Some(r.id.clone());
                            }
                        } else {
                            ui.weak("never ran");
                        }
                    });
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
    }

    pub fn page_automation_form(&mut self, ui: &mut Ui) {
        let Some((path, mut form)) = self.form.take() else {
            self.page = Page::Automations;
            return;
        };
        let env = self.env.clone();
        let registry = env.as_ref().map(|e| e.registry.clone()).unwrap_or_default();
        let project_names: Vec<String> = env.as_ref().map(|e| e.cfg.projects.keys().cloned().collect()).unwrap_or_default();
        let pr_skill_status = env.as_ref().map(|e| flow_core::skills::status(flow_core::skills::bundled("flow-pr").unwrap(), &e.paths.skills_dir()));
        let mut install_pr_skill = false;

        // Header.
        let mut action: Option<&str> = None;
        ui.horizontal(|ui| {
            if ui.link("‹ Automations").clicked() {
                action = Some("back");
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(if form.is_new { "New automation".to_string() } else { form.name.clone() }).size(22.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !form.is_new {
                    if widgets::danger_button(ui, "Delete").clicked() {
                        action = Some("delete");
                    }
                    if ui.button("Open file").clicked() {
                        action = Some("file");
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
        section(ui, "General");
        card(ui, |ui| {
            Grid::new("general").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Name", Some("Used as the file name; letters, digits, - and _"));
                ui.add_enabled(form.is_new, TextEdit::singleline(&mut form.name).hint_text("fix-issues").desired_width(320.0));
                ui.end_row();
                field_label(ui, "Description", None);
                ui.add(TextEdit::singleline(&mut form.description).hint_text("What this automation does").desired_width(f32::INFINITY));
                ui.end_row();
                field_label(ui, "Enabled", Some("Disabled automations only run when you press Run now"));
                widgets::toggle(ui, &mut form.enabled);
                ui.end_row();
            });
        });

        // When.
        section(ui, "When");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut form.trigger, TriggerKind::Manual, "Manually");
                ui.selectable_value(&mut form.trigger, TriggerKind::Schedule, "On a schedule");
                ui.selectable_value(&mut form.trigger, TriggerKind::Source, "When a connector has new items");
            });
            ui.add_space(6.0);
            Grid::new("when").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| match form.trigger {
                TriggerKind::Manual => {
                    ui.weak("Runs only when you press Run now (or `flow automations run`).");
                    ui.end_row();
                }
                TriggerKind::Schedule => {
                    field_label(ui, "Repeat", None);
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("sched_mode").selected_text(form.schedule_mode.label()).show_ui(ui, |ui| {
                            for m in ScheduleMode::ALL {
                                ui.selectable_value(&mut form.schedule_mode, m, m.label());
                            }
                        });
                        match form.schedule_mode {
                            ScheduleMode::Daily | ScheduleMode::Weekdays => {
                                ui.add(TextEdit::singleline(&mut form.time).hint_text("09:00").desired_width(60.0));
                            }
                            ScheduleMode::Weekly => {
                                ComboBox::from_id_salt("weekday").selected_text(WEEKDAYS[form.weekday]).show_ui(ui, |ui| {
                                    for (i, d) in WEEKDAYS.iter().enumerate() {
                                        ui.selectable_value(&mut form.weekday, i, *d);
                                    }
                                });
                                ui.label("at");
                                ui.add(TextEdit::singleline(&mut form.time).hint_text("09:00").desired_width(60.0));
                            }
                            ScheduleMode::Every => {
                                ui.add(TextEdit::singleline(&mut form.interval).hint_text("1h, 30m, 2h30m").desired_width(90.0));
                            }
                            ScheduleMode::Custom => {
                                ui.add(TextEdit::singleline(&mut form.custom_schedule).hint_text("0 9 * * 1-5  or  RRULE:FREQ=WEEKLY;BYDAY=TU").desired_width(320.0));
                            }
                            ScheduleMode::Hourly => {}
                        }
                    });
                    ui.end_row();
                    if form.schedule_mode != ScheduleMode::Every {
                        if let Ok(s) = flow_core::schedule::Schedule::parse(&form.schedule_string()) {
                            ui.label("");
                            if let Some(next) = s.next_after(chrono::Local::now()) {
                                ui.weak(format!("Next: {}", widgets::when(next)));
                            }
                            ui.end_row();
                        }
                    }
                    field_label(ui, "Catch up", Some("If the Mac was asleep at the scheduled time, run once on wake when it is at most this late"));
                    ui.add(TextEdit::singleline(&mut form.grace).hint_text("1h (default)").desired_width(120.0));
                    ui.end_row();
                }
                TriggerKind::Source => {
                    field_label(ui, "Source", None);
                    let sources: Vec<String> = registry
                        .connectors
                        .iter()
                        .flat_map(|c| c.manifest.provides.sources.iter().map(move |s| format!("{}.{}", c.id(), s)))
                        .collect();
                    ComboBox::from_id_salt("source")
                        .selected_text(if form.source.is_empty() { "Choose…" } else { &form.source })
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for s in &sources {
                                ui.selectable_value(&mut form.source, s.clone(), s);
                            }
                        });
                    ui.end_row();
                    field_label(ui, "Filter", Some("Query passed to the connector, e.g. label = claude, repo = me/web, filter = @claude"));
                    ui.vertical(|ui| {
                        let mut remove = None;
                        for (i, row) in form.query.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add(TextEdit::singleline(&mut row.key).hint_text("key").desired_width(120.0));
                                ui.label("=");
                                ui.add(TextEdit::singleline(&mut row.value).hint_text("value").desired_width(260.0));
                                if ui.small_button("×").clicked() {
                                    remove = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove {
                            form.query.remove(i);
                        }
                        if ui.small_button("+ Add filter").clicked() {
                            form.query.push(QueryRow { key: String::new(), value: String::new() });
                        }
                    });
                    ui.end_row();
                    field_label(ui, "Check every", None);
                    ui.add(TextEdit::singleline(&mut form.poll).hint_text("15m").desired_width(90.0));
                    ui.end_row();
                    field_label(ui, "Existing items", None);
                    ui.checkbox(&mut form.backfill, "Also run for items that already exist the first time");
                    ui.end_row();
                    field_label(ui, "Changes", None);
                    ui.checkbox(&mut form.retrigger_on_change, "Run again when an item changes");
                    ui.end_row();
                }
            });
            if form.trigger != TriggerKind::Manual {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    field_label(ui, "Precheck", Some("Shell command run before each run; a non-zero exit skips the run"));
                    ui.add(TextEdit::singleline(&mut form.precheck).hint_text("optional, e.g. gh auth status").desired_width(f32::INFINITY));
                });
            }
        });

        // Where.
        section(ui, "Where");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut form.projects_mode, ProjectsMode::All, "All projects");
                ui.selectable_value(&mut form.projects_mode, ProjectsMode::Selected, "Selected projects");
                ui.selectable_value(&mut form.projects_mode, ProjectsMode::Route, "Match the item");
            });
            ui.add_space(4.0);
            match form.projects_mode {
                ProjectsMode::All => {
                    ui.weak(format!("Runs in every project ({}).", project_names.join(", ")));
                }
                ProjectsMode::Selected => {
                    if project_names.is_empty() {
                        ui.weak("No projects yet — add one under Projects.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        for p in &project_names {
                            let mut on = form.selected_projects.contains(p);
                            if ui.checkbox(&mut on, p).changed() {
                                if on {
                                    form.selected_projects.push(p.clone());
                                } else {
                                    form.selected_projects.retain(|x| x != p);
                                }
                            }
                        }
                    });
                }
                ProjectsMode::Route => {
                    ui.add(TextEdit::singleline(&mut form.route).hint_text("{{ item.repo }}").desired_width(320.0));
                    ui.weak("Rendered per item; matches a project name or a project's GitHub repo.");
                }
            }
        });

        // Claude.
        section(ui, "Claude");
        card(ui, |ui| {
            Grid::new("claude").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Connectors", Some("Their skills and MCP servers are available to Claude during the run"));
                ui.horizontal_wrapped(|ui| {
                    let usable: Vec<_> = registry.connectors.iter().filter(|c| !c.manifest.provides.skills.is_empty() || c.manifest.provides.mcp).collect();
                    if usable.is_empty() {
                        ui.weak("none with skills or MCP");
                    }
                    for c in usable {
                        let id = c.id().to_string();
                        let mut on = form.uses.contains(&id);
                        if ui.checkbox(&mut on, &id).changed() {
                            if on {
                                form.uses.push(id);
                            } else {
                                form.uses.retain(|x| x != &id);
                            }
                        }
                    }
                });
                ui.end_row();
                field_label(ui, "Skill", Some("Claude is told to use this skill"));
                let skills: Vec<String> = registry
                    .connectors
                    .iter()
                    .filter(|c| form.uses.contains(&c.id().to_string()))
                    .flat_map(|c| c.manifest.provides.skills.iter().map(move |s| format!("{}:{}", c.id(), s)))
                    .collect();
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("skill").selected_text(if form.skill.is_empty() { "None" } else { &form.skill }).width(220.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut form.skill, String::new(), "None");
                        for s in &skills {
                            ui.selectable_value(&mut form.skill, s.clone(), s);
                        }
                    });
                    ui.add(TextEdit::singleline(&mut form.skill).hint_text("or type a skill name").desired_width(180.0));
                });
                ui.end_row();
                field_label(ui, "Model", None);
                ui.horizontal(|ui| {
                    for (v, label) in MODELS {
                        ui.selectable_value(&mut form.model, v.to_string(), label);
                    }
                    ui.add(TextEdit::singleline(&mut form.model).hint_text("model id").desired_width(160.0));
                });
                ui.end_row();
                field_label(ui, "Budget", Some("Maximum spend per run"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut form.budget_enabled, "Limit to");
                    ui.add_enabled(form.budget_enabled, egui::DragValue::new(&mut form.budget).prefix("$").speed(0.1).range(0.05..=500.0).max_decimals(2));
                });
                ui.end_row();
                field_label(ui, "Timeout", None);
                ui.add(TextEdit::singleline(&mut form.timeout).hint_text("60m (default)").desired_width(120.0));
                ui.end_row();
                field_label(ui, "Isolation", Some("Strict runs the whole Claude process under a Seatbelt profile with a network proxy"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut form.isolation, IsolationMode::Standard, "Standard");
                    ui.selectable_value(&mut form.isolation, IsolationMode::Strict, "Strict");
                });
                ui.end_row();
                field_label(ui, "Session", Some("Continue: resume the previous session in the same worktree"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut form.session, SessionMode::Fresh, "Fresh each run");
                    ui.selectable_value(&mut form.session, SessionMode::Reuse, "Continue previous");
                });
                ui.end_row();
            });
            egui::CollapsingHeader::new("Permissions & network").id_salt("adv").show(ui, |ui| {
                ui.checkbox(&mut form.custom_tools, "Custom tool allowlist (one rule per line)");
                ui.add_enabled_ui(form.custom_tools, |ui| {
                    widgets::lines_edit(ui, &mut form.allowed_tools, "Read\nEdit\nBash(pnpm test:*)", 6);
                });
                ui.label(RichText::new("Denied tools").strong());
                widgets::lines_edit(ui, &mut form.denied_tools, "Bash(rm:*)", 2);
                ui.label(RichText::new("Extra network domains").strong());
                widgets::lines_edit(ui, &mut form.allowed_domains, "registry.npmjs.org", 2);
                ui.label(RichText::new("Extra system prompt").strong());
                ui.add(TextEdit::multiline(&mut form.system_prompt).desired_rows(2).desired_width(f32::INFINITY));
            });
        });

        // After.
        section(ui, "After the run");
        card(ui, |ui| {
            Grid::new("after").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Pull request", Some("Claude writes the title and description with the flow-pr skill; Flow pushes the branch and opens the PR with your `gh` login"));
                ui.vertical(|ui| {
                    ui.checkbox(&mut form.pull_request, "Create a pull request (flow-pr skill)");
                    if form.pull_request {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.checkbox(&mut form.pr_draft, "Open as draft");
                        });
                        let installed = pr_skill_status == Some(flow_core::skills::Status::Installed) || pr_skill_status == Some(flow_core::skills::Status::Modified);
                        if !installed {
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.colored_label(widgets::WARN, "The flow-pr skill isn't installed.");
                                if ui.small_button("Install").clicked() {
                                    install_pr_skill = true;
                                }
                            });
                        }
                    }
                });
                ui.end_row();
                field_label(ui, "Worktree", None);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut form.cleanup, Cleanup::KeepIfChanged, "Keep if changed");
                    ui.selectable_value(&mut form.cleanup, Cleanup::Keep, "Always keep");
                    ui.selectable_value(&mut form.cleanup, Cleanup::Delete, "Delete");
                });
                ui.end_row();
            });
            let actions: Vec<String> = registry
                .connectors
                .iter()
                .flat_map(|c| c.manifest.provides.actions.iter().map(move |a| format!("{}.{}", c.id(), a)))
                .collect();
            for (label, rows, salt) in [("On success", &mut form.on_success, "succ"), ("On failure", &mut form.on_failure, "fail")] {
                ui.add_space(6.0);
                ui.label(RichText::new(label).strong());
                let mut remove = None;
                for (i, row) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt((salt, i))
                            .selected_text(if row.target.is_empty() { "Action…" } else { &row.target })
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                for a in &actions {
                                    ui.selectable_value(&mut row.target, a.clone(), a);
                                }
                            });
                        ui.add(TextEdit::singleline(&mut row.args).hint_text("text, or JSON like {\"draft\": true}").desired_width(380.0));
                        if ui.small_button("×").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    rows.remove(i);
                }
                if ui.small_button("+ Add action").clicked() {
                    rows.push(ActionRow::default());
                }
            }
        });

        // Prompt.
        section(ui, "Prompt");
        card(ui, |ui| {
            ui.add(TextEdit::multiline(&mut form.prompt).desired_rows(10).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.weak("Variables:");
                for v in ["{{ item.title }}", "{{ item.body }}", "{{ item.url }}", "{{ project.name }}", "{{ run.branch }}", "{{ now }}"] {
                    if ui.small_button(v).on_hover_text("Insert").clicked() {
                        form.prompt.push_str(v);
                    }
                }
            });
        });

        // Recent runs.
        if !form.is_new {
            if let Some(db) = env.as_ref().and_then(|e| e.db().ok()) {
                let runs = db.list_runs(&RunFilter { automation: Some(form.name.clone()), limit: Some(10), ..Default::default() }).unwrap_or_default();
                if !runs.is_empty() {
                    section(ui, "Recent runs");
                    if let Some(id) = self.runs_table(ui, &runs, false) {
                        self.form = Some((path, form));
                        self.open_run(&id);
                        return;
                    }
                }
            }
        }

        if install_pr_skill {
            if let Some(e) = &env {
                match flow_core::skills::install(flow_core::skills::bundled("flow-pr").unwrap(), &e.paths.skills_dir()) {
                    Ok(_) => self.toast("Installed the flow-pr skill", false),
                    Err(err) => self.toast(format!("{err:#}"), true),
                }
            }
        }
        match action {
            Some("back") => {
                self.page = Page::Automations;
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
                self.page = Page::Automations;
                return;
            }
            Some("file") => {
                if let Some(p) = &path {
                    let _ = crate::pages::open_path(p);
                }
            }
            Some(a @ ("save" | "run")) => {
                let dir = env.as_ref().map(|e| e.paths.automations_dir()).unwrap_or_default();
                match form.save(&dir, path.as_deref()) {
                    Ok(name) => {
                        form.error = None;
                        if let Some(e) = &self.engine {
                            e.refresh();
                        }
                        self.refresh();
                        let new_path = path.clone().or_else(|| Some(dir.join(format!("{name}.md"))));
                        form.is_new = false;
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
}

