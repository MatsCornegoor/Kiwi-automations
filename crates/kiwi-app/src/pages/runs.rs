//! Runs: history and the live run view.

use crate::app::{KiwiApp, Page};
use crate::events::Event;
use crate::widgets::{self, card, ERR, OK, WARN};
use eframe::egui::{self, ComboBox, Grid, RichText, Ui};
use kiwi_core::db::{Run, RunStatus};
use std::path::{Path, PathBuf};

const STATUSES: [RunStatus; 5] = [RunStatus::Running, RunStatus::Queued, RunStatus::Succeeded, RunStatus::Failed, RunStatus::Skipped];

impl KiwiApp {
    /// A clickable table of runs spanning the full width; returns the id of a clicked run.
    pub fn runs_table(&self, ui: &mut Ui, runs: &[Run], show_automation: bool) -> Option<String> {
        use egui_extras::{Column, TableBuilder};
        let mut clicked = None;
        card(ui, |ui| {
            let mut t = TableBuilder::new(ui)
                .id_salt(("runs", show_automation))
                .striped(true)
                .vscroll(false)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(96.0))
                .column(Column::remainder().at_least(220.0).clip(true));
            if show_automation {
                t = t.column(Column::auto().at_least(110.0));
            }
            t.column(Column::auto().at_least(80.0))
                .column(Column::exact(80.0))
                .column(Column::exact(70.0))
                .column(Column::exact(56.0))
                .header(22.0, |mut h| {
                    let mut heads = vec!["Status", "Run"];
                    if show_automation {
                        heads.push("Automation");
                    }
                    heads.extend(["Project", "Started", "Duration", "Cost"]);
                    for name in heads {
                        h.col(|ui| {
                            ui.label(RichText::new(name).small().weak());
                        });
                    }
                })
                .body(|mut body| {
                    for r in runs {
                        let mut note = vec![];
                        if r.pr_url.is_some() {
                            note.push("PR".to_string());
                        } else if r.changed {
                            note.push("changed".to_string());
                        }
                        if let Some(i) = &r.item_id {
                            note.push(i.clone());
                        }
                        if r.attempt > 1 {
                            note.push(format!("attempt {}", r.attempt));
                        }
                        if let Some(at) = r.retry_at {
                            note.push(format!("retry {}", widgets::ago(at)));
                        }
                        if let Some(reason) = &r.reason {
                            note.push(reason.chars().take(90).collect());
                        }
                        body.row(if note.is_empty() { 30.0 } else { 42.0 }, |mut row| {
                            row.col(|ui| {
                                widgets::status_pill(ui, r.status);
                            });
                            row.col(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&r.id).monospace());
                                    if !note.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(note.join(" · ")).small().weak()).truncate());
                                    }
                                });
                            });
                            if show_automation {
                                row.col(|ui| {
                                    ui.label(&r.automation);
                                });
                            }
                            row.col(|ui| {
                                ui.label(&r.project);
                            });
                            row.col(|ui| {
                                ui.label(widgets::ago(r.created_at)).on_hover_text(widgets::when(r.created_at));
                            });
                            row.col(|ui| {
                                ui.label(widgets::duration(r));
                            });
                            row.col(|ui| {
                                ui.label(widgets::cost(r.cost_usd));
                            });
                            if row.response().on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                clicked = Some(r.id.clone());
                            }
                        });
                    }
                });
        });
        clicked
    }

    pub fn page_runs(&mut self, ui: &mut Ui) {
        widgets::page_title(ui, "Runs", Some("Every Claude session kiwi started, newest first."));
        let mut changed = false;
        ui.horizontal(|ui| {
            let names: Vec<String> = self.automations.iter().map(|a| a.name.clone()).collect();
            let f = &mut self.runs_filter;
            ComboBox::from_id_salt("f_auto")
                .selected_text(if f.automation.is_empty() { "All automations" } else { &f.automation })
                .show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut f.automation, String::new(), "All automations").changed();
                    for n in &names {
                        changed |= ui.selectable_value(&mut f.automation, n.clone(), n).changed();
                    }
                });
            ComboBox::from_id_salt("f_status")
                .selected_text(f.status.map(|s| s.as_str()).unwrap_or("All statuses"))
                .show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut f.status, None, "All statuses").changed();
                    for s in STATUSES {
                        changed |= ui.selectable_value(&mut f.status, Some(s), s.as_str()).changed();
                    }
                });
            if !f.project.is_empty() {
                if ui.button(format!("project: {} ×", f.project)).clicked() {
                    f.project.clear();
                    changed = true;
                }
            }
        });
        if changed {
            self.refresh();
        }
        ui.add_space(6.0);
        if self.runs.is_empty() {
            card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.weak("No runs yet.");
                    ui.add_space(16.0);
                });
            });
            return;
        }
        let runs = self.runs.clone();
        if let Some(id) = self.runs_table(ui, &runs, true) {
            self.open_run(&id);
        }
    }

    pub fn page_run(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        let Some(view) = self.run_view.as_mut() else {
            self.page = Page::Runs;
            return;
        };
        // Refresh the run row while it isn't final, and the timeline always.
        if view.run.as_ref().is_none_or(|r| !r.status.is_final()) {
            if let Ok(db) = env.db() {
                view.run = db.get_run(&view.id).ok().flatten();
            }
        }
        view.timeline.update(&env.paths.log_file(&view.id));
        let Some(run) = view.run.clone() else {
            ui.colored_label(ERR, format!("No run {}", view.id));
            return;
        };
        // The run that retried this one (started by the engine later on).
        let retried_by: Option<String> = if run.retry_at.is_some() || run.status == RunStatus::Failed {
            env.db().ok().and_then(|db| db.retried_by(&run.id).ok().flatten()).map(|r| r.id)
        } else {
            None
        };
        let transcript = env.paths.transcript_file(&run.id);
        let has_transcript = transcript.exists();
        let mut open_id: Option<String> = None;

        let offer_sign_in = self.offers_sign_in(&run);
        let mut action: Option<&str> = None;
        if widgets::back_link(ui, "Runs").clicked() {
            action = Some("back");
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(&run.id).size(22.0).family(widgets::semibold()));
            widgets::status_tag(ui, run.status);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Signed out, a rerun would fail again: signing in comes first.
                if offer_sign_in {
                    if widgets::primary_button(ui, "Sign in").clicked() {
                        action = Some("sign_in");
                    }
                    if ui.button("Rerun").clicked() {
                        action = Some("rerun");
                    }
                } else if run.project != "-" && widgets::primary_button(ui, "Rerun").clicked() {
                    action = Some("rerun");
                }
                let wt_exists = run.worktree.as_deref().is_some_and(|w| Path::new(w).exists());
                if wt_exists {
                    if ui.button("Open in Orca").clicked() {
                        action = Some("orca");
                    }
                    if ui.button("Open worktree").clicked() {
                        action = Some("worktree");
                    }
                }
                if ui.button("Show logs").clicked() {
                    action = Some("logs");
                }
                if has_transcript && ui.button("Open transcript").on_hover_text("The whole conversation as Markdown").clicked() {
                    action = Some("transcript");
                }
                if run.retry_at.is_some() && retried_by.is_none() && ui.button("Cancel retry").clicked() {
                    action = Some("cancel_retry");
                }
            });
        });
        ui.add_space(6.0);

        card(ui, |ui| {
            Grid::new("run_meta").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                let kv = |ui: &mut Ui, k: &str, v: String| {
                    ui.label(RichText::new(k).weak());
                    ui.label(v);
                    ui.end_row();
                };
                ui.label(RichText::new("Automation").weak());
                if ui.link(&run.automation).clicked() {
                    action = Some("automation");
                }
                ui.end_row();
                kv(ui, "Project", run.project.clone());
                if run.attempt > 1 || run.retry_at.is_some() || retried_by.is_some() {
                    ui.label(RichText::new("Attempt").weak());
                    ui.horizontal(|ui| {
                        ui.label(run.attempt.to_string());
                        if let Some(prev) = &run.retry_of {
                            ui.weak("· retry of");
                            if ui.link(RichText::new(prev).monospace()).clicked() {
                                open_id = Some(prev.clone());
                            }
                        }
                        if let Some(next) = &retried_by {
                            ui.weak("· retried as");
                            if ui.link(RichText::new(next).monospace()).clicked() {
                                open_id = Some(next.clone());
                            }
                        } else if let Some(at) = run.retry_at {
                            ui.colored_label(WARN, format!("· retrying {} ({})", widgets::ago(at), at.format("%H:%M:%S")));
                        }
                    });
                    ui.end_row();
                }
                let item: Option<kiwi_connector_sdk::Item> = run.item_json.as_deref().and_then(|s| serde_json::from_str(s).ok());
                if let Some(item) = &item {
                    ui.label(RichText::new("Item").weak());
                    ui.horizontal(|ui| {
                        let title = item.str("title").unwrap_or(&item.id).to_string();
                        match item.str("url") {
                            Some(url) => {
                                ui.hyperlink_to(title, url);
                            }
                            None => {
                                ui.label(title);
                            }
                        }
                        ui.weak(&item.id);
                    });
                    ui.end_row();
                }
                kv(
                    ui,
                    "Branch",
                    format!(
                        "{}{}{}",
                        run.branch.clone().unwrap_or("–".into()),
                        if run.changed { "  · changed" } else { "" },
                        if run.pushed { "  · pushed" } else { "" }
                    ),
                );
                if let Some(url) = &run.pr_url {
                    ui.label(RichText::new("Pull request").weak());
                    ui.hyperlink_to(url, url);
                    ui.end_row();
                }
                kv(ui, "Worktree", run.worktree.clone().unwrap_or("–".into()));
                kv(ui, "Started", format!("{} · {}", widgets::when(run.started_at.unwrap_or(run.created_at)), widgets::duration(&run)));
                kv(ui, "Cost", format!("{}{}", widgets::cost(run.cost_usd), run.turns.map(|t| format!(" · {t} turns")).unwrap_or_default()));
                if let Some(s) = &run.session_id {
                    kv(ui, "Session", s.clone());
                }
                if let Some(r) = &run.reason {
                    ui.label(RichText::new("Reason").weak());
                    ui.colored_label(ERR, r);
                    ui.end_row();
                }
            });
        });

        // Tabs.
        let run_dir = env.paths.run_dir(&run.id);
        let mut tabs: Vec<(&str, Option<PathBuf>)> = vec![
            ("Session", None),
            ("Prompt", Some(run_dir.join("prompt.md"))),
            ("Kiwi log", Some(kiwi_runner::run::kiwi_log_file(&env.paths, &run.id))),
        ];
        for (label, p) in [("Setup", run_dir.join("setup.log")), ("Stderr", env.paths.stderr_file(&run.id)), ("Network", run_dir.join("proxy.log"))] {
            if std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
                tabs.push((label, Some(p)));
            }
        }
        ui.add_space(10.0);
        let view = self.run_view.as_mut().unwrap();
        let opts: Vec<(usize, &str)> = tabs.iter().enumerate().map(|(i, (l, _))| (i, *l)).collect();
        widgets::segmented(ui, &mut view.tab, &opts);
        ui.add_space(6.0);
        match tabs.get(view.tab) {
            Some((_, Some(p))) => {
                let text = std::fs::read_to_string(p).unwrap_or_else(|_| "(empty)".into());
                card(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace().size(12.5)).wrap());
                });
            }
            _ => {
                if view.timeline.events.is_empty() {
                    ui.weak(if run.status.is_final() { "No Claude session for this run." } else { "Waiting for Claude…" });
                }
                for ev in &view.timeline.events {
                    render_event(ui, ev);
                    ui.add_space(4.0);
                }
                if !run.status.is_final() {
                    // Time since Claude last wrote anything (stall detection
                    // stops the run after the automation's stall timeout).
                    let idle = std::fs::metadata(env.paths.log_file(&run.id))
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok());
                    ui.horizontal(|ui| {
                        match idle {
                            Some(d) if d.as_secs() >= 120 => {
                                ui.colored_label(WARN, format!("running… no output for {}m", d.as_secs() / 60));
                            }
                            _ => {
                                ui.weak("running…");
                            }
                        }
                    });
                }
            }
        }

        match action {
            Some("back") => self.page = Page::Runs,
            Some("rerun") => self.rerun(&run.id),
            Some("sign_in") => self.start_sign_in(),
            Some("automation") => self.edit_automation(Some(run.automation.clone())),
            Some("worktree") => {
                if let Some(w) = &run.worktree {
                    let cmd = env.cfg.open_command.clone();
                    let r = match cmd {
                        Some(c) => std::process::Command::new("sh").arg("-c").arg(format!("{c} \"$1\"")).arg("sh").arg(w).status().map(|_| ()).map_err(anyhow::Error::from),
                        None if kiwi_core::connector::which("code").is_some() => std::process::Command::new("code").arg(w).status().map(|_| ()).map_err(anyhow::Error::from),
                        None => crate::pages::open_path(Path::new(w)),
                    };
                    if let Err(e) = r {
                        self.toast(format!("{e:#}"), true);
                    }
                }
            }
            Some("orca") => {
                if let Some(w) = &run.worktree {
                    match std::process::Command::new("orca").args(["repo", "add", "--path", w]).output() {
                        Ok(o) if o.status.success() => self.toast("Added to Orca", false),
                        Ok(o) => self.toast(String::from_utf8_lossy(&o.stderr).trim().to_string(), true),
                        Err(e) => self.toast(format!("orca: {e}"), true),
                    }
                }
            }
            Some("logs") => {
                let _ = crate::pages::open_path(&env.paths.logs_dir());
            }
            Some("transcript") => {
                if let Err(e) = crate::pages::open_path(&transcript) {
                    self.toast(format!("{e:#}"), true);
                }
            }
            Some("cancel_retry") => match env.db().and_then(|db| db.cancel_retry(&run.id, "retry cancelled")) {
                Ok(()) => {
                    if let Some(v) = self.run_view.as_mut() {
                        v.run = None;
                    }
                    self.toast("Retry cancelled", false);
                }
                Err(e) => self.toast(format!("{e:#}"), true),
            },
            _ => {}
        }
        if let Some(id) = open_id {
            self.open_run(&id);
        }
    }
}

