//! Projects: the repos automations run in.

use crate::app::KiwiApp;
use crate::widgets::{self, card, settings_block, settings_row, settings_section, ERR, OK};
use eframe::egui::{self, RichText, TextEdit, Ui};
use kiwi_core::config::ProjectConfig;
use kiwi_core::config_edit;

use crate::app::Msg;

/// After picking a repo, fill in the name and remote when they're still empty.
fn fill_from_repo(form: &mut ProjectForm) {
    let repo = form.repo.trim();
    if repo.is_empty() {
        return;
    }
    if form.name.trim().is_empty() && form.original.is_none() {
        form.name = repo.rsplit('/').next().unwrap_or(repo).to_string();
    }
    if form.use_remote && form.remote.trim().is_empty() {
        form.remote = format!("git@github.com:{repo}.git");
    }
}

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
    /// Search text in the GitHub repo picker (UI only).
    pub repo_search: String,
}

impl KiwiApp {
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
                repo_search: String::new(),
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

    /// The repos the GitHub connector can see, as `(value, label)`, fetched
    /// once and cached. `None` while loading; an error when there's no GitHub
    /// connector or it can't list them.
    fn github_repos(&mut self) -> Option<Result<Vec<(String, String)>, String>> {
        let env = self.env.clone()?;
        let key = ("github".to_string(), "repo".to_string());
        if !self.choices.contains_key(&key) {
            let Some(c) = env.registry.get("github").cloned() else {
                return Some(Err("the GitHub connector isn't installed".into()));
            };
            self.choices.insert(key.clone(), None);
            self.spawn(move || {
                let r = env.cfg.connector_config("github").and_then(|cfg| c.choices("repo", cfg)).map_err(|e| format!("{e:#}"));
                Msg::Choices("github".into(), "repo".into(), r)
            });
        }
        self.choices.get(&key).cloned().flatten().map(|r| r.map(|v| v.into_iter().map(|c| (c.value, c.label)).collect()))
    }

    fn project_form_ui(&mut self, ui: &mut Ui, env: &kiwi_runner::Env) {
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

        let repos = self.github_repos();
        settings_section(ui, "Project", |ui| {
            settings_row(ui, true, "Name", Some("Letters, digits, - and _."), |ui| {
                ui.add_enabled(form.original.is_none(), TextEdit::singleline(&mut form.name).hint_text("webshop").desired_width(260.0));
            });
            settings_row(ui, false, "Source", Some("Kiwi keeps its own mirror; your checkout is never modified."), |ui| {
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
                match &repos {
                    Some(Err(e)) => {
                        ui.add(TextEdit::singleline(&mut form.repo).hint_text("me/webshop").desired_width(260.0));
                        ui.colored_label(ERR, RichText::new("couldn't load repos").small()).on_hover_text(e);
                    }
                    _ => {
                        let opts = repos.as_ref().and_then(|r| r.as_ref().ok()).map(|v| v.as_slice());
                        if widgets::search_select(ui, "project-repo", &mut form.repo, opts, &mut form.repo_search, "Search your GitHub repos…", 300.0) {
                            fill_from_repo(&mut form);
                        }
                    }
                }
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
