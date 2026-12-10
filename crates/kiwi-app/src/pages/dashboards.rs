//! A dashboard: the snapshots its automation publishes, with a history strip,
//! actions and lookup picks. Opened from the Automations page.

use crate::app::{KiwiApp, Msg, Page};
use crate::dashview::{self, Event, View};
use crate::widgets::{self, ERR};
use eframe::egui::{self, RichText, Ui};
use kiwi_core::dashboard::{self, Snapshot};
use kiwi_core::db::Run;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct DashboardsState {
    /// The snapshot picked per dashboard (none = the latest).
    pub selected: HashMap<String, String>,
    /// The snapshot on screen: (automation, run id, snapshot).
    loaded: Option<(String, String, Result<Snapshot, String>)>,
    action_runs: HashMap<String, Run>,
    lookups: HashMap<String, Map<String, Value>>,
    state_at: Option<Instant>,
    /// Snapshot titles for the history stepper, by (automation, run id).
    titles: HashMap<(String, String), String>,
    /// The latest snapshot's suggestions for the automation editor:
    /// (automation, run id, nodes), with their tables and when they were read.
    suggest: Option<(String, String, Vec<Value>)>,
    suggest_lookups: HashMap<String, Map<String, Value>>,
    suggest_at: Option<Instant>,
}


/// `261208-142254-6eb8` → `Mon 8 Dec · 14:22`.
pub fn run_time(run_id: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(run_id.get(..13).unwrap_or(""), "%y%m%d-%H%M%S")
        .map(|t| t.format("%a %-d %b · %H:%M").to_string())
        .unwrap_or_else(|_| run_id.to_string())
}

