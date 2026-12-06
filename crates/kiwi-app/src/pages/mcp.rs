//! MCP: connect Claude Code to Kiwi's MCP server, and what to ask it.

use crate::app::{KiwiApp, Msg, Page};
use crate::widgets::{self, settings_block, settings_row, settings_section, OK, WARN};
use eframe::egui::{self, RichText, TextEdit, Ui};
use kiwi_core::mcp_setup;
use std::time::{Duration, Instant};

/// What [`KiwiApp::claude_modal`] shows.
pub struct McpModal<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub intro: &'a str,
    /// What to ask Claude, without quotes.
    pub example: &'a str,
}

/// Prompts shown on the MCP page: (title, prompt).
const EXAMPLES: &[(&str, &str)] = &[
    ("New automation", "Make a kiwi automation that fixes GitHub issues labelled claude in my webshop repo and opens a draft pull request."),
    ("Fine-tune an automation", "Change my Kiwi automation “fix-issues”: label the issue in-progress when it starts, comment the pull request link when it's done, and retry twice if it fails."),
    ("New connector", "Build a kiwi connector for Linear issues labelled claude, and comment on the issue when the run is done."),
    ("A custom step", "Write a Kiwi script that posts the pull request link to our #dev Slack channel, and add it to my fix-issues automation."),
    ("A skill", "Write a Kiwi skill with our code style and testing rules, and use it in all my automations."),
    ("Find out what went wrong", "Why did my last Kiwi run fail? Fix the automation so it doesn't happen again."),
];

impl KiwiApp {
    fn kiwi_exe() -> std::path::PathBuf {
        std::env::current_exe().map(|e| mcp_setup::kiwi_exe_near(&e)).unwrap_or_else(|_| "kiwi".into())
    }

    /// Whether Claude Code has Kiwi's server; re-read every few seconds.
    fn mcp_registered(&mut self) -> Option<bool> {
        match self.mcp_registered {
            Some((at, v)) if at.elapsed() < Duration::from_secs(5) => v,
            _ => {
                let v = mcp_setup::is_registered();
                self.mcp_registered = Some((Instant::now(), v));
                v
            }
        }
    }

    /// Add Kiwi's server to Claude Code in the background.
    fn install_mcp(&mut self) {
        let kiwi = Self::kiwi_exe();
        let claude_bin = self.env.as_ref().and_then(|e| e.cfg.claude_bin.clone());
        let config_dir = self.config_dir.clone();
        self.mcp_registered = None;
        self.spawn(move || {
            let r = kiwi_runner::claude::find_claude(claude_bin.as_deref()).and_then(|claude| mcp_setup::register(&claude, &kiwi, &config_dir));
            match r {
                Ok(()) => Msg::Toast("Added Kiwi to Claude Code — restart Claude Code to use it".into(), false),
                Err(e) => Msg::Toast(format!("{e:#}"), true),
            }
        });
    }

    pub fn page_mcp(&mut self, ui: &mut Ui) {
        widgets::page_title(ui, "MCP", Some("Claude Code sets up and changes Kiwi for you through Kiwi's MCP server."));
        let command = mcp_setup::shell_command(&Self::kiwi_exe(), &self.config_dir);
        let registered = self.mcp_registered();
        let mut install = false;
        settings_section(ui, "Connect Claude Code", |ui| {
            settings_row(ui, true, "Status", Some("Whether Claude Code has Kiwi's tools in every project."), |ui| match registered {
                Some(true) => widgets::pill(ui, "Connected", OK),
                Some(false) => widgets::pill(ui, "Not connected", WARN),
                None => widgets::pill(ui, "Unknown", WARN),
            });
            let label = if registered == Some(true) { "Reconnect" } else { "Add to Claude Code" };
            settings_row(ui, false, "Add to Claude Code", Some("Restart Claude Code afterwards."), |ui| {
                let r = if registered == Some(true) { ui.button(label) } else { widgets::primary_button(ui, label) };
                if r.clicked() {
                    install = true;
                }
            });
            settings_block(ui, false, "Or run this in a terminal", None, |ui| {
                let mut shown = command.clone();
                ui.add(
                    TextEdit::multiline(&mut shown)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(12, 10))
                        .interactive(false),
                );
                ui.add_space(8.0);
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(command.clone());
                    self.toast("Command copied — run it in a terminal", false);
                }
            });
        });
        if install {
            self.install_mcp();
        }
        settings_section(ui, "What you can ask", |ui| {
            for (i, (title, prompt)) in EXAMPLES.iter().enumerate() {
                settings_block(ui, i == 0, title, None, |ui| widgets::example_prompt(ui, prompt));
            }
        });
    }

    /// A dialog with an example to ask Claude Code. Returns whether it is
    /// still open.
    pub fn claude_modal(&mut self, ctx: &egui::Context, m: &McpModal) -> bool {
        let mut open = true;
        let mut to_mcp = false;
        let resp = egui::Modal::new(egui::Id::unique(m.id)).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.label(RichText::new(m.title).size(20.0).family(widgets::medium()));
                ui.add_space(12.0);
                ui.label(m.intro);
                ui.add_space(16.0);
                widgets::example_prompt(ui, m.example);
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.weak("Claude Code not connected yet?");
                    if ui.link("Open MCP").clicked() {
                        to_mcp = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            open = false;
                        }
                    });
                });
            });
        });
        if to_mcp {
            self.page = Page::Mcp;
            open = false;
        }
        if resp.should_close() {
            open = false;
        }
        open
    }
}
