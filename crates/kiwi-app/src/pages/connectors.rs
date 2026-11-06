//! Connectors: list, settings form, test fetch, add, and MCP setup for building new ones.

use crate::app::{KiwiApp, Msg};
use crate::widgets::{self, card, chips, settings_block, settings_row, settings_section, ERR, OK, WARN};
use eframe::egui::{self, ComboBox, Grid, RichText, TextEdit, Ui};
use kiwi_core::connector::Connector;
use kiwi_core::{config_edit, mcp_setup, secret};
use std::collections::HashMap;
use std::path::Path;

#[derive(Default)]
pub struct ConnectorsState {
    pub selected: Option<String>,
    /// Edited values for the selected connector's settings.
    pub values: HashMap<String, String>,
    /// For secrets: store new values in the keychain.
    pub use_keychain: HashMap<String, bool>,
    loaded_for: Option<String>,
    pub ping: HashMap<String, Result<u32, String>>,
    pub test_source: String,
    pub test_query: String,
    pub test_result: Option<(String, Result<Vec<kiwi_connector_sdk::Item>, String>)>,
    pub error: Option<String>,
    /// The "Build a connector" popup is open.
    pub builder: bool,
}

impl ConnectorsState {
    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        self.loaded_for = None;
        self.test_result = None;
        self.error = None;
    }
}