impl KiwiApp {
    /// The lookup picks the latest snapshot suggested, for the automation
    /// editor. Nothing when there are none.
    pub fn suggestions_section(&mut self, ui: &mut Ui, name: &str) {
        let Some(env) = self.env.clone() else { return };
        let Some(latest) = dashboard::snapshot_ids(&env.paths, name).into_iter().next() else { return };
        if !matches!(&self.dashboards.suggest, Some((a, r, _)) if a == name && *r == latest) {
            let nodes = dashboard::load(&env.paths, name, &latest).map(|s| s.suggestions).unwrap_or_default();
            self.dashboards.suggest = Some((name.to_string(), latest.clone(), nodes));
            self.dashboards.suggest_at = None;
        }
        let nodes = self.dashboards.suggest.as_ref().map(|(_, _, n)| n.clone()).unwrap_or_default();
        if nodes.is_empty() {
            return;
        }
        if self.dashboards.suggest_at.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
            self.dashboards.suggest_at = Some(Instant::now());
            let mut lookups = HashMap::new();
            for t in nodes.iter().filter_map(|p| p["table"].as_str()) {
                if let Ok(table) = kiwi_core::lookup::load(&env.paths.lookups_dir(), t) {
                    lookups.insert(t.to_string(), table.rows.into_iter().collect());
                }
            }
            self.dashboards.suggest_lookups = lookups;
        }
        let no_runs = HashMap::new();
        let mut view = View {
            automation: name,
            run_id: &latest,
            title: name,
            action_runs: &no_runs,
            lookups: &self.dashboards.suggest_lookups,
            events: vec![],
            stretch: None,
            natural: 0.0,
        };
        widgets::settings_section(ui, "Suggestions", |ui| {
            ui.add_space(4.0);
            ui.weak(format!("Links the last run ({}) couldn't make. A pick is saved in the lookup table and used from the next run on.", run_time(&latest)));
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            view.nodes(ui, &nodes, "suggestions");
            ui.add_space(4.0);
        });
        for e in std::mem::take(&mut view.events) {
            if let Event::Pick { table, key, value } = e {
                match kiwi_core::lookup::set(&env.paths.lookups_dir(), &table, &key, value) {
                    Ok(()) => self.toast(format!("Saved {key} in {table}"), false),
                    Err(e) => self.toast(format!("{e:#}"), true),
                }
                self.dashboards.suggest_at = None;
            }
        }
    }

    pub fn open_dashboard(&mut self, name: &str) {
        self.dashboards.loaded = None;
        self.page = Page::Dashboard(name.to_string());
    }

    fn snapshot_title(&mut self, env: &kiwi_runner::Env, name: &str, id: &str) -> String {
        let key = (name.to_string(), id.to_string());
        if let Some(t) = self.dashboards.titles.get(&key) {
            return t.clone();
        }
        let t = dashboard::load(&env.paths, name, id).map(|s| s.title).unwrap_or_default();
        self.dashboards.titles.insert(key, t.clone());
        t
    }

    pub fn page_dashboard(&mut self, ui: &mut Ui, name: &str) {
        let Some(env) = self.env.clone() else { return };
        if widgets::back_link(ui, "Automations").clicked() {
            self.page = Page::Automations;
            return;
        }
        ui.add_space(6.0);
        let title = self.automations.iter().find(|a| a.name == name).and_then(|a| a.dashboard_title()).unwrap_or_else(|| name.to_string());
        let ids = dashboard::snapshot_ids(&env.paths, name);
        let mut chosen = self.dashboards.selected.get(name).filter(|id| ids.contains(id)).cloned().or_else(|| ids.first().cloned());
        let history: Vec<(String, String)> = ids.iter().map(|id| (id.clone(), self.snapshot_title(&env, name, id))).collect();
        let mut picked: Option<String> = None;

        // Header: title, the automation's state and its controls.
        let mut run_now = false;
        let mut edit = false;
        let mut open_last = None;
        let automation = self.automations.iter().find(|a| a.name == name).cloned();
        let status = self.snapshot.as_ref().and_then(|s| s.automations.iter().find(|s| s.name == name).cloned());
        let last = env.db().ok().and_then(|db| {
            db.list_runs(&kiwi_core::db::RunFilter { automation: Some(name.to_string()), limit: Some(1), ..Default::default() }).ok()?.into_iter().next()
        });
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new(&title).size(24.0).family(widgets::semibold()));
                if let Some(a) = &automation {
                    ui.horizontal(|ui| {
                        let muted = widgets::pal(ui).muted_fg;
                        let mut line = kiwi_engine::describe_trigger(a);
                        match status.as_ref().and_then(|s| s.next).filter(|_| a.meta.enabled) {
                            Some(next) => line.push_str(&format!(" · next {}", widgets::ago(next))),
                            None if !a.meta.enabled => line.push_str(" · disabled"),
                            None => {}
                        }
                        ui.label(RichText::new(line).color(muted));
                        if let Some(err) = status.as_ref().and_then(|s| s.error.clone()) {
                            ui.colored_label(ERR, RichText::new(format!("× {err}")).small());
                        }
                    });
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if automation.is_some() {
                    if ui.button("Run now").clicked() {
                        run_now = true;
                    }
                    if ui.button("Edit").on_hover_text("Edit the automation behind this dashboard").clicked() {
                        edit = true;
                    }
                    if let Some(r) = &last {
                        if widgets::status_tag(ui, r.status).interact(egui::Sense::click()).on_hover_text(format!("Last run {}", widgets::ago(r.created_at))).clicked() {
                            open_last = Some(r.id.clone());
                        }
                    }
                }
                // The history: the same stepper on every dashboard, drawn by
                // Kiwi itself.
                if !history.is_empty() {
                    ui.add_space(8.0);
                    picked = history_stepper(ui, name, &history, chosen.as_deref());
                }
            });
        });
        if let Some(id) = picked {
            chosen = Some(id);
        }
        if edit {
            self.edit_dashboard_automation(name);
            return;
        }
        if let Some(id) = open_last {
            self.open_run(&id);
            return;
        }
        // On an older snapshot, say so, with the way back.
        if let (Some(c), Some(latest)) = (chosen.clone(), ids.first()) {
            if c != *latest {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.weak(format!("Viewing {} ·", run_time(&c)));
                    if ui.link("Back to latest").clicked() {
                        chosen = Some(latest.clone());
                    }
                });
            }
        }
        if run_now {
            self.trigger(name, false);
        }
        let Some(run_id) = chosen else {
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                ui.weak("No snapshot yet. Run the automation to make the first one.");
            });
            return;
        };
        self.dashboards.selected.insert(name.to_string(), run_id.clone());

        // Load the snapshot when it changes, its actions' runs and lookups every few seconds.
        let fresh = matches!(&self.dashboards.loaded, Some((a, r, _)) if a == name && *r == run_id);
        if !fresh {
            let snap = dashboard::load(&env.paths, name, &run_id).map_err(|e| format!("{e:#}"));
            self.dashboards.loaded = Some((name.to_string(), run_id.clone(), snap));
            self.dashboards.state_at = None;
        }
        let snap = match &self.dashboards.loaded {
            Some((_, _, Ok(s))) => s.clone(),
            Some((_, _, Err(e))) => {
                ui.colored_label(ERR, e);
                return;
            }
            None => return,
        };
        if self.dashboards.state_at.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
            self.dashboards.state_at = Some(Instant::now());
            let mut actions = vec![];
            dashview::collect(&snap.body, &["action"], &mut actions);
            let mut runs = HashMap::new();
            if let Ok(db) = env.db() {
                for a in actions {
                    let id = dashview::action_item_id(name, &run_id, a);
                    if let Ok(Some(r)) = db.latest_run_for_item(a["automation"].as_str().unwrap_or(""), &id) {
                        runs.insert(id, r);
                    }
                }
            }
            self.dashboards.action_runs = runs;
            let mut picks = vec![];
            dashview::collect(&snap.body, &["lookup_pick"], &mut picks);
            let mut lookups = HashMap::new();
            for t in picks.iter().filter_map(|p| p["table"].as_str()) {
                if let Ok(table) = kiwi_core::lookup::load(&env.paths.lookups_dir(), t) {
                    lookups.insert(t.to_string(), table.rows.into_iter().collect());
                }
            }
            self.dashboards.lookups = lookups;
        }

        // The snapshot's title shows in the stepper; the body starts here.
        ui.add_space(14.0);

        let mut view = View {
            automation: name,
            run_id: &run_id,
            title: &snap.title,
            action_runs: &self.dashboards.action_runs,
            lookups: &self.dashboards.lookups,
            events: vec![],
            stretch: None,
            natural: 0.0,
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            view.nodes(ui, &snap.body, "b");
        });
        let events = std::mem::take(&mut view.events);

        // Footer: where it came from, and local components to promote.
        ui.add_space(18.0);
        let mut promote = None;
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("Run {run_id}"));
            if ui.small_button("Open run").clicked() {
                self.open_run(&run_id);
            }
            for (cname, c) in &snap.components {
                ui.weak("·");
                ui.weak(format!("{cname} ({})", c.origin));
                if c.origin == "local" && ui.small_button("Add to library").on_hover_text("Promote: other dashboards can use it, and runs see it in components_list").clicked() {
                    promote = Some((cname.clone(), c.source.clone()));
                }
            }
        });
        if let Some((cname, source)) = promote {
            match dashboard::write_library(&env.paths.components_dir(), &cname, &source) {
                Ok(_) => self.toast(format!("Added {cname} to the component library"), false),
                Err(e) => self.toast(format!("{e:#}"), true),
            }
        }

        for e in events {
            match e {
                Event::Action { automation, item } => {
                    let Some(engine) = self.engine.clone() else {
                        self.toast("The engine is not running", true);
                        continue;
                    };
                    self.toast(format!("Starting {automation}…"), false);
                    self.dashboards.state_at = None;
                    self.spawn(move || match engine.run_item(&automation, item) {
                        Ok(ids) => Msg::Toast(format!("Started {automation} ({})", ids.join(", ")), false),
                        Err(e) => Msg::Toast(format!("{e:#}"), true),
                    });
                }
                Event::Pick { table, key, value } => {
                    match kiwi_core::lookup::set(&env.paths.lookups_dir(), &table, &key, value) {
                        Ok(()) => self.toast(format!("Saved {key} in {table}"), false),
                        Err(e) => self.toast(format!("{e:#}"), true),
                    }
                    self.dashboards.state_at = None;
                }
                Event::OpenRun(id) => self.open_run(&id),
            }
        }
    }
}