fn render_event(ui: &mut Ui, ev: &Event) {
    match ev {
        Event::System(s) => {
            ui.label(RichText::new(s).small().weak());
        }
        Event::Text(t) => {
            card(ui, |ui| {
                ui.add(egui::Label::new(t).wrap());
            });
        }
        Event::Tool { id, name, arg, input, result, error } => {
            let header = RichText::new(format!(
                "{}  {}{}",
                name,
                arg.chars().take(110).collect::<String>(),
                match (result, error) {
                    (None, _) => "   …".to_string(),
                    (Some(_), true) => "   × denied/error".to_string(),
                    _ => String::new(),
                }
            ))
            .monospace()
            .size(12.5)
            .color(if *error { ERR } else { ui.visuals().text_color() });
            let p = widgets::pal(ui);
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, if *error { ERR.gamma_multiply(0.6) } else { p.border }))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 4 })
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::CollapsingHeader::new(header).id_salt(id).show(ui, |ui| {
                        ui.label(RichText::new(input).monospace().size(12.0).color(p.muted_fg));
                        if let Some(r) = result {
                            ui.separator();
                            ui.add(egui::Label::new(RichText::new(r).monospace().size(12.0)).wrap());
                        }
                    });
                });
        }
        Event::Result { ok, summary, text } => {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::pill(ui, if *ok { "succeeded" } else { "failed" }, if *ok { OK } else { ERR });
                    ui.weak(summary);
                });
                if let Some(t) = text {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(t).wrap());
                }
            });
        }
    }
}