fn copy_dir(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        let to = dest.join(&name);
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

impl KiwiApp {
    pub fn page_connectors(&mut self, ui: &mut Ui) {
        let Some(env) = self.env.clone() else { return };
        ui.horizontal(|ui| {
            ui.vertical(|ui| widgets::page_title(ui, "Connectors", Some("Where work comes from and where results go.")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.button("Add from folder…").clicked() {
                    if let Some(src) = rfd::FileDialog::new().set_title("Choose a connector folder").pick_folder() {
                        self.add_connector(&src, &env.paths.connectors_dir());
                    }
                }
                if widgets::primary_button(ui, "Build a connector").clicked() {
                    self.connectors.builder = true;
                }
            });
        });

        self.builder_modal(&ui.ctx().clone());
        let connectors = env.registry.connectors.clone();
        if self.connectors.selected.is_none() {
            if let Some(c) = connectors.first() {
                self.connectors.select(c.id());
            }
        }
        // Ping connectors once.
        for c in &connectors {
            if !self.connectors.ping.contains_key(c.id()) {
                self.connectors.ping.insert(c.id().to_string(), Err("checking…".into()));
                let c2 = c.clone();
                self.spawn(move || Msg::Ping(c2.id().to_string(), c2.ping().map_err(|e| format!("{e:#}"))));
            }
        }

        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            // List.
            ui.vertical(|ui| {
                ui.set_width(210.0);
                for c in &connectors {
                    let selected = self.connectors.selected.as_deref() == Some(c.id());
                    let ok = matches!(self.connectors.ping.get(c.id()), Some(Ok(_)));
                    let r = widgets::nav_item(ui, None, &format!("    {}", c.id()), "", selected);
                    let dot = egui::pos2(r.rect.left() + 13.0, r.rect.center().y);
                    ui.painter().circle_filled(dot, 4.0, if ok { OK } else { egui::Color32::GRAY });
                    if r.clicked() {
                        self.connectors.select(c.id());
                    }
                }
                for (dir, err) in &env.registry.errors {
                    ui.colored_label(ERR, RichText::new(format!("{}: {err}", dir.display())).small());
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                let Some(c) = self.connectors.selected.clone().and_then(|id| connectors.iter().find(|c| c.id() == id).cloned()) else {
                    ui.weak("No connectors installed.");
                    return;
                };
                self.connector_detail(ui, &env, &c);
            });
        });
    }

    fn builder_modal(&mut self, ctx: &egui::Context) {
        if !self.connectors.builder {
            return;
        }
        let kiwi = std::env::current_exe().map(|e| mcp_setup::kiwi_exe_near(&e)).unwrap_or_else(|_| "kiwi".into());
        let command = mcp_setup::shell_command(&kiwi, &self.config_dir);
        let mut close = false;
        let mut copied = false;
        let mut install = false;
        let resp = egui::Modal::new(egui::Id::unique("build-connector")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.label(RichText::new("Build a connector").size(20.0).family(widgets::medium()));
                ui.add_space(12.0);
                ui.label(
                    "Connectors are built with Claude Code through Kiwi's MCP server. Claude writes the connector, \
                     installs it here, fills in its settings and tests it. The same server lets Claude manage your \
                     automations, runs, projects and settings.",
                );
                ui.add_space(20.0);
                ui.label(RichText::new("Add the server to Claude Code once").family(widgets::medium()));
                ui.add_space(6.0);
                let mut shown = command.clone();
                ui.add(
                    TextEdit::multiline(&mut shown)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(12, 10))
                        .interactive(false),
                );
                ui.add_space(20.0);
                ui.label(RichText::new("Then ask Claude").family(widgets::medium()));
                ui.add_space(6.0);
                ui.weak("Restart Claude Code and ask, for example: \"Build a kiwi connector for Linear issues labelled claude\".");
                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if widgets::primary_button(ui, "Add to Claude Code").clicked() {
                        install = true;
                    }
                    if ui.button("Copy command").clicked() {
                        ui.ctx().copy_text(command.clone());
                        copied = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                });
            });
        });
        if install {
            let claude_bin = self.env.as_ref().and_then(|e| e.cfg.claude_bin.clone());
            let config_dir = self.config_dir.clone();
            self.spawn(move || {
                let r = kiwi_runner::claude::find_claude(claude_bin.as_deref()).and_then(|claude| mcp_setup::register(&claude, &kiwi, &config_dir));
                match r {
                    Ok(()) => Msg::Toast("Added Kiwi to Claude Code — restart Claude Code to use it".into(), false),
                    Err(e) => Msg::Toast(format!("{e:#}"), true),
                }
            });
            close = true;
        }
        if copied {
            self.toast("Command copied — run it in a terminal", false);
            close = true;
        }
        if close || resp.should_close() {
            self.connectors.builder = false;
        }
    }

    fn add_connector(&mut self, src: &Path, dir: &Path) {
        let res = (|| -> anyhow::Result<String> {
            let probe = Connector::load(src)?;
            let dest = dir.join(probe.id());
            anyhow::ensure!(!dest.exists(), "a connector named `{}` is already installed", probe.id());
            copy_dir(src, &dest)?;
            Connector::load(&dest)?;
            Ok(probe.id().to_string())
        })();
        match res {
            Ok(id) => {
                let dest = dir.join(&id);
                if dest.join("Cargo.toml").exists() {
                    self.toast(format!("Building {id}…"), false);
                    let id2 = id.clone();
                    self.spawn(move || {
                        let ok = std::process::Command::new("cargo").args(["build", "--release", "--quiet"]).current_dir(&dest).status();
                        match ok {
                            Ok(s) if s.success() => Msg::Toast(format!("Built {id2}"), false),
                            _ => Msg::Toast(format!("cargo build failed for {id2}"), true),
                        }
                    });
                } else {
                    self.toast(format!("Added {id}"), false);
                }
                self.refresh();
                self.connectors.select(&id);
                self.connectors.ping.remove(&id);
            }
            Err(e) => self.toast(format!("{e:#}"), true),
        }
    }

    fn connector_detail(&mut self, ui: &mut Ui, env: &kiwi_runner::Env, c: &Connector) {
        let m = &c.manifest;
        let id = c.id().to_string();
        let st = &mut self.connectors;
        if st.loaded_for.as_deref() != Some(&id) {
            st.values.clear();
            st.use_keychain.clear();
            let cfg = env.cfg.connectors.get(&id).cloned().unwrap_or_default();
            for s in &m.settings {
                let v = cfg.get(&s.key).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                st.values.insert(s.key.clone(), v);
                st.use_keychain.insert(s.key.clone(), s.kind == "secret" && cfg!(target_os = "macos"));
            }
            st.loaded_for = Some(id.clone());
            st.test_source = m.provides.sources.first().cloned().unwrap_or_default();
            st.test_query = "{\"limit\": 5}".into();
        }

        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&id).size(19.0).family(widgets::medium()));
                ui.weak(format!("v{}", m.version));
                match self.connectors.ping.get(&id) {
                    Some(Ok(_)) => {
                        widgets::pill(ui, "ready", OK);
                    }
                    Some(Err(e)) if e == "checking…" => {
                        widgets::pill(ui, "checking", WARN);
                    }
                    Some(Err(e)) => {
                        widgets::pill(ui, "not working", ERR).on_hover_text(e);
                    }
                    None => {}
                }
            });
            if let Some(d) = &m.description {
                ui.weak(d);
            }
            ui.add_space(6.0);
            Grid::new("caps").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                for (k, v) in [("Sources", &m.provides.sources), ("Actions", &m.provides.actions), ("Skills", &m.provides.skills), ("Network", &m.network.allowed_domains)] {
                    ui.label(RichText::new(k).weak());
                    chips(ui, v);
                    ui.end_row();
                }
                ui.label(RichText::new("Folder").weak());
                if ui
                    .add(egui::Label::new(RichText::new(c.dir.display().to_string()).color(widgets::pal(ui).muted_fg)).truncate().sense(egui::Sense::click()))
                    .on_hover_text("Open in Finder")
                    .clicked()
                {
                    let _ = crate::pages::open_path(&c.dir);
                }
                ui.end_row();
            });
            if let Some(Err(e)) = self.connectors.ping.get(&id).filter(|r| r.as_ref().is_err_and(|e| e != "checking…")) {
                ui.colored_label(ERR, RichText::new(e).small());
            }
        });

        let mut save = false;
        settings_section(ui, "Settings", |ui| {
            if m.settings.is_empty() {
                settings_row(ui, true, "No settings", Some("This connector doesn't need any configuration."), |_| {});
            } else {
                let st = &mut self.connectors;
                for (i, s) in m.settings.iter().enumerate() {
                    let label = s.label.clone().unwrap_or_else(|| s.key.clone());
                    let title = format!("{label}{}", if s.required { " *" } else { "" });
                    let value = st.values.entry(s.key.clone()).or_default();
                    let use_kc = st.use_keychain.entry(s.key.clone()).or_insert(s.kind == "secret" && cfg!(target_os = "macos"));
                    settings_row(ui, i == 0, &title, s.help.as_deref(), |ui| match s.kind.as_str() {
                        "bool" => {
                            let mut on = value == "true";
                            if widgets::toggle(ui, &mut on).changed() {
                                *value = on.to_string();
                            }
                        }
                        "secret" => {
                            let stored = value.starts_with("keychain:") || value.starts_with("cmd:") || value.starts_with("env:");
                            if stored {
                                if ui.button("Replace").clicked() {
                                    value.clear();
                                }
                                ui.label(RichText::new(format!("Stored: {}", value)).color(widgets::pal(ui).muted_fg));
                            } else {
                                ui.vertical(|ui| {
                                    ui.add(TextEdit::singleline(value).password(true).hint_text(s.placeholder.clone().unwrap_or_default()).desired_width(300.0));
                                    if cfg!(target_os = "macos") {
                                        ui.checkbox(use_kc, "Store in macOS Keychain");
                                    }
                                });
                            }
                        }
                        _ => {
                            ui.add(TextEdit::singleline(value).hint_text(s.placeholder.clone().unwrap_or_default()).desired_width(300.0));
                        }
                    });
                }
            }
        });
        if !m.settings.is_empty() {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, "Save settings").clicked() {
                    save = true;
                }
                if let Some(e) = &self.connectors.error {
                    ui.colored_label(ERR, e);
                }
            });
        }
        if save {
            let res = (|| -> anyhow::Result<()> {
                let file = env.paths.config_file();
                for s in &m.settings {
                    let mut v = self.connectors.values.get(&s.key).cloned().unwrap_or_default();
                    if s.required && v.trim().is_empty() {
                        anyhow::bail!("{} is required", s.label.clone().unwrap_or(s.key.clone()));
                    }
                    let is_ref = kiwi_core::secret::is_reference(&v);
                    if s.kind == "secret" && !v.is_empty() && !is_ref && *self.connectors.use_keychain.get(&s.key).unwrap_or(&false) {
                        v = secret::store_keychain(&format!("kiwi-{id}-{}", s.key), &v)?;
                        self.connectors.values.insert(s.key.clone(), v.clone());
                    }
                    config_edit::set_connector_setting(&file, &id, &s.key, Some(&v))?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => {
                    self.connectors.error = None;
                    self.connectors.ping.remove(&id);
                    self.toast(format!("Saved {id} settings"), false);
                    self.refresh();
                }
                Err(e) => self.connectors.error = Some(format!("{e:#}")),
            }
        }

        if !m.provides.sources.is_empty() {
            let mut run_test = false;
            let st = &mut self.connectors;
            settings_section(ui, "Try it", |ui| {
                settings_block(ui, true, "Fetch sample items", Some("Calls the connector with this query and shows what an automation would receive."), |ui| {
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("test_src").selected_text(&st.test_source).show_ui(ui, |ui| {
                            for s in &m.provides.sources {
                                ui.selectable_value(&mut st.test_source, s.clone(), s);
                            }
                        });
                        ui.add(TextEdit::singleline(&mut st.test_query).font(egui::TextStyle::Monospace).desired_width(240.0));
                        if ui.button("Fetch").clicked() {
                            run_test = true;
                        }
                    });
                });
                if let Some((tid, res)) = &st.test_result {
                    if tid == &id {
                        settings_block(ui, false, "Result", None, |ui| match res {
                            Ok(items) if items.is_empty() => {
                                ui.weak("No items.");
                            }
                            Ok(items) => {
                                for it in items.iter().take(20) {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&it.id).monospace().small());
                                        let title = it.str("title").unwrap_or("").to_string();
                                        match it.str("url") {
                                            Some(u) => ui.hyperlink_to(title, u),
                                            None => ui.label(title),
                                        };
                                    });
                                }
                            }
                            Err(e) => {
                                ui.colored_label(ERR, e);
                            }
                        });
                    }
                }
            });
            if run_test {
                let st = &self.connectors;
                match serde_json::from_str::<serde_json::Value>(&st.test_query) {
                    Ok(q) => {
                        let c2 = c.clone();
                        let source = st.test_source.clone();
                        let config = env.cfg.connector_config(&id);
                        let id2 = id.clone();
                        self.connectors.test_result = None;
                        self.spawn(move || {
                            let r = config.and_then(|cfg| c2.fetch(&source, &q, cfg)).map_err(|e| format!("{e:#}"));
                            Msg::TestFetch(id2, r)
                        });
                    }
                    Err(e) => self.toast(format!("Query is not valid JSON: {e}"), true),
                }
            }
        }
    }
}