/// The short name of a snapshot: its title up to the first " · ".
fn short_title(id: &str, title: &str) -> String {
    if title.is_empty() {
        run_time(id)
    } else {
        title.split(" · ").next().unwrap_or(title).to_string()
    }
}

/// The dashboard history as a stepper: ‹ older · newer ›, one snapshot per
/// step, and the title opens a menu of every snapshot. `history` is newest
/// first. Returns the snapshot picked. Laid out right to left.
fn history_stepper(ui: &mut Ui, name: &str, history: &[(String, String)], chosen: Option<&str>) -> Option<String> {
    let at = chosen.and_then(|c| history.iter().position(|h| h.0 == c)).unwrap_or(0);
    let current = &history[at];
    let mut picked = None;
    ui.spacing_mut().item_spacing.x = 2.0;
    // Right to left: newer, title, older.
    if ui.add_enabled(at > 0, egui::Button::new("›")).on_hover_text("Newer").clicked() {
        picked = Some(history[at - 1].0.clone());
    }
    let label = short_title(&current.0, &current.1);
    let r = ui.menu_button(label, |ui| {
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (i, (id, t)) in history.iter().enumerate() {
                let text = format!("{}  ·  {}{}", short_title(id, t), run_time(id), if i == 0 { "  (latest)" } else { "" });
                if ui.selectable_label(current.0 == *id, text).clicked() {
                    picked = Some(id.clone());
                    ui.close();
                }
            }
        });
    });
    r.response.on_hover_text(format!("{} · {}", if current.1.is_empty() { name } else { &current.1 }, run_time(&current.0)));
    if ui.add_enabled(at + 1 < history.len(), egui::Button::new("‹")).on_hover_text("Older").clicked() {
        picked = Some(history[at + 1].0.clone());
    }
    picked
}
