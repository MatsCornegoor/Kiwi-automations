//! Skills: install Flow's bundled Claude skills (e.g. flow-pr) and see your own.

use crate::app::FlowApp;
use crate::widgets::{self, card, section, OK, WARN};
use eframe::egui::{self, RichText, Ui};
use flow_core::skills::{self, Status};

impl FlowApp {
    pub fn page_skills(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        let dir = env.paths.skills_dir();
        let claude_dir = skills::claude_skills_dir();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                widgets::page_title(ui, "Skills", Some("Claude skills Flow copies into a run's worktree when an automation needs them."))
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.button("Open skills folder").clicked() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = crate::pages::open_path(&dir);
                }
            });
        });

        section(ui, "Bundled with Flow");
        let mut msg: Option<(String, bool)> = None;
        for s in skills::BUNDLED {
            let st = skills::status(s, &dir);
            let in_claude = skills::status(s, &claude_dir);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(s.name).strong().size(15.0));
                            match st {
                                Status::Installed => {
                                    widgets::pill(ui, "installed", OK);
                                }
                                Status::Modified => {
                                    widgets::pill(ui, "modified", WARN).on_hover_text("Your copy differs from the version bundled with this Flow");
                                }
                                Status::NotInstalled => {
                                    ui.weak("not installed");
                                }
                            }
                        });
                        ui.weak(s.description);
                        if s.name == flow_core::automation::PR_SKILL {
                            ui.label(RichText::new("Used by “Create a pull request” in an automation's After the run section.").small().weak());
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        match st {
                            Status::NotInstalled => {
                                if widgets::primary_button(ui, "Install").clicked() {
                                    msg = Some(match skills::install(s, &dir) {
                                        Ok(_) => (format!("Installed {}", s.name), false),
                                        Err(e) => (format!("{e:#}"), true),
                                    });
                                }
                            }
                            Status::Installed | Status::Modified => {
                                if widgets::danger_button(ui, "Remove").clicked() {
                                    msg = Some(match skills::remove(s.name, &dir) {
                                        Ok(()) => (format!("Removed {}", s.name), false),
                                        Err(e) => (format!("{e:#}"), true),
                                    });
                                }
                                if st == Status::Modified && ui.button("Reset to bundled").clicked() {
                                    msg = Some(match skills::install(s, &dir) {
                                        Ok(_) => (format!("Reset {}", s.name), false),
                                        Err(e) => (format!("{e:#}"), true),
                                    });
                                }
                                if ui.button("Edit").clicked() {
                                    let _ = crate::pages::open_path(&dir.join(s.name).join("SKILL.md"));
                                }
                            }
                        }
                        let label = if in_claude == Status::NotInstalled { "Also add to Claude Code" } else { "Added to Claude Code" };
                        let r = ui.add_enabled(in_claude == Status::NotInstalled, egui::Button::new(label));
                        if r.on_hover_text(format!("Copy to {} so you can use it in your own Claude Code sessions", claude_dir.display())).clicked() {
                            msg = Some(match skills::install(s, &claude_dir) {
                                Ok(p) => (format!("Added to {}", p.display()), false),
                                Err(e) => (format!("{e:#}"), true),
                            });
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }

        let own: Vec<_> = skills::list(&dir).into_iter().filter(|i| skills::bundled(&i.name).is_none()).collect();
        section(ui, "Your skills");
        card(ui, |ui| {
            if own.is_empty() {
                ui.weak(format!(
                    "Put a folder with a SKILL.md in {} to use it as an automation's skill (by name, e.g. `skill: my-skill`).",
                    dir.display()
                ));
            }
            for i in &own {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&i.name).strong());
                    if let Some(d) = &i.description {
                        ui.weak(d);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Open").clicked() {
                            let _ = crate::pages::open_path(&i.dir);
                        }
                    });
                });
            }
        });
        if let Some((m, bad)) = msg {
            self.toast(m, bad);
        }
    }
}
