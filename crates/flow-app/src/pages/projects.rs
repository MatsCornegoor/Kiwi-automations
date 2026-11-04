//! Projects: the repos automations run in.

use crate::app::FlowApp;
use crate::widgets::{self, card, settings_block, settings_row, settings_section, ERR, OK};
use eframe::egui::{self, RichText, TextEdit, Ui};
use flow_core::config::ProjectConfig;
use flow_core::config_edit;

#[derive(Clone, Default)]
pub struct ProjectForm {
    pub original: Option<String>,
    pub name: String,
    pub use_remote: bool,
    pub remote: String,
    pub path: String,
    pub base: String,
    pub repo: String,
    pub setup: String,
    pub domains: String,
    pub error: Option<String>,
}

impl FlowApp {
    pub fn edit_project(&mut self, name: Option<String>) {
        let p = name.as_ref().and_then(|n| self.env.as_ref()?.cfg.projects.get(n).cloned());
        self.project_form = Some(match (name, p) {
            (Some(n), Some(p)) => ProjectForm {
                original: Some(n.clone()),
                name: n,
                use_remote: p.remote.is_some(),
                remote: p.remote.unwrap_or_default(),
                path: p.path.unwrap_or_default(),
                base: p.base,
                repo: p.repo.unwrap_or_default(),
                setup: p.setup.unwrap_or_default(),
                domains: p.allowed_domains.join("\n"),
                error: None,
            },
            _ => ProjectForm { base: "main".into(), ..Default::default() },
        });
    }

    pub fn page_projects(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        if self.project_form.is_some() {
            self.project_form_ui(ui, &env);
            return;
        }
        ui.horizontal(|ui| {
            ui.vertical(|ui| widgets::page_title(ui, "Projects", Some("Repositories automations run in. Each run gets its own worktree.")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if widgets::primary_button(ui, "+ Add project").clicked() {
                    self.edit_project(None);
                }
            });
        });
        if env.cfg.projects.is_empty() {
            card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.weak("No projects yet. Add a local folder or a git remote.");
                    ui.add_space(16.0);
                });
            });
            return;
        }
        let mut edit = None;
        let mut runs_for = None;
        for (name, p) in &env.cfg.projects {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).family(widgets::medium()).size(15.0));
                        ui.label(RichText::new(p.source().unwrap_or_default()).monospace().small());
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(format!("base {}", p.base));
                            if let Some(r) = &p.repo {
                                ui.weak(format!("· GitHub {r}"));
                            }
                            if p.setup.is_some() {
                                ui.weak("· setup script");
                            }
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Edit").clicked() {
                            edit = Some(name.clone());
                        }
                        if ui.button("Runs").clicked() {
                            runs_for = Some(name.clone());
                        }
                        if env.paths.mirror(name).join("HEAD").exists() {
                            widgets::pill(ui, "mirrored", OK);
                        } else {
                            ui.weak("not mirrored yet");
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        if let Some(n) = edit {
            self.edit_project(Some(n));
        }
        if let Some(n) = runs_for {
            self.runs_filter = crate::app::RunsFilter { project: n, ..Default::default() };
            self.page = crate::app::Page::Runs;
            self.refresh();
        }
    }

    fn project_form_ui(&mut self, ui: &mut Ui, env: &flow_runner::Env) {
        let mut form = self.project_form.take().unwrap();
        let mut action = None;
        if widgets::back_link(ui, "Projects").clicked() {
            action = Some("back");
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(form.original.clone().unwrap_or("New project".into())).size(24.0).family(widgets::semibold()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if form.original.is_some() && widgets::danger_button(ui, "Remove project").clicked() {
                    action = Some("delete");
                }
                if widgets::primary_button(ui, "Save").clicked() {
                    action = Some("save");
                }
            });
        });
        if let Some(e) = &form.error {
            ui.colored_label(ERR, e);
        }

        settings_section(ui, "Project", |ui| {
            settings_row(ui, true, "Name", Some("Letters, digits, - and _."), |ui| {
                ui.add_enabled(form.original.is_none(), TextEdit::singleline(&mut form.name).hint_text("webshop").desired_width(260.0));
            });
            settings_row(ui, false, "Source", Some("Flow keeps its own mirror; your checkout is never modified."), |ui| {
                widgets::segmented(ui, &mut form.use_remote, &[(false, "Local folder"), (true, "Git remote")]);
            });
            if form.use_remote {
                settings_row(ui, false, "Remote URL", None, |ui| {
                    ui.add(TextEdit::singleline(&mut form.remote).hint_text("git@github.com:me/webshop.git").desired_width(380.0));
                });
            } else {
                settings_row(ui, false, "Folder", None, |ui| {
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            form.path = p.display().to_string();
                            if form.name.is_empty() {
                                form.name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            }
                        }
                    }
                    ui.add(TextEdit::singleline(&mut form.path).hint_text("~/code/webshop").desired_width(320.0));
                });
            }
            settings_row(ui, false, "Base branch", Some("New worktrees start from this branch."), |ui| {
                ui.add(TextEdit::singleline(&mut form.base).hint_text("main").desired_width(160.0));
            });
            settings_row(ui, false, "GitHub repo", Some("owner/name. Routes GitHub items to this project and is used for pull requests."), |ui| {
                ui.add(TextEdit::singleline(&mut form.repo).hint_text("me/webshop").desired_width(260.0));
            });
        });

        settings_section(ui, "Runs", |ui| {
            settings_block(ui, true, "Setup script", Some("Runs in every new worktree, e.g. to install dependencies."), |ui| {
                ui.add(
                    TextEdit::multiline(&mut form.setup)
                        .hint_text("pnpm install --frozen-lockfile")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .code_editor()
                        .margin(egui::Margin::symmetric(10, 8)),
                );
            });
            settings_block(ui, false, "Network domains", Some("Extra domains Claude's commands may reach in this project, one per line."), |ui| {
                widgets::lines_edit(ui, &mut form.domains, "registry.npmjs.org", 2);
            });
        });
        let file = env.paths.config_file();
        match action {
            Some("back") => return,
            Some("delete") => {
                match config_edit::remove_project(&file, form.original.as_deref().unwrap_or_default()) {
                    Ok(()) => {
                        self.toast(format!("Removed {}", form.name), false);
                        self.refresh();
                        return;
                    }
                    Err(e) => form.error = Some(format!("{e:#}")),
                }
            }
            Some("save") => {
                let p = ProjectConfig {
                    remote: form.use_remote.then(|| form.remote.clone()),
                    path: (!form.use_remote).then(|| form.path.clone()),
                    base: form.base.clone(),
                    setup: Some(form.setup.clone()),
                    repo: Some(form.repo.clone()),
                    allowed_domains: widgets::split_lines(&form.domains),
                };
                let src_empty = if form.use_remote { form.remote.trim().is_empty() } else { form.path.trim().is_empty() };
                let res = if src_empty { Err(anyhow::anyhow!("enter a folder or a git remote")) } else { config_edit::set_project(&file, form.name.trim(), &p) };
                match res {
                    Ok(()) => {
                        self.toast(format!("Saved {}", form.name.trim()), false);
                        self.refresh();
                        return;
                    }
                    Err(e) => form.error = Some(format!("{e:#}")),
                }
            }
            _ => {}
        }
        self.project_form = Some(form);
    }
}
