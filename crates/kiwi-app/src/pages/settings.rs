//! Settings: a list of rows that apply immediately (no Save button).

use crate::app::KiwiApp;
use crate::widgets::{self, settings_block, settings_row, settings_section, ERR};
use eframe::egui::{self, RichText, TextEdit, Ui};
use kiwi_core::{builtin, config_edit, secret, KiwiConfig};
use kiwi_engine::login;
use std::path::Path;

#[derive(Default)]
pub struct SettingsState {
    loaded: bool,
    max_runs: usize,
    token: String,
    keychain: bool,
    domains: String,
    error: Option<String>,
}

pub fn theme_from(s: Option<&str>) -> egui::ThemePreference {
    match s {
        Some("light") => egui::ThemePreference::Light,
        Some("dark") => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    }
}

fn theme_name(t: egui::ThemePreference) -> &'static str {
    match t {
        egui::ThemePreference::Light => "light",
        egui::ThemePreference::Dark => "dark",
        egui::ThemePreference::System => "system",
    }
}

/// Write a default kiwi.toml and the built-in connectors (like `kiwi init`).
pub fn init_config(config_dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let file = config_dir.join("kiwi.toml");
    if !file.exists() {
        std::fs::write(&file, kiwi_core::config::DEFAULT_CONFIG)?;
    }
    let cfg = KiwiConfig::load(config_dir)?;
    let paths = cfg.paths(config_dir.to_path_buf());
    paths.ensure()?;
    for b in builtin::BUILTINS {
        builtin::install(b, &paths.connectors_dir(), false)?;
    }
    Ok(())
}

impl KiwiApp {
    pub fn page_settings(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        if !self.settings.loaded {
            let s = &mut self.settings;
            s.max_runs = env.cfg.max_concurrent_runs;
            s.token = env.cfg.claude_token.clone().unwrap_or_default();
            s.keychain = cfg!(target_os = "macos");
            s.domains = env.cfg.isolation.allowed_domains.join("\n");
            s.loaded = true;
        }
        let file = env.paths.config_file();
        let mut save: Vec<anyhow::Result<()>> = vec![];
        widgets::page_title(ui, "Settings", None);

        // Appearance
        settings_section(ui, "Appearance", |ui| {
            settings_row(ui, true, "Theme", None, |ui| {
                let mut pref = theme_from(env.cfg.theme.as_deref());
                if widgets::theme_switch(ui, &mut pref) {
                    ui.ctx().set_theme(pref);
                    let v = (pref != egui::ThemePreference::System).then(|| theme_name(pref).into());
                    save.push(config_edit::set_global(&file, "theme", v));
                }
            });
        });

        // Engine
        settings_section(ui, "Engine", |ui| {
            let mut running = !self.snapshot.as_ref().is_some_and(|s| s.paused);
            let paused_toggle = settings_row(ui, true, "Scheduling", Some("When off, schedules and connectors don't start runs. Run now still works."), |ui| {
                widgets::toggle(ui, &mut running).changed()
            });
            if paused_toggle {
                if let Some(e) = &self.engine {
                    let _ = e.set_paused(!running);
                }
                self.refresh();
            }
            let mut login_on = login::is_installed();
            if settings_row(ui, false, "Start at login", Some("Kiwi starts in the menu bar when you log in."), |ui| widgets::toggle(ui, &mut login_on).changed()) {
                let res = if login_on {
                    std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| {
                        login::install(&exe, &["--background".to_string()], &env.paths.logs_dir().join("kiwi.log"), false).map(|_| ())
                    })
                } else {
                    login::uninstall(false)
                };
                match res {
                    Ok(()) => self.toast(if login_on { "Kiwi will start at login" } else { "Kiwi won't start at login" }, false),
                    Err(e) => self.toast(format!("{e:#}"), true),
                }
            }
            let max_runs = &mut self.settings.max_runs;
            if settings_row(ui, false, "Parallel runs", Some("How many Claude sessions may run at the same time. Applies after a restart."), |ui| {
                ui.add(egui::DragValue::new(max_runs).range(1..=16)).changed()
            }) {
                save.push(config_edit::set_global(&file, "max_concurrent_runs", Some((*max_runs as i64).into())));
            }
        });

        // Notifications
        settings_section(ui, "Notifications", |ui| {
            let mut notify = env.cfg.notify;
            if settings_row(ui, true, "Run finished", Some("Get a notification when a run finishes. Useful for long-running automations."), |ui| {
                widgets::toggle(ui, &mut notify).changed()
            }) {
                save.push(config_edit::set_global(&file, "notify", Some(notify.into())));
            }
        });

        // Claude
        settings_section(ui, "Claude", |ui| {
            let s = &mut self.settings;
            let stored = secret::is_reference(&s.token);
            let mut token_action: Option<bool> = None; // Some(true) = save, Some(false) = remove
            settings_row(
                ui,
                true,
                "Login token",
                Some("Optional long-lived token from `claude setup-token`. Without it, runs use your Claude Code login."),
                |ui| {
                    if stored {
                        if ui.button("Remove").clicked() {
                            token_action = Some(false);
                        }
                        ui.label(RichText::new(format!("Stored: {}", s.token)).color(widgets::pal(ui).muted_fg));
                    } else {
                        if ui.add_enabled(!s.token.trim().is_empty(), egui::Button::new("Save")).clicked() {
                            token_action = Some(true);
                        }
                        ui.add(TextEdit::singleline(&mut s.token).password(true).hint_text("Not set").desired_width(220.0));
                    }
                },
            );
            match token_action {
                Some(true) => {
                    let mut token = s.token.trim().to_string();
                    let res = (|| -> anyhow::Result<()> {
                        if s.keychain && !secret::is_reference(&token) {
                            token = secret::store_keychain("kiwi-claude-token", &token)?;
                        }
                        config_edit::set_global(&file, "claude_token", Some(token.clone().into()))
                    })();
                    if res.is_ok() {
                        s.token = token;
                    }
                    save.push(res);
                }
                Some(false) => {
                    s.token.clear();
                    save.push(config_edit::set_global(&file, "claude_token", None));
                }
                None => {}
            }

            let domains = &mut self.settings.domains;
            settings_block(
                ui,
                false,
                "Network domains",
                Some("Domains Claude's commands may reach in every run, one per line. Connectors and projects add their own."),
                |ui| {
                    let r = widgets::lines_edit(ui, domains, "registry.npmjs.org", 4);
                    if r.lost_focus() && widgets::split_lines(domains) != env.cfg.isolation.allowed_domains {
                        save.push(config_edit::set_isolation_list(&file, "allowed_domains", &widgets::split_lines(domains)));
                    }
                },
            );
        });

        if let Some(e) = &self.settings.error {
            ui.add_space(12.0);
            ui.colored_label(ERR, e);
        }
        if !save.is_empty() {
            match save.into_iter().collect::<anyhow::Result<Vec<()>>>() {
                Ok(_) => {
                    self.settings.error = None;
                    self.refresh();
                }
                Err(e) => self.settings.error = Some(format!("{e:#}")),
            }
        }
    }
}
