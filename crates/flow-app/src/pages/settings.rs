//! Settings: engine, start at login, limits, Claude, network, tools.

use crate::app::{FlowApp, Msg};
use crate::widgets::{self, card, field_label, section, ERR, OK};
use eframe::egui::{self, Grid, RichText, TextEdit, Ui};
use flow_core::{builtin, config_edit, secret, FlowConfig};
use flow_engine::login;
use std::path::Path;

#[derive(Default)]
pub struct SettingsState {
    loaded: bool,
    max_runs: usize,
    notify: bool,
    token: String,
    keychain: bool,
    domains: String,
    pub doctor: Option<String>,
    error: Option<String>,
}

/// Write a default flow.toml and the built-in connectors (like `flow init`).
pub fn init_config(config_dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let file = config_dir.join("flow.toml");
    if !file.exists() {
        std::fs::write(&file, flow_core::config::DEFAULT_CONFIG)?;
    }
    let cfg = FlowConfig::load(config_dir)?;
    let paths = cfg.paths(config_dir.to_path_buf());
    paths.ensure()?;
    for b in builtin::BUILTINS {
        builtin::install(b, &paths.connectors_dir(), false)?;
    }
    Ok(())
}

fn sibling(name: &str) -> Option<std::path::PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join(name);
    p.is_file().then_some(p)
}

