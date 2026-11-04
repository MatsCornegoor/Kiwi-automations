//! Connectors: list, settings form, test fetch, add, and the authoring prompt.

use crate::app::{FlowApp, Msg};
use crate::widgets::{self, card, chips, field_label, section, ERR, OK, WARN};
use eframe::egui::{self, ComboBox, Grid, RichText, TextEdit, Ui};
use flow_core::connector::Connector;
use flow_core::{builtin, config_edit, secret};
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
    pub test_result: Option<(String, Result<Vec<flow_connector_sdk::Item>, String>)>,
    pub error: Option<String>,
    /// The "Build a connector" popup, when open.
    pub builder: Option<BuilderForm>,
}

#[derive(Default)]
pub struct BuilderForm {
    pub service: String,
    pub items: String,
    pub actions: String,
    pub language: String,
}

const LANGUAGES: [(&str, &str); 5] = [("", "Let Claude choose"), ("shell", "Shell"), ("Python", "Python"), ("Node", "Node"), ("Rust", "Rust (flow-connector-sdk)")];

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

impl FlowApp {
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
                    self.connectors.builder = Some(BuilderForm::default());
                }
            });
        });

        self.builder_modal(&ui.ctx().clone(), &env.paths.connectors_dir());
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
                    let r = ui
                        .with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            ui.add(egui::Button::selectable(selected, RichText::new(format!("    {}", c.id())).size(14.5)).min_size(egui::vec2(0.0, 32.0)))
                        })
                        .inner;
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

    fn builder_modal(&mut self, ctx: &egui::Context, connectors_dir: &Path) {
        let Some(mut b) = self.connectors.builder.take() else { return };
        let mut close = false;
        let mut copied = false;
        let mut add_folder = false;
        let resp = egui::Modal::new(egui::Id::unique("build-connector")).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.label(RichText::new("Build a connector").size(20.0).strong());
            ui.add_space(4.0);
            ui.label(
                "Flow comes with a special Claude base prompt for building connectors. It teaches Claude Code \
                 how connectors talk to Flow, how to write the connector.toml manifest (including the settings form \
                 you see on this page), how to handle errors, and how to test the result. You only describe what you need.",
            );
            ui.add_space(8.0);
            card(ui, |ui| {
                Grid::new("builder").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                    field_label(ui, "Service", None);
                    ui.add(TextEdit::singleline(&mut b.service).hint_text("Linear, Jira, Notion, a REST API, a folder…").desired_width(420.0));
                    ui.end_row();
                    field_label(ui, "Items to fetch", Some("What should start a run"));
                    ui.add(TextEdit::singleline(&mut b.items).hint_text("issues in team ENG with label claude").desired_width(420.0));
                    ui.end_row();
                    field_label(ui, "Actions", Some("Optional: what Flow can do after a run"));
                    ui.add(TextEdit::singleline(&mut b.actions).hint_text("comment on the issue, move it to In Review").desired_width(420.0));
                    ui.end_row();
                    field_label(ui, "Language", None);
                    let label = LANGUAGES.iter().find(|(v, _)| *v == b.language).map(|(_, l)| *l).unwrap_or("Let Claude choose");
                    ComboBox::from_id_salt("builder_lang").selected_text(label).show_ui(ui, |ui| {
                        for (v, l) in LANGUAGES {
                            ui.selectable_value(&mut b.language, v.to_string(), l);
                        }
                    });
                    ui.end_row();
                });
            });
            ui.add_space(8.0);
            ui.label(RichText::new("Then").strong());
            for (i, step) in [
                "Copy the prompt and paste it into Claude Code, started in an empty folder.",
                "Claude builds and tests the connector in that folder.",
                "Come back here and choose Add from folder… to install it, then fill in its settings.",
            ]
            .iter()
            .enumerate()
            {
                ui.label(format!("{}. {step}", i + 1));
            }
            let prompt = builtin::connector_prompt(&b.service, &b.items, &b.actions, &b.language);
            ui.add_space(6.0);
            egui::CollapsingHeader::new("Preview the prompt").id_salt("builder_preview").show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&prompt).monospace().size(11.5)).wrap());
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, "Copy prompt").clicked() {
                    ui.ctx().copy_text(prompt.clone());
                    copied = true;
                }
                if ui.button("Save as file…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_file_name("connector-prompt.md").save_file() {
                        let _ = std::fs::write(p, &prompt);
                    }
                }
                if ui.button("Add from folder…").clicked() {
                    add_folder = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        });
        if copied {
            self.toast("Prompt copied — paste it into Claude Code", false);
        }
        if add_folder {
            close = true;
            if let Some(src) = rfd::FileDialog::new().set_title("Choose the connector folder Claude built").pick_folder() {
                self.add_connector(&src, connectors_dir);
            }
        }
        if !close && !resp.should_close() {
            self.connectors.builder = Some(b);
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

    fn connector_detail(&mut self, ui: &mut Ui, env: &flow_runner::Env, c: &Connector) {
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
                ui.label(RichText::new(&id).size(19.0).strong());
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
                if ui.link(c.dir.display().to_string()).clicked() {
                    let _ = crate::pages::open_path(&c.dir);
                }
                ui.end_row();
            });
            if let Some(Err(e)) = self.connectors.ping.get(&id).filter(|r| r.as_ref().is_err_and(|e| e != "checking…")) {
                ui.colored_label(ERR, RichText::new(e).small());
            }
        });

        section(ui, "Settings");
        let mut save = false;
        card(ui, |ui| {
            if m.settings.is_empty() {
                ui.weak("This connector has no settings.");
                return;
            }
            let st = &mut self.connectors;
            Grid::new(("settings", &id)).num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                for s in &m.settings {
                    let label = s.label.clone().unwrap_or_else(|| s.key.clone());
                    field_label(ui, &format!("{label}{}", if s.required { " *" } else { "" }), s.help.as_deref());
                    let value = st.values.entry(s.key.clone()).or_default();
                    ui.vertical(|ui| {
                        match s.kind.as_str() {
                            "bool" => {
                                let mut on = value == "true";
                                if ui.checkbox(&mut on, "").changed() {
                                    *value = on.to_string();
                                }
                            }
                            "secret" => {
                                let stored = value.starts_with("keychain:") || value.starts_with("cmd:") || value.starts_with("env:");
                                if stored {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("Stored: {}", value)).monospace());
                                        if ui.small_button("Replace").clicked() {
                                            value.clear();
                                        }
                                    });
                                } else {
                                    ui.add(TextEdit::singleline(value).password(true).hint_text(s.placeholder.clone().unwrap_or_default()).desired_width(360.0));
                                    if cfg!(target_os = "macos") {
                                        let kc = st.use_keychain.entry(s.key.clone()).or_insert(true);
                                        ui.checkbox(kc, "Store in macOS Keychain (recommended)");
                                    }
                                }
                            }
                            _ => {
                                ui.add(TextEdit::singleline(value).hint_text(s.placeholder.clone().unwrap_or_default()).desired_width(360.0));
                            }
                        }
                        if let Some(h) = &s.help {
                            ui.label(RichText::new(h).small().weak());
                        }
                    });
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            if widgets::primary_button(ui, "Save settings").clicked() {
                save = true;
            }
            if let Some(e) = &st.error {
                ui.colored_label(ERR, e);
            }
        });
        if save {
            let res = (|| -> anyhow::Result<()> {
                let file = env.paths.config_file();
                for s in &m.settings {
                    let mut v = self.connectors.values.get(&s.key).cloned().unwrap_or_default();
                    if s.required && v.trim().is_empty() {
                        anyhow::bail!("{} is required", s.label.clone().unwrap_or(s.key.clone()));
                    }
                    let is_ref = flow_core::secret::is_reference(&v);
                    if s.kind == "secret" && !v.is_empty() && !is_ref && *self.connectors.use_keychain.get(&s.key).unwrap_or(&false) {
                        v = secret::store_keychain(&format!("flow-{id}-{}", s.key), &v)?;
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
            section(ui, "Try it");
            let mut run_test = false;
            card(ui, |ui| {
                let st = &mut self.connectors;
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("test_src").selected_text(&st.test_source).show_ui(ui, |ui| {
                        for s in &m.provides.sources {
                            ui.selectable_value(&mut st.test_source, s.clone(), s);
                        }
                    });
                    ui.add(TextEdit::singleline(&mut st.test_query).font(egui::TextStyle::Monospace).desired_width(360.0));
                    if ui.button("Fetch").clicked() {
                        run_test = true;
                    }
                });
                if let Some((tid, res)) = &st.test_result {
                    if tid == &id {
                        ui.add_space(4.0);
                        match res {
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
                        }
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

        if !m.provides.actions.is_empty() {
            section(ui, "Use in automations");
            card(ui, |ui| {
                ui.weak("Pick this connector's source under When, its skills under Claude, and its actions under After the run:");
                ui.horizontal_wrapped(|ui| {
                    for a in &m.provides.actions {
                        widgets::chip(ui, &format!("{id}.{a}"));
                    }
                });
            });
        }
    }
}
