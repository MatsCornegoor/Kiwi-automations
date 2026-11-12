//! Automations: list + form editor.

use crate::app::{KiwiApp, Msg, Page};
use crate::form::{parse_value, show_value, ActionRow, AutomationForm, ProjectsMode, QueryRow, ScheduleMode, TriggerKind, WEEKDAYS};
use crate::widgets::{self, card, section_title, settings_block, settings_row, settings_section, ERR};
use eframe::egui::{self, ComboBox, RichText, TextEdit, Ui};
use kiwi_core::automation::{Automation, Cleanup, IsolationMode, NoChanges, RouteRule, SessionMode};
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
                        out.push(kiwi_connector_sdk::Choice::new(r, format!("{r} · {name}")));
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
    /// arrays). `compact` lays them out as label + input, for inside actions.
    fn fields_editor(&mut self, ui: &mut Ui, salt: &str, c: &Connector, context: &str, fields: &[Field], rows: &mut Vec<QueryRow>, compact: bool) {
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
            let mut control = |ui: &mut Ui| field_input(ui, id, f, value, options.as_ref());
            let title = format!("{}{}", f.label(), if f.required { " *" } else { "" });
            if compact {
                ui.horizontal(|ui| {
                    ui.add_sized([150.0, 20.0], egui::Label::new(RichText::new(&title).weak()).truncate());
                    control(ui);
                });
                // Action text can use the run's variables.
                if matches!(f.kind.as_str(), "text" | "textarea") {
                    ui.horizontal(|ui| {
                        ui.add_space(150.0 + ui.spacing().item_spacing.x);
                        variable_menu(ui, &mut rows[idx].value);
                    });
                }
                if let Some(h) = &f.help {
                    ui.weak(RichText::new(h).small());
                }
            } else if f.kind == "textarea" {
                settings_block(ui, false, &title, f.help.as_deref(), control);
            } else {
                settings_row(ui, false, &title, f.help.as_deref(), control);
            }
        }
    }

    /// One list of actions (on_start / on_success / on_failure). The trigger's
    /// connector presets for this moment show as switches; other actions are
    /// "custom" and edited in full.
    #[allow(clippy::too_many_arguments)]
    fn actions_editor(&mut self, ui: &mut Ui, salt: &str, first: bool, title: &str, desc: &str, when: &str, rows: &mut Vec<ActionRow>, registry: &Registry, trigger_cid: Option<&str>) {
        let trigger = trigger_cid.and_then(|id| registry.get(id)).cloned();
        // Actions of the trigger's connector (they act on its item), or of all
        // connectors without one. Targets already in use stay pickable.
        let mut targets: Vec<(String, String)> = registry
            .connectors
            .iter()
            .filter(|c| trigger.as_ref().is_none_or(|t| t.id() == c.id()))
            .flat_map(|c| {
                c.manifest.provides.actions.iter().map(move |a| {
                    let label = c.manifest.actions.get(a).and_then(|i| i.label.clone()).map(|l| format!("{} · {l}", c.id())).unwrap_or_else(|| format!("{}.{a}", c.id()));
                    (format!("{}.{a}", c.id()), label)
                })
            })
            .collect();
        for r in rows.iter() {
            if !r.target.is_empty() && !targets.iter().any(|(t, _)| t == &r.target) {
                targets.push((r.target.clone(), r.target.clone()));
            }
        }

        // Which row, if any, each preset stands for.
        let presets: Vec<Preset> = trigger.as_ref().map(|c| c.manifest.presets.iter().filter(|p| p.when == when).cloned().collect()).unwrap_or_default();
        let mut claimed: Vec<Option<usize>> = vec![];
        for p in &presets {
            let c = trigger.as_ref().expect("presets come from the trigger");
            let target = format!("{}.{}", c.id(), p.action);
            let text_arg = c.manifest.actions.get(&p.action).and_then(|a| a.text_arg.as_deref());
            let want = normalize_args(p.args.clone(), text_arg);
            let hit = rows.iter().enumerate().position(|(i, r)| {
                !claimed.contains(&Some(i)) && r.target == target && crate::form::row_args(r).ok().map(|v| normalize_args(v, text_arg)) == Some(want.clone())
            });
            claimed.push(hit);
        }

        settings_block(ui, first, title, Some(desc), |ui| {
            let mut toggled: Option<(usize, bool)> = None;
            for (pi, p) in presets.iter().enumerate() {
                let mut on = claimed[pi].is_some();
                ui.horizontal(|ui| {
                    if widgets::toggle(ui, &mut on).changed() {
                        toggled = Some((pi, on));
                    }
                    ui.label(&p.label);
                    if let Some(d) = &p.description {
                        ui.weak(RichText::new(d).small());
                    }
                });
                ui.add_space(4.0);
            }
            if !presets.is_empty() {
                ui.add_space(4.0);
            }

            let mut remove = None;
            for (i, row) in rows.iter_mut().enumerate() {
                if claimed.contains(&Some(i)) {
                    continue;
                }
                egui::Frame::new()
                    .stroke(egui::Stroke::new(1.0, widgets::pal(ui).border))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let shown = targets.iter().find(|(t, _)| t == &row.target).map(|(_, l)| l.clone()).unwrap_or_else(|| "Choose an action…".into());
                            ComboBox::from_id_salt((salt, "target", i)).selected_text(shown).width(300.0).show_ui(ui, |ui| {
                                for (t, l) in &targets {
                                    ui.selectable_value(&mut row.target, t.clone(), l);
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("×").on_hover_text("Remove").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                        let (cid, action) = row.target.split_once('.').unwrap_or(("", ""));
                        let declared = registry.get(cid).map(|c| (c.clone(), c.fields(&format!("action.{action}")).to_vec(), c.manifest.actions.get(action).and_then(|a| a.text_arg.clone())));
                        match declared {
                            Some((c, fields, text_arg)) if !fields.is_empty() => {
                                // A plain-text argument means the action's text field
                                // (`{{ … }}` is a template, not a JSON object).
                                let a = row.args.trim_start();
                                if let Some(k) = text_arg.filter(|_| !a.is_empty() && (!a.starts_with('{') || a.starts_with("{{"))) {
                                    row.fields.retain(|f| f.key != k);
                                    row.fields.push(QueryRow { key: k, value: std::mem::take(&mut row.args) });
                                }
                                ui.add_space(4.0);
                                self.fields_editor(ui, &format!("{salt}-{i}"), &c, &format!("action.{action}"), &fields, &mut row.fields, true);
                            }
                            // No declared fields: arguments, if any, live in the automation file.
                            _ if !row.args.trim().is_empty() => {
                                ui.add_space(4.0);
                                ui.weak(RichText::new("Arguments are set in the automation file.").small());
                            }
                            _ => {}
                        }
                    });
                ui.add_space(6.0);
            }

            if let Some((pi, on)) = toggled {
                if on {
                    let c = trigger.as_ref().expect("presets come from the trigger");
                    let p = &presets[pi];
                    let map = [(format!("{}.{}", c.id(), p.action), p.args.clone())].into_iter().collect();
                    rows.extend(crate::form::action_rows(&[map]));
                } else if let Some(i) = claimed[pi] {
                    rows.remove(i);
                }
            } else if let Some(i) = remove {
                rows.remove(i);
            }
            ui.horizontal_wrapped(|ui| {
                let label = if presets.is_empty() { "+ Add action" } else { "+ Custom action" };
                if ui.button(label).clicked() {
                    // With one connector to pick from, start on its first action.
                    let only = targets.iter().map(|(t, _)| t.split('.').next().unwrap_or("")).collect::<std::collections::BTreeSet<_>>();
                    let target = if only.len() == 1 { targets.first().map(|(t, _)| t.clone()).unwrap_or_default() } else { String::new() };
                    rows.push(ActionRow { target, ..Default::default() });
                }
            });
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
        settings_section(ui, "When", |ui| {
            settings_row(ui, true, "Trigger", None, |ui| {
                widgets::segmented(
                    ui,
                    &mut form.trigger,
                    &[(TriggerKind::Manual, "Manually"), (TriggerKind::Schedule, "On a schedule"), (TriggerKind::Source, "Connector items")],
                );
            });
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
                    settings_row(ui, false, "Catch up", Some("If the Mac was asleep at the scheduled time, run once on wake when it's at most this late."), |ui| {
                        ui.add(TextEdit::singleline(&mut form.grace).hint_text("1h (default)").desired_width(120.0));
                    });
                }
                TriggerKind::Source => {
                    let sources: Vec<String> = registry
                        .connectors
                        .iter()
                        .flat_map(|c| c.manifest.provides.sources.iter().map(move |s| format!("{}.{}", c.id(), s)))
                        .collect();
                    settings_row(ui, false, "Source", Some("The connector and source that produce items."), |ui| {
                        ComboBox::from_id_salt("source")
                            .selected_text(if form.source.is_empty() { "Choose…" } else { &form.source })
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                for s in &sources {
                                    ui.selectable_value(&mut form.source, s.clone(), s);
                                }
                            });
                    });
                    // Declared query fields get a form; anything else stays editable as key = value.
                    let (cid, source_name) = form.source.split_once('.').unwrap_or(("", ""));
                    let declared = registry.get(cid).map(|c| (c.clone(), c.fields(&format!("source.{source_name}")).to_vec()));
                    let declared_keys: Vec<String> = declared.as_ref().map(|(_, f)| f.iter().map(|f| f.key.clone()).collect()).unwrap_or_default();
                    if let Some((c, fields)) = declared.as_ref().filter(|(_, f)| !f.is_empty()) {
                        self.fields_editor(ui, "query", c, &format!("source.{source_name}"), fields, &mut form.query, false);
                    }
                    let (title, desc) = if declared_keys.is_empty() {
                        ("Filter", "Passed to the connector, e.g. label = claude, repo = me/web.")
                    } else {
                        ("More filters", "Other keys passed to the connector as they are.")
                    };
                    settings_block(ui, false, title, Some(desc), |ui| {
                        let mut remove = None;
                        for (i, row) in form.query.iter_mut().enumerate() {
                            if declared_keys.contains(&row.key) {
                                continue;
                            }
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
                        ui.add_space(4.0);
                        if ui.add(egui::Button::new("+ Add filter").min_size(egui::vec2(120.0, 32.0))).clicked() {
                            form.query.push(QueryRow { key: String::new(), value: String::new() });
                        }
                    });
                    settings_row(ui, false, "Check every", Some("How often Kiwi asks the connector for new items."), |ui| {
                        ui.add(TextEdit::singleline(&mut form.poll).hint_text("15m").desired_width(100.0));
                    });
                    settings_row(ui, false, "Existing items", Some("The first time, also run for items that already exist."), |ui| {
                        widgets::toggle(ui, &mut form.backfill);
                    });
                    settings_row(ui, false, "Changed items", Some("Run again when an item changes."), |ui| {
                        widgets::toggle(ui, &mut form.retrigger_on_change);
                    });
                }
            }
            if form.trigger != TriggerKind::Manual {
                settings_row(ui, false, "Precheck", Some("Shell command run before each run. A non-zero exit skips the run."), |ui| {
                    ui.add(TextEdit::singleline(&mut form.precheck).hint_text("optional, e.g. gh auth status").desired_width(300.0));
                });
            }
        });

        // Where.
        settings_section(ui, "Where", |ui| {
            let projects_desc = match form.projects_mode {
                ProjectsMode::All => format!("Runs in every project ({}).", project_names.join(", ")),
                ProjectsMode::Selected => "Runs in the projects you pick.".to_string(),
                ProjectsMode::Map => "Each item goes to the project its value is mapped to.".to_string(),
                ProjectsMode::Route => "Rendered per item; matches a project name or a project's GitHub repo.".to_string(),
            };
            settings_row(ui, true, "Projects", Some(&projects_desc), |ui| {
                widgets::segmented(
                    ui,
                    &mut form.projects_mode,
                    &[(ProjectsMode::All, "All"), (ProjectsMode::Selected, "Selected"), (ProjectsMode::Map, "Map a field"), (ProjectsMode::Route, "Template")],
                );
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
                    settings_row(ui, false, "Route", None, |ui| {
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
            settings_row(ui, false, "Timeout", Some("Stop a run that takes longer than this."), |ui| {
                ui.add(TextEdit::singleline(&mut form.timeout).hint_text("60m (default)").desired_width(120.0));
            });
            settings_row(ui, false, "Stall timeout", Some("Stop a run when Claude shows no activity for this long. off disables it."), |ui| {
                ui.add(TextEdit::singleline(&mut form.stall_timeout).hint_text("15m (default)").desired_width(120.0));
            });
            settings_row(
                ui,
                false,
                "Retries",
                Some("Run a failed run again, waiting twice as long before each next try. Budget stops and pull request errors are not retried."),
                |ui| {
                    let suffix = if form.retries == 1 { " retry" } else { " retries" };
                    ui.add(egui::DragValue::new(&mut form.retries).speed(0.05).range(0..=5).suffix(suffix));
                    if form.retries > 0 {
                        ui.label(RichText::new("after").weak());
                        ui.add(TextEdit::singleline(&mut form.retry_delay).hint_text("1m").desired_width(70.0));
                    }
                },
            );
            settings_row(ui, false, "Isolation", Some("Strict runs the whole Claude process in a sandbox with a network proxy."), |ui| {
                widgets::segmented(ui, &mut form.isolation, &[(IsolationMode::Standard, "Standard"), (IsolationMode::Strict, "Strict")]);
            });
            settings_row(ui, false, "Session", Some("Continue resumes the previous session in the same worktree."), |ui| {
                widgets::segmented(ui, &mut form.session, &[(SessionMode::Fresh, "Fresh each run"), (SessionMode::Reuse, "Continue previous")]);
            });
            // Connectors that ship an MCP server, plus any already listed.
            let mut tool_options: Vec<String> = registry.connectors.iter().filter(|c| c.mcp_file().is_some()).map(|c| c.id().to_string()).collect();
            for u in &form.uses {
                if !tool_options.contains(u) {
                    tool_options.push(u.clone());
                }
            }
            if !tool_options.is_empty() {
                settings_block(
                    ui,
                    false,
                    "Connector tools",
                    Some("Let Claude use a connector's tools, e.g. GitHub to post its review on the pull request itself. Pushing and merging stay blocked."),
                    |ui| {
                        widgets::multi_select(ui, "uses", &mut form.uses, &tool_options, &mut form.uses_search, "None");
                    },
                );
            }
            settings_row(ui, false, "Custom tool allowlist", Some("Replace the default tools Claude may use."), |ui| {
                widgets::toggle(ui, &mut form.custom_tools);
            });
            if form.custom_tools {
                settings_block(ui, false, "Allowed tools", Some("One permission rule per line."), |ui| {
                    widgets::lines_edit(ui, &mut form.allowed_tools, "Read\nEdit\nBash(pnpm test:*)", 6);
                });
            }
            settings_block(ui, false, "Denied tools", Some("One permission rule per line."), |ui| {
                widgets::lines_edit(ui, &mut form.denied_tools, "Bash(rm:*)", 2);
            });
            settings_block(ui, false, "Extra network domains", Some("Added to the global and project allowlists for this automation."), |ui| {
                widgets::lines_edit(ui, &mut form.allowed_domains, "registry.npmjs.org", 2);
            });
            settings_block(ui, false, "Extra system prompt", None, |ui| {
                ui.add(TextEdit::multiline(&mut form.system_prompt).desired_rows(2).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
            });
        });

        // After.
        settings_section(ui, "After the run", |ui| {
            settings_row(
                ui,
                true,
                "Pull request",
                Some("Claude writes the title and description with the kiwi-pr skill; Kiwi pushes the branch and opens the PR with your gh login."),
                |ui| {
                    widgets::toggle(ui, &mut form.pull_request);
                },
            );
            if form.pull_request {
                settings_row(ui, false, "Open as draft", None, |ui| {
                    widgets::toggle(ui, &mut form.pr_draft);
                });
            }
            settings_row(ui, false, "No changes", Some("What a run counts as when Claude made no commits and left no changes."), |ui| {
                widgets::segmented(ui, &mut form.no_changes, &[(NoChanges::Succeed, "Succeeded"), (NoChanges::Skip, "Skipped"), (NoChanges::Fail, "Failed")]);
            });
            settings_row(ui, false, "Worktree", Some("What to do with the run's worktree afterwards."), |ui| {
                widgets::segmented(ui, &mut form.cleanup, &[(Cleanup::KeepIfChanged, "Keep if changed"), (Cleanup::Keep, "Always keep"), (Cleanup::Delete, "Delete")]);
            });
        });

        // Actions.
        settings_section(ui, "Actions", |ui| {
            let trigger_cid = (form.trigger == TriggerKind::Source).then(|| form.source.split('.').next().unwrap_or("").to_string());
            let tc = trigger_cid.as_deref();
            self.actions_editor(ui, "on_start", true, "When it starts", "After the precheck, before Claude starts, e.g. mark the task as in progress.", "start", &mut form.on_start, &registry, tc);
            self.actions_editor(ui, "on_success", false, "When it succeeds", "Steps only Kiwi can take after Claude finishes, e.g. comment the pull request link. To have Claude post its own result, ask for it in the prompt and turn on the connector's tools.", "success", &mut form.on_success, &registry, tc);
            self.actions_editor(ui, "on_failure", false, "When it fails", "After the last attempt.", "failure", &mut form.on_failure, &registry, tc);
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
                    // The add button, with the chosen values below it (right-aligned,
                    // like the other controls in a settings row).
                    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                        let mut add = None;
                        ComboBox::from_id_salt(id).selected_text("+ Add").width(180.0).show_ui(ui, |ui| {
                            for o in opts.iter().filter(|o| !items.contains(&o.value)) {
                                if ui.selectable_label(false, &o.label).clicked() {
                                    add = Some(o.value.clone());
                                }
                            }
                        });
                        if let Some(v) = add {
                            items.push(v);
                        }
                        if !items.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                let mut drop = None;
                                for (i, it) in items.iter().enumerate() {
                                    let label = opts.iter().find(|o| &o.value == it).map(|o| o.label.as_str()).unwrap_or(it);
                                    if ui.small_button(format!("{label}  ×")).clicked() {
                                        drop = Some(i);
                                    }
                                }
                                if let Some(i) = drop {
                                    items.remove(i);
                                }
                            });
                        }
                    });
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

/// Variables action text can use, as (template, description).
const VARIABLES: &[(&str, &str)] = &[
    ("run.result", "Claude's final message"),
    ("run.pr_url", "Pull request link"),
    ("run.status", "How the run ended"),
    ("run.branch", "The run's branch"),
    ("run.changed_files | join(', ')", "Changed files"),
    ("run.diff_stat", "Diff summary"),
    ("run.cost_usd", "Cost in dollars"),
    ("item.title", "The item's title"),
    ("item.url", "The item's link"),
    ("project.name", "Project name"),
    ("automation.name", "Automation name"),
];

/// "Insert variable" menu that appends `{{ … }}` to a text value.
fn variable_menu(ui: &mut Ui, value: &mut String) {
    ui.menu_button(RichText::new("{ } Insert variable").small(), |ui| {
        for (var, desc) in VARIABLES {
            let r = ui.add(egui::Button::new(RichText::new(*desc)).right_text(RichText::new(format!("{{{{ {var} }}}}")).monospace().small().weak()));
            if r.clicked() {
                if !value.is_empty() && !value.ends_with([' ', '\n']) {
                    value.push(' ');
                }
                value.push_str(&format!("{{{{ {var} }}}}"));
                ui.close();
            }
        }
        ui.separator();
        ui.weak(RichText::new("Earlier actions' results: {{ actions.<connector>.<action>.… }}").small());
    });
}