impl FlowApp {
    pub fn page_settings(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        if !self.settings.loaded {
            let s = &mut self.settings;
            s.max_runs = env.cfg.max_concurrent_runs;
            s.notify = env.cfg.notify;
            s.token = env.cfg.claude_token.clone().unwrap_or_default();
            s.keychain = cfg!(target_os = "macos");
            s.domains = env.cfg.isolation.allowed_domains.join("\n");
            s.loaded = true;
        }
        widgets::page_title(ui, "Settings", None);

        section(ui, "Engine");
        card(ui, |ui| {
            Grid::new("engine").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Scheduling", Some("Paused: schedules and polls don't fire; Run now still works"));
                let mut running = !self.snapshot.as_ref().is_some_and(|s| s.paused);
                ui.horizontal(|ui| {
                    if widgets::toggle(ui, &mut running).changed() {
                        if let Some(e) = &self.engine {
                            let _ = e.set_paused(!running);
                        }
                        self.refresh();
                    }
                    ui.label(if running { "Running" } else { "Paused" });
                });
                ui.end_row();
                field_label(ui, "Start at login", Some("Flow starts in the menu bar when you log in"));
                let mut on = login::is_installed();
                if widgets::toggle(ui, &mut on).changed() {
                    let res = if on {
                        std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| {
                            login::install(&exe, &["--background".to_string()], &env.paths.logs_dir().join("flow.log"), false).map(|_| ())
                        })
                    } else {
                        login::uninstall(false)
                    };
                    match res {
                        Ok(()) => self.toast(if on { "Flow will start at login" } else { "Flow won't start at login" }, false),
                        Err(e) => self.toast(format!("{e:#}"), true),
                    }
                }
                ui.end_row();
                field_label(ui, "Parallel runs", Some("How many Claude sessions may run at the same time (applies after restart)"));
                ui.add(egui::DragValue::new(&mut self.settings.max_runs).range(1..=16));
                ui.end_row();
                field_label(ui, "Notifications", None);
                ui.checkbox(&mut self.settings.notify, "Notify when a run finishes");
                ui.end_row();
            });
        });

        section(ui, "Claude");
        card(ui, |ui| {
            Grid::new("claude_settings").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Login token", Some("Optional long-lived token from `claude setup-token`. Without it, runs use your normal Claude Code login."));
                ui.vertical(|ui| {
                    let s = &mut self.settings;
                    if secret::is_reference(&s.token) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Stored: {}", s.token)).monospace());
                            if ui.small_button("Remove").clicked() {
                                s.token.clear();
                            }
                        });
                    } else {
                        ui.add(TextEdit::singleline(&mut s.token).password(true).hint_text("not set — uses your Claude Code login").desired_width(360.0));
                        if cfg!(target_os = "macos") {
                            ui.checkbox(&mut s.keychain, "Store in macOS Keychain");
                        }
                    }
                });
                ui.end_row();
                field_label(ui, "Network domains", Some("Domains Claude's commands may reach in every run (one per line). Connectors and projects add their own."));
                widgets::lines_edit(ui, &mut self.settings.domains, "registry.npmjs.org", 4);
                ui.end_row();
            });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::primary_button(ui, "Save settings").clicked() {
                let file = env.paths.config_file();
                let s = &mut self.settings;
                let res = (|| -> anyhow::Result<()> {
                    config_edit::set_global(&file, "max_concurrent_runs", Some((s.max_runs as i64).into()))?;
                    config_edit::set_global(&file, "notify", Some(s.notify.into()))?;
                    let mut token = s.token.trim().to_string();
                    if !token.is_empty() && !secret::is_reference(&token) && s.keychain {
                        token = secret::store_keychain("flow-claude-token", &token)?;
                        s.token = token.clone();
                    }
                    config_edit::set_global(&file, "claude_token", (!token.is_empty()).then(|| token.into()))?;
                    config_edit::set_isolation_list(&file, "allowed_domains", &widgets::split_lines(&s.domains))?;
                    Ok(())
                })();
                match res {
                    Ok(()) => {
                        self.settings.error = None;
                        self.toast("Saved settings", false);
                        self.refresh();
                    }
                    Err(e) => self.settings.error = Some(format!("{e:#}")),
                }
            }
            if let Some(e) = &self.settings.error {
                ui.colored_label(ERR, e);
            }
        });

        section(ui, "Tools");
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Check setup").on_hover_text("Runs `flow doctor`").clicked() {
                    match sibling("flow").or_else(|| flow_core::connector::which("flow")) {
                        Some(flow) => {
                            let dir = self.config_dir.clone();
                            self.settings.doctor = Some("Checking…".into());
                            self.spawn(move || {
                                let out = std::process::Command::new(flow).arg("--config-dir").arg(dir).arg("doctor").output();
                                Msg::Doctor(match out {
                                    Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
                                    Err(e) => format!("could not run flow doctor: {e}"),
                                })
                            });
                        }
                        None => self.toast("The `flow` command line tool was not found next to the app", true),
                    }
                }
                if ui.button("Install `flow` command").on_hover_text("Links the bundled CLI into ~/.local/bin").clicked() {
                    match sibling("flow") {
                        Some(src) => {
                            let dest_dir = flow_core::paths::home().join(".local/bin");
                            let dest = dest_dir.join("flow");
                            let r = std::fs::create_dir_all(&dest_dir).and_then(|_| {
                                let _ = std::fs::remove_file(&dest);
                                std::os::unix::fs::symlink(&src, &dest)
                            });
                            match r {
                                Ok(()) => self.toast(format!("Linked {} (make sure ~/.local/bin is on your PATH)", dest.display()), false),
                                Err(e) => self.toast(format!("{e}"), true),
                            }
                        }
                        None => self.toast("No bundled `flow` binary next to the app", true),
                    }
                }
                if ui.button("Open config folder").clicked() {
                    let _ = crate::pages::open_path(&env.paths.config_dir);
                }
                if ui.button("Open skills folder").on_hover_text("Your own skills, and overrides of Flow's bundled ones (e.g. a customised flow-pr)").clicked() {
                    let _ = std::fs::create_dir_all(env.paths.skills_dir());
                    let _ = crate::pages::open_path(&env.paths.skills_dir());
                }
                if ui.button("Open data folder").clicked() {
                    let _ = crate::pages::open_path(&env.paths.root);
                }
            });
            if let Some(out) = &self.settings.doctor {
                ui.add_space(6.0);
                let ok = out.contains("all good");
                widgets::pill(ui, if ok { "all checks passed" } else { "see output" }, if ok { OK } else { ERR });
                ui.add(egui::Label::new(RichText::new(out).monospace().size(12.0)).wrap());
            }
            ui.add_space(6.0);
            ui.weak(format!("Config: {}", env.paths.config_file().display()));
            ui.weak(format!("Data: {}", env.paths.root.display()));
            ui.weak(format!("Flow {}", env!("CARGO_PKG_VERSION")));
        });
    }
}
