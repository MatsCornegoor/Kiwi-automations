//! Automations: list + form editor.

use crate::app::{KiwiApp, Msg, Page};
use crate::form::{parse_value, show_value, ActionRow, AutomationForm, ProjectsMode, QueryRow, ScheduleMode, TriggerKind, WEEKDAYS};
use crate::widgets::{self, card, section_title, settings_block, settings_row, settings_section, ERR};
use eframe::egui::{self, ComboBox, RichText, TextEdit, Ui};
use kiwi_core::automation::{Automation, RouteRule};
use kiwi_core::connector::{Connector, Field, ItemField, Preset, Registry};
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
                        if let Some(r) = &last {
                            if widgets::status_pill(ui, r.status).interact(egui::Sense::click()).on_hover_text(format!("Last run {}", widgets::ago(r.created_at))).clicked() {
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
    fn fields_editor(&mut self, ui: &mut Ui, salt: &str, c: &Connector, context: &str, fields: &[Field], rows: &mut Vec<QueryRow>) {
        for f in fields {
            if !rows.iter().any(|r| r.key == f.key) {
                rows.push(QueryRow { key: f.key.clone(), value: String::new() });
            }
        }
        for f in fields {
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
                settings_block(ui, false, &title, f.help.as_deref(), control);
            } else {
                settings_row(ui, false, &title, f.help.as_deref(), control);
            }
        }
    }

    /// One list of actions (on_start / on_success / on_failure), picked from
    /// the trigger connector's presets for this moment. Actions in the file
    /// that match no preset are listed so they can be removed.
    #[allow(clippy::too_many_arguments)]
    fn actions_editor(&mut self, ui: &mut Ui, first: bool, title: &str, desc: &str, when: &str, rows: &mut Vec<ActionRow>, registry: &Registry, trigger_cid: Option<&str>) {
        let trigger = trigger_cid.and_then(|id| registry.get(id)).cloned();
        let presets: Vec<Preset> = trigger.as_ref().map(|c| c.manifest.presets.iter().filter(|p| p.when == when).cloned().collect()).unwrap_or_default();

        // Which row, if any, each preset stands for.
        let mut claimed: Vec<Option<usize>> = vec![];
        if let Some(c) = &trigger {
            for p in &presets {
                let target = format!("{}.{}", c.id(), p.action);
                let text_arg = c.manifest.actions.get(&p.action).and_then(|a| a.text_arg.as_deref());
                let want = normalize_args(p.args.clone(), text_arg);
                let hit = rows.iter().enumerate().position(|(i, r)| {
                    !claimed.contains(&Some(i)) && r.target == target && crate::form::row_args(r).ok().map(|v| normalize_args(v, text_arg)) == Some(want.clone())
                });
                claimed.push(hit);
            }
        }

        settings_block(ui, first, title, Some(desc), |ui| {
            let p = widgets::pal(ui);
            let mut remove = None;
            for (i, row) in rows.iter().enumerate() {
                if is_script_row(row) {
                    continue; // shown in the Scripts panel
                }
                let preset = claimed.iter().position(|c| *c == Some(i)).map(|pi| &presets[pi]);
                egui::Frame::new().stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            match preset {
                                Some(pr) => {
                                    ui.label(&pr.label);
                                    if let Some(text) = preset_preview(pr, trigger.as_ref()) {
                                        ui.label(RichText::new(text).small().monospace().color(p.muted_fg));
                                    }
                                }
                                None => {
                                    ui.label(&row.target);
                                    ui.label(RichText::new("Set in the automation file").small().color(p.muted_fg));
                                }
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }
            if let Some(i) = remove {
                rows.remove(i);
            }

            let available: Vec<&Preset> = presets.iter().enumerate().filter(|(pi, _)| claimed[*pi].is_none()).map(|(_, pr)| pr).collect();
            if trigger.is_none() {
                ui.label(RichText::new("Actions act on the item that started the run, so they need a connector trigger.").small().color(p.muted_fg));
            } else if presets.is_empty() {
                ui.label(RichText::new("This connector has no actions for this moment.").small().color(p.muted_fg));
            } else if !available.is_empty() {
                let mut add = None;
                ComboBox::from_id_salt(("add-action", when)).selected_text("+ Add action").width(300.0).show_ui(ui, |ui| {
                    for pr in &available {
                        if ui.selectable_label(false, &pr.label).clicked() {
                            add = Some((*pr).clone());
                        }
                    }
                });
                if let (Some(pr), Some(c)) = (add, &trigger) {
                    let map = [(format!("{}.{}", c.id(), pr.action), pr.args.clone())].into_iter().collect();
                    rows.extend(crate::form::action_rows(&[map]));
                }
            }
        });
    }

    /// "Map a field": pick an item field, then map its values to projects.
    fn route_map_editor(&mut self, ui: &mut Ui, form: &mut AutomationForm, registry: &Registry, projects: &[String]) {
        let connector_id = form.source.split('.').next().unwrap_or("").to_string();
        let connector = (form.trigger == TriggerKind::Source).then(|| registry.get(&connector_id)).flatten().cloned();
        let fields: Vec<ItemField> = connector.as_ref().map(|c| c.manifest.item_fields.clone()).unwrap_or_default();
        if form.route_field.is_empty() {
            if let Some(f) = fields.first() {
                form.route_field = f.key.clone();
            }
        }

        settings_row(ui, false, "Item field", Some("The field of each item that decides its project."), |ui| {
            if fields.is_empty() {
                ui.add(TextEdit::singleline(&mut form.route_field).hint_text("e.g. project_id").desired_width(200.0));
            } else {
                let current = fields.iter().find(|f| f.key == form.route_field).map(|f| f.label().to_string()).unwrap_or_else(|| form.route_field.clone());
                ComboBox::from_id_salt("route-field").selected_text(current).width(200.0).show_ui(ui, |ui| {
                    for f in &fields {
                        ui.selectable_value(&mut form.route_field, f.key.clone(), f.label());
                    }
                });
            }
        });

        // The field's values, from the connector, fetched once per (connector, field).
        let has_choices = fields.iter().any(|f| f.key == form.route_field && f.choices);
        let key = (connector_id.clone(), form.route_field.clone());
        if has_choices && !self.choices.contains_key(&key) {
            self.choices.insert(key.clone(), None);
            if let (Some(c), Some(env)) = (connector.clone(), self.env.clone()) {
                let (cid, field) = key.clone();
                self.spawn(move || {
                    let r = env.cfg.connector_config(&cid).and_then(|cfg| c.choices(&field, cfg)).map_err(|e| format!("{e:#}"));
                    Msg::Choices(cid, field, r)
                });
            }
        }
        let choices: Option<Vec<kiwi_connector_sdk::Choice>> = match self.choices.get(&key) {
            Some(Some(Ok(c))) => Some(c.clone()),
            _ => None,
        };
        let field_label = fields.iter().find(|f| f.key == form.route_field).map(|f| f.label().to_string()).unwrap_or_else(|| "Value".into());

        let mut refresh = false;
        settings_block(ui, false, "Mapping", Some(&format!("{field_label} → project. Items are matched on the value; names are kept for display.")), |ui| {
            match self.choices.get(&key) {
                Some(None) if has_choices => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(format!("Loading {}s…", field_label.to_lowercase()));
                    });
                }
                Some(Some(Err(e))) => {
                    ui.colored_label(ERR, RichText::new(format!("Couldn't load the list: {e}")).small());
                }
                _ => {}
            }
            let mut remove = None;
            for (i, rule) in form.route_rules.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    match &choices {
                        Some(list) => {
                            let shown = rule.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| if rule.value.is_empty() { format!("Choose a {}…", field_label.to_lowercase()) } else { rule.value.clone() });
                            ComboBox::from_id_salt(("route-value", i)).selected_text(shown).width(260.0).show_ui(ui, |ui| {
                                for c in list {
                                    if ui.selectable_label(rule.value == c.value, &c.label).clicked() {
                                        rule.value = c.value.clone();
                                        rule.label = Some(c.label.clone());
                                    }
                                }
                            });
                        }
                        None => {
                            ui.add(TextEdit::singleline(&mut rule.value).hint_text("value").desired_width(260.0));
                        }
                    }
                    ui.label("→");
                    let shown = if rule.project.is_empty() { "Choose a project…".to_string() } else { rule.project.clone() };
                    ComboBox::from_id_salt(("route-project", i)).selected_text(shown).width(200.0).show_ui(ui, |ui| {
                        for p in projects {
                            ui.selectable_value(&mut rule.project, p.clone(), p);
                        }
                    });
                    if ui.small_button("×").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                form.route_rules.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add mapping").clicked() {
                    form.route_rules.push(RouteRule::default());
                }
                if has_choices && ui.button("Reload list").clicked() {
                    refresh = true;
                }
            });
        });
        if refresh {
            self.choices.remove(&key);
        }

        settings_row(ui, false, "Other items", Some("Items whose value isn't mapped. Skipped items show up in Runs and run once you map them."), |ui| {
            let shown = form.route_otherwise.clone().unwrap_or_else(|| "Skip them".into());
            ComboBox::from_id_salt("route-otherwise").selected_text(shown).width(200.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut form.route_otherwise, None, "Skip them");
                for p in projects {
                    ui.selectable_value(&mut form.route_otherwise, Some(p.clone()), p);
                }
            });
        });
    }

    pub fn page_automation_form(&mut self, ui: &mut Ui) {
        let Some((path, mut form)) = self.form.take() else {
            self.page = Page::Automations;
            return;
        };
        let env = self.env.clone();
        let registry = env.as_ref().map(|e| e.registry.clone()).unwrap_or_default();
        let project_names: Vec<String> = env.as_ref().map(|e| e.cfg.projects.keys().cloned().collect()).unwrap_or_default();

        // Header.
        let mut action: Option<&str> = None;
        ui.horizontal(|ui| {
            if widgets::back_link(ui, "Automations").clicked() {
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
        if form.is_new {
            ui.add_space(8.0);
            claude_hint(ui);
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
                    settings_row(ui, false, "From", Some("The connector whose new items start a run. Set it up in its panel below."), |ui| {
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

        // One panel per connector: the trigger's first, then those whose tools Claude gets.
        let trigger_cid = (form.trigger == TriggerKind::Source).then(|| form.source.split('.').next().unwrap_or("").to_string()).filter(|c| !c.is_empty());
        if let Some(c) = trigger_cid.as_deref().and_then(|id| registry.get(id)).cloned() {
            self.trigger_panel(ui, &mut form, &c, &registry);
        }
        let mut remove_use = None;
        for id in form.uses.clone() {
            if Some(&id) == trigger_cid.as_ref() {
                continue;
            }
            let c = registry.get(&id);
            let title = c.map(connector_name).unwrap_or_else(|| id.clone());
            let (_, removed) = widgets::settings_panel(ui, &title, Some("Tools for Claude"), true, |ui| {
                settings_block(ui, true, "Claude can use it", Some(&tools_desc(c, &id)), |_| {});
            });
            if removed {
                remove_use = Some(id);
            }
        }
        if let Some(id) = remove_use {
            form.uses.retain(|u| *u != id);
        }
        self.scripts_panel(ui, &mut form);
        let addable: Vec<&Connector> = registry
            .connectors
            .iter()
            .filter(|c| (c.mcp_file().is_some() || !c.manifest.provides.skills.is_empty()) && !form.uses.iter().any(|u| u == c.id()) && Some(c.id()) != trigger_cid.as_deref())
            .collect();
        if !addable.is_empty() {
            ui.add_space(12.0);
            let mut add = None;
            ComboBox::from_id_salt("add-connector").selected_text("+ Give Claude a connector's tools").width(280.0).show_ui(ui, |ui| {
                for c in &addable {
                    if ui.selectable_label(false, connector_name(c)).clicked() {
                        add = Some(c.id().to_string());
                    }
                }
            });
            if let Some(id) = add {
                form.uses.push(id);
            }
        }

        // Where.
        settings_section(ui, "Where", |ui| {
            let projects_desc = match form.projects_mode {
                ProjectsMode::All => format!("Runs in every project ({}).", project_names.join(", ")),
                ProjectsMode::Selected => "Runs in the projects you pick.".to_string(),
                ProjectsMode::Map => "Each item goes to the project its value is mapped to.".to_string(),
                ProjectsMode::Route => "Each item names its project, e.g. a GitHub item's repo matches a project's repo.".to_string(),
            };
            let mut modes = vec![(ProjectsMode::All, "All"), (ProjectsMode::Selected, "Selected")];
            if form.trigger == TriggerKind::Source || matches!(form.projects_mode, ProjectsMode::Map | ProjectsMode::Route) {
                modes.push((ProjectsMode::Map, "Map a field"));
                modes.push((ProjectsMode::Route, "From the item"));
            }
            settings_row(ui, true, "Projects", Some(&projects_desc), |ui| {
                if widgets::segmented(ui, &mut form.projects_mode, &modes) && form.projects_mode == ProjectsMode::Route && form.route.trim().is_empty() {
                    form.route = "{{ item.repo }}".into();
                }
            });
            match form.projects_mode {
                ProjectsMode::All => {}
                ProjectsMode::Selected => {
                    settings_block(ui, false, "Selected projects", None, |ui| {
                        if project_names.is_empty() {
                            ui.weak("No projects yet — add one under Projects.");
                        } else {
                            // Keep projects that no longer exist visible so they can be removed.
                            let mut options = project_names.clone();
                            for s in &form.selected_projects {
                                if !options.contains(s) {
                                    options.push(s.clone());
                                }
                            }
                            widgets::multi_select(ui, "projects", &mut form.selected_projects, &options, &mut form.project_search, "Select projects…");
                        }
                    });
                }
                ProjectsMode::Route => {
                    settings_row(ui, false, "Project from", Some("A template that renders to a project name or a project's repo."), |ui| {
                        ui.add(TextEdit::singleline(&mut form.route).hint_text("{{ item.repo }}").desired_width(300.0));
                    });
                }
                ProjectsMode::Map => self.route_map_editor(ui, &mut form, &registry, &project_names),
            }
        });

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
            settings_row(
                ui,
                false,
                "Pull request",
                Some("Kiwi pushes the branch and opens a pull request with your gh login when Claude made changes."),
                |ui| {
                    if form.pull_request {
                        ui.checkbox(&mut form.pr_draft, "Draft");
                    }
                    widgets::toggle(ui, &mut form.pull_request);
                },
            );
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

        // Everything else lives in the file.
        let extra = form.file_only_settings();
        let mut open_file = false;
        settings_section(ui, "More settings", |ui| {
            let desc = "Timeouts, retries, isolation, tool rules, skills and script steps are set in the automation file. Ask Claude to change them (with Kiwi's tools), or edit the file; saving here keeps them.";
            settings_block(ui, true, if extra.is_empty() { "All defaults" } else { "Set in the file" }, Some(desc), |ui| {
                if !extra.is_empty() {
                    widgets::chips(ui, &extra);
                    ui.add_space(6.0);
                }
                if path.is_some() && ui.button("Open file").clicked() {
                    open_file = true;
                }
            });
        });
        if open_file {
            if let Some(p) = &path {
                if let Err(e) = super::open_path(p) {
                    self.toast(format!("{e:#}"), true);
                }
            }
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

    /// The trigger connector's panel: which source, its filters, how often
    /// to check, its tools for Claude, and its actions.
    fn trigger_panel(&mut self, ui: &mut Ui, form: &mut AutomationForm, c: &Connector, registry: &Registry) {
        let cid = c.id().to_string();
        let source_name = form.source.split_once('.').map(|(_, s)| s.to_string()).unwrap_or_default();
        widgets::settings_panel(ui, &connector_name(c), Some("Starts this automation"), false, |ui| {
            let sources = &c.manifest.provides.sources;
            let label = |s: &str| c.manifest.sources.get(s).and_then(|i| i.label.clone()).unwrap_or_else(|| s.to_string());
            if sources.len() > 1 {
                settings_row(ui, true, "Source", c.manifest.sources.get(&source_name).and_then(|i| i.description.as_deref()), |ui| {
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
            let first = sources.len() <= 1;
            let context = format!("source.{source_name}");
            let fields = c.fields(&context).to_vec();
            if fields.is_empty() {
                // No declared fields: plain key = value filters.
                settings_block(ui, first, "Filter", Some("Passed to the connector, e.g. label = claude."), |ui| {
                    let mut remove = None;
                    for (i, row) in form.query.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(TextEdit::singleline(&mut row.key).hint_text("key").desired_width(140.0));
                            ui.label("=");
                            ui.add(TextEdit::singleline(&mut row.value).hint_text("value").desired_width(300.0));
                            if ui.small_button("×").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        form.query.remove(i);
                    }
                    if ui.button("+ Add filter").clicked() {
                        form.query.push(QueryRow { key: String::new(), value: String::new() });
                    }
                });
            } else {
                // The first few fields, required ones and those with a value;
                // the rest behind "More filters". Keys the connector doesn't
                // declare stay in the file untouched.
                let has_value = |f: &Field| form.query.iter().any(|r| r.key == f.key && !r.value.trim().is_empty());
                let (shown, more): (Vec<(usize, Field)>, Vec<(usize, Field)>) =
                    fields.iter().cloned().enumerate().partition(|(i, f)| *i < 3 || f.required || has_value(f));
                let shown: Vec<Field> = shown.into_iter().map(|(_, f)| f).collect();
                let more: Vec<Field> = more.into_iter().map(|(_, f)| f).collect();
                self.fields_editor(ui, "query", c, &context, &shown, &mut form.query);
                if !more.is_empty() {
                    let id = egui::Id::unique(("more-filters", &form.name, &form.source));
                    let mut open: bool = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(false);
                    if open {
                        self.fields_editor(ui, "query", c, &context, &more, &mut form.query);
                    }
                    ui.add_space(8.0);
                    let label = if open { "Fewer filters".to_string() } else { format!("More filters ({})", more.len()) };
                    if ui.small_button(label).clicked() {
                        open = !open;
                        ui.ctx().data_mut(|d| d.insert_temp(id, open));
                    }
                    ui.add_space(8.0);
                }
            }
            settings_row(ui, false, "Check every", Some("How often Kiwi asks for new items."), |ui| {
                ui.add(TextEdit::singleline(&mut form.poll).hint_text("15m").desired_width(100.0));
            });
            if c.mcp_file().is_some() || !c.manifest.provides.skills.is_empty() {
                let mut on = form.uses.contains(&cid);
                settings_row(ui, false, "Claude can use it", Some(&tools_desc(Some(c), &cid)), |ui| {
                    if widgets::toggle(ui, &mut on).changed() {
                        form.uses.retain(|u| *u != cid);
                        if on {
                            form.uses.push(cid.clone());
                        }
                    }
                });
            }
            self.actions_editor(ui, false, "When it starts", "Before Claude starts, e.g. mark the item as in progress.", "start", &mut form.on_start, registry, Some(&cid));
            self.actions_editor(ui, false, "When it succeeds", "Steps Kiwi takes after Claude finishes, e.g. comment the pull request link.", "success", &mut form.on_success, registry, Some(&cid));
            self.actions_editor(ui, false, "When it fails", "After the last attempt.", "failure", &mut form.on_failure, registry, Some(&cid));
        });
    }

    /// Script steps (`script.<name>`), written with Claude through the MCP.
    /// Listed here so they can be seen and removed.
    fn scripts_panel(&mut self, ui: &mut Ui, form: &mut AutomationForm) {
        let any = [&form.on_start, &form.on_success, &form.on_failure].iter().any(|l| l.iter().any(is_script_row));
        if !any {
            return;
        }
        widgets::settings_panel(ui, "Scripts", Some("Written with Claude"), false, |ui| {
            let mut first = true;
            for (title, rows) in [("When it starts", &mut form.on_start), ("When it succeeds", &mut form.on_success), ("When it fails", &mut form.on_failure)] {
                if !rows.iter().any(is_script_row) {
                    continue;
                }
                settings_block(ui, first, title, None, |ui| {
                    let mut remove = None;
                    for (i, row) in rows.iter().enumerate().filter(|(_, r)| is_script_row(r)) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(row.target.trim_start_matches("script.")).monospace());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("×").on_hover_text("Remove this step").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    }
                    if let Some(i) = remove {
                        rows.remove(i);
                    }
                });
                first = false;
            }
        });
    }
}

fn is_script_row(r: &ActionRow) -> bool {
    r.target.starts_with("script.")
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

/// What "Claude can use it" gives: the MCP server and skills.
fn tools_desc(c: Option<&Connector>, id: &str) -> String {
    let Some(c) = c else { return format!("`{id}` is not installed.") };
    let mut parts = vec![];
    if c.mcp_file().is_some() {
        parts.push("its tools".to_string());
    }
    if !c.manifest.provides.skills.is_empty() {
        parts.push(format!("skills: {}", c.manifest.provides.skills.join(", ")));
    }
    format!("Claude gets {}, e.g. to comment or review itself. Pushing and merging stay blocked.", parts.join(" and "))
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

/// On a new automation: point out that Claude Code can write it, through
/// Kiwi's MCP server.
fn claude_hint(ui: &mut Ui) {
    const CMD: &str = "kiwi mcp install";
    let p = widgets::pal(ui);
    egui::Frame::new()
        .fill(p.muted)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Let Claude write it").family(widgets::medium()));
            ui.label(
                RichText::new("Describe the automation to Claude Code, e.g. \u{201c}Create a Kiwi automation that reviews new pull requests in my webshop repo\u{201d}. Claude writes it, dry-runs it and saves it disabled.")
                    .color(p.muted_fg),
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("Give Claude Code Kiwi's tools once with").color(p.muted_fg));
                ui.label(RichText::new(CMD).monospace());
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(CMD.to_string());
                }
            });
        });
}

/// Args in one shape for comparing: no args is `{}`, and a plain string is
/// the action's text field.
fn normalize_args(v: serde_json::Value, text_arg: Option<&str>) -> serde_json::Value {
    match v {
        serde_json::Value::Null => serde_json::json!({}),
        serde_json::Value::String(s) => match text_arg {
            Some(k) => serde_json::json!({ k: s }),
            None => serde_json::Value::String(s),
        },
        other => other,
    }
}

/// The text a preset posts, if it has one (its action's text field).
fn preset_preview(p: &Preset, c: Option<&Connector>) -> Option<String> {
    let key = c?.manifest.actions.get(&p.action)?.text_arg.as_deref()?;
    match &p.args {
        serde_json::Value::String(s) => Some(s.clone()),
        v => v.get(key).and_then(|t| t.as_str()).map(String::from),
    }
}
