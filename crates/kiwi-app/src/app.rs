//! The app shell: navigation, data refresh, toasts, menu bar icon, window
//! lifecycle. Pages live in `pages/`.

use crate::engine::EngineHandle;
use crate::events::Timeline;
use crate::form::AutomationForm;
use crate::pages::{connectors::ConnectorsState, dashboards::DashboardsState, projects::ProjectForm, settings::SettingsState};
use crate::widgets::{self, ERR, WARN};
use eframe::egui::{self, RichText};
use kiwi_core::automation::{self, Automation};
use kiwi_core::db::{Run, RunFilter, RunStatus};
use kiwi_engine::Snapshot;
use kiwi_runner::Env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Automations,
    /// Editing an automation (`None` = new).
    Automation(Option<String>),
    Runs,
    Run(String),
    Dashboards,
    Dashboard(String),
    Connectors,
    Projects,
    Mcp,
    Settings,
}

/// Height of the area where the hidden title bar was. The window buttons
/// sit in it, and dragging it moves the window.
pub const TITLEBAR_HEIGHT: f32 = 28.0;

/// Results from worker threads.
pub enum Msg {
    Toast(String, bool),
    Triggered { automation: String, runs: Vec<String> },
    Ping(String, Result<u32, String>),
    TestFetch(String, Result<Vec<kiwi_connector_sdk::Item>, String>),
    /// Values of a connector's item field: (connector, field, result).
    Choices(String, String, Result<Vec<kiwi_connector_sdk::Choice>, String>),
    SignInStatus(Result<kiwi_runner::signin::Status, String>),
    SignInDone(Result<kiwi_runner::signin::Status, String>),
    Tray(TrayMsg),
}

pub enum TrayMsg {
    Open,
    TogglePause,
    Quit,
}

#[derive(Default, Clone)]
pub struct RunsFilter {
    pub automation: String,
    pub status: Option<RunStatus>,
    pub project: String,
}

pub struct RunView {
    pub id: String,
    pub run: Option<Run>,
    pub timeline: Timeline,
    pub tab: usize,
}

pub struct KiwiApp {
    /// The sidebar logo, rendered once.
    logo: Option<egui::TextureHandle>,
    /// Item field values fetched from connectors for route mappings, keyed
    /// by (connector, field). `None` while loading.
    pub choices: std::collections::HashMap<(String, String), Option<Result<Vec<kiwi_connector_sdk::Choice>, String>>>,
    pub config_dir: PathBuf,
    pub env: Option<Env>,
    pub env_error: Option<String>,
    pub engine: Option<EngineHandle>,
    pub engine_error: Option<String>,
    pub snapshot: Option<Snapshot>,

    pub page: Page,
    pub automations: Vec<Automation>,
    pub automation_errors: Vec<(PathBuf, String)>,
    pub runs: Vec<Run>,
    pub runs_filter: RunsFilter,
    last_refresh: Option<Instant>,

    pub form: Option<(Option<PathBuf>, AutomationForm)>,
    /// The dashboard the automation editor was opened from: back returns there.
    pub form_from: Option<String>,
    /// The "New automation" dialog is open.
    pub automation_builder: bool,
    /// Whether Claude Code has Kiwi's MCP server, and when that was checked.
    pub mcp_registered: Option<(Instant, Option<bool>)>,
    pub run_view: Option<RunView>,
    pub connectors: ConnectorsState,
    pub project_form: Option<ProjectForm>,
    pub settings: SettingsState,
    pub dashboards: DashboardsState,
    pub sign_in: crate::signin::SignInState,

    toasts: Vec<(String, bool, Instant)>,
    pub tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub ctx: egui::Context,

    _tray: Option<TrayIcon>,
    tray_pause: Option<CheckMenuItem>,
    quitting: Arc<AtomicBool>,
    screenshot: Option<(PathBuf, u32)>,
    /// Scroll the page to the bottom (screenshot specs ending in `#bottom`).
    scroll_bottom: bool,
    /// Scroll to this offset once (screenshot specs ending in `#scroll=<px>`).
    scroll_to: Option<f32>,
}

pub struct Options {
    pub config_dir: PathBuf,
    pub page: Option<String>,
    pub screenshot: Option<PathBuf>,
}

impl KiwiApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        widgets::apply_theme(&cc.egui_ctx);
        // KIWI_APP_THEME (screenshots) wins over the saved theme.
        let saved = kiwi_core::KiwiConfig::load(&opts.config_dir).ok().and_then(|c| c.theme);
        let theme = std::env::var("KIWI_APP_THEME").ok().or(saved);
        cc.egui_ctx.set_theme(crate::pages::settings::theme_from(theme.as_deref()));
        let (tx, rx) = channel();
        let ctx = cc.egui_ctx.clone();

        // Engine.
        let (env, env_error) = match Env::load(opts.config_dir.clone()) {
            Ok(e) => (Some(e), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        let (engine, engine_error) = match &env {
            Some(env) => match EngineHandle::start(opts.config_dir.clone(), env.paths.socket()) {
                Ok(h) => (Some(h), None),
                Err(e) => (None, Some(format!("{e:#}"))),
            },
            None => (None, None),
        };

        // Menu bar icon. Events are forwarded to our channel and wake the
        // app, so they work while the window is hidden.
        let (tray, tray_pause) = build_tray(&tx, &ctx);

        let mut app = KiwiApp {
            logo: None,
            choices: Default::default(),
            config_dir: opts.config_dir,
            env,
            env_error,
            engine,
            engine_error,
            snapshot: None,
            page: Page::Automations,
            automations: vec![],
            automation_errors: vec![],
            runs: vec![],
            runs_filter: RunsFilter::default(),
            last_refresh: None,
            form: None,
            form_from: None,
            automation_builder: false,
            mcp_registered: None,
            run_view: None,
            connectors: ConnectorsState::default(),
            project_form: None,
            settings: SettingsState::default(),
            dashboards: DashboardsState::default(),
            sign_in: Default::default(),
            toasts: vec![],
            tx,
            rx,
            ctx,
            _tray: tray,
            tray_pause,
            quitting: Arc::new(AtomicBool::new(false)),
            screenshot: opts.screenshot.map(|p| (p, 0)),
            scroll_bottom: false,
            scroll_to: None,
        };
        app.refresh();
        if let Some(p) = opts.page {
            app.open_page_spec(&p);
        }
        app
    }

    /// `automations`, `automation:<name>`, `new`, `runs`, `run:<id>`, `run:latest`,
    /// `connectors`, `connector:<id>`, `projects`, `settings`.
    fn open_page_spec(&mut self, spec: &str) {
        let spec = match spec.strip_suffix("#bottom") {
            Some(s) => {
                self.scroll_bottom = true;
                s
            }
            None => spec,
        };
        let spec = match spec.split_once("#scroll=") {
            Some((s, px)) => {
                self.scroll_to = px.parse().ok();
                s
            }
            None => spec,
        };
        let spec = match spec.split_once("#open=") {
            Some((s, picker)) => {
                self.ctx.data_mut(|d| d.insert_temp(egui::Id::unique("kiwi-open-picker"), picker.to_string()));
                s
            }
            None => spec,
        };
        let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
        match kind {
            "automation" => self.edit_automation(Some(arg.to_string())),
            "new" => self.edit_automation(None),
            "runs" => self.page = Page::Runs,
            "run" => {
                let id = if arg == "latest" { self.runs.first().map(|r| r.id.clone()).unwrap_or_default() } else { arg.to_string() };
                self.open_run(&id);
            }
            "dashboards" => self.page = Page::Dashboards,
            "dashboard" => self.open_dashboard(arg),
            "connectors" => self.page = Page::Connectors,
            "connector" => {
                self.page = Page::Connectors;
                self.connectors.select(arg);
            }
            "build-connector" => {
                self.page = Page::Connectors;
                self.connectors.builder = true;
            }
            "projects" => self.page = Page::Projects,
            "project" => {
                self.page = Page::Projects;
                self.edit_project(Some(arg.to_string()));
            }
            "settings" => self.page = Page::Settings,
            "mcp" => self.page = Page::Mcp,
            _ => self.page = Page::Automations,
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>, bad: bool) {
        self.toasts.push((msg.into(), bad, Instant::now()));
    }

    /// Reload config, automations, runs and engine state.
    pub fn refresh(&mut self) {
        self.last_refresh = Some(Instant::now());
        match Env::load(self.config_dir.clone()) {
            Ok(env) => {
                self.env_error = None;
                let (all, errors) = automation::load_all(&env.paths.automations_dir());
                self.automations = all;
                self.automation_errors = errors.into_iter().map(|(p, e)| (p, format!("{e:#}"))).collect();
                crate::dashview::set_tone_overrides(&env.cfg.dashboard_tones);
                if let Ok(db) = env.db() {
                    let f = &self.runs_filter;
                    self.runs = db
                        .list_runs(&RunFilter {
                            automation: (!f.automation.is_empty()).then(|| f.automation.clone()),
                            project: (!f.project.is_empty()).then(|| f.project.clone()),
                            status: f.status,
                            limit: Some(200),
                        })
                        .unwrap_or_default();
                }
                // The config was broken at startup and has been fixed: start
                // the engine now.
                if self.engine.is_none() && self.engine_error.is_none() {
                    match EngineHandle::start(self.config_dir.clone(), env.paths.socket()) {
                        Ok(h) => self.engine = Some(h),
                        Err(e) => self.engine_error = Some(format!("{e:#}")),
                    }
                }
                self.env = Some(env);
            }
            Err(e) => self.env_error = Some(format!("{e:#}")),
        }
        if let Some(engine) = &self.engine {
            self.snapshot = engine.snapshot();
        }
        if let (Some(pause), Some(s)) = (&self.tray_pause, &self.snapshot) {
            pause.set_checked(s.paused);
        }
        self.refresh_sign_in();
    }

    pub fn edit_automation(&mut self, name: Option<String>) {
        match &name {
            Some(n) => match self.automations.iter().find(|a| &a.name == n) {
                Some(a) => self.form = Some((Some(a.path.clone()), AutomationForm::from_automation(a))),
                None => {
                    self.toast(format!("No automation named {n}"), true);
                    return;
                }
            },
            None => self.form = Some((None, AutomationForm::new_default())),
        }
        self.form_from = None;
        self.page = Page::Automation(name);
    }

    /// Edit a dashboard's automation; the editor's back link returns to the dashboard.
    pub fn edit_dashboard_automation(&mut self, name: &str) {
        self.edit_automation(Some(name.to_string()));
        if matches!(self.page, Page::Automation(_)) {
            self.form_from = Some(name.to_string());
        }
    }

    pub fn open_run(&mut self, id: &str) {
        self.run_view = Some(RunView { id: id.to_string(), run: None, timeline: Timeline::default(), tab: 0 });
        self.page = Page::Run(id.to_string());
    }

    pub fn trigger(&mut self, automation: &str, all: bool) {
        let Some(engine) = self.engine.clone() else {
            self.toast("The engine is not running", true);
            return;
        };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let name = automation.to_string();
        std::thread::spawn(move || {
            let msg = match engine.trigger(&name, all) {
                Ok(runs) => Msg::Triggered { automation: name, runs },
                Err(e) => Msg::Toast(format!("{e:#}"), true),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
        self.toast(format!("Starting {automation}…"), false);
    }

    pub fn rerun(&mut self, id: &str) {
        let Some(engine) = self.engine.clone() else { return };
        match engine.rerun(id) {
            Ok(runs) => {
                if let Some(r) = runs.first() {
                    self.refresh();
                    self.open_run(r);
                }
            }
            Err(e) => self.toast(format!("{e:#}"), true),
        }
    }

    /// Spawn work off the UI thread; `f` returns the message to deliver.
    pub fn spawn(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }

    fn handle_msgs(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Toast(m, bad) => self.toast(m, bad),
                Msg::Triggered { automation, runs } => {
                    self.refresh();
                    match runs.len() {
                        0 => self.toast(format!("{automation}: nothing new to run"), false),
                        1 => {
                            self.toast(format!("{automation}: run started"), false);
                            self.open_run(&runs[0]);
                        }
                        n => {
                            self.toast(format!("{automation}: {n} runs started"), false);
                            self.runs_filter.automation = automation;
                            self.page = Page::Runs;
                        }
                    }
                }
                Msg::Ping(id, r) => {
                    self.connectors.ping.insert(id, r);
                }
                Msg::TestFetch(id, r) => self.connectors.test_result = Some((id, r)),
                Msg::Choices(c, f, r) => {
                    self.choices.insert((c, f), Some(r));
                }
                Msg::SignInStatus(r) => self.on_sign_in_status(r),
                Msg::SignInDone(r) => self.on_sign_in_done(r),
                Msg::Tray(t) => match t {
                    TrayMsg::Open => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    TrayMsg::TogglePause => {
                        let paused = self.snapshot.as_ref().is_some_and(|s| s.paused);
                        if let Some(e) = &self.engine {
                            let _ = e.set_paused(!paused);
                        }
                        self.refresh();
                    }
                    TrayMsg::Quit => self.quit(ctx),
                },
            }
        }
    }

    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting.store(true, Ordering::Relaxed);
        self.cancel_sign_in();
        // Drop the engine (removes the socket) before closing.
        self.engine = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        // Room for the window buttons, which float over the sidebar.
        ui.add_space(TITLEBAR_HEIGHT);
        ui.horizontal(|ui| {
            let p = widgets::pal(ui);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            let logo = self.logo.get_or_insert_with(|| {
                let size = 64;
                let img = egui::ColorImage::from_rgba_unmultiplied([size, size], &crate::icon::logo(size as u32));
                ui.ctx().load_texture("kiwi-logo", img, egui::TextureOptions::LINEAR)
            });
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(logo.id(), rect.expand(3.0), uv, p.fg);
            ui.label(RichText::new("Kiwi").size(16.0).family(widgets::semibold()));
            if std::env::var("KIWI_DEV").is_ok() {
                widgets::pill(ui, "DEV", WARN);
            }
        });
        ui.add_space(12.0);
        use widgets::Icon;
        let active_runs = self.snapshot.as_ref().map(|s| s.active.len()).unwrap_or(0);
        let dashboards = self.dashboard_list();
        let pinned: Vec<(String, String)> = dashboards.iter().filter(|d| d.pinned).map(|d| (d.automation.clone(), d.title.clone())).collect();
        let items: [(Icon, &str, Page, String); 7] = [
            (Icon::Zap, "Automations", Page::Automations, format!("{}", self.automations.len())),
            (Icon::Play, "Runs", Page::Runs, if active_runs > 0 { format!("{active_runs} active") } else { String::new() }),
            (Icon::Chart, "Dashboards", Page::Dashboards, if dashboards.is_empty() { String::new() } else { dashboards.len().to_string() }),
            (Icon::Plug, "Connectors", Page::Connectors, String::new()),
            (Icon::Folder, "Projects", Page::Projects, self.env.as_ref().map(|e| e.cfg.projects.len().to_string()).unwrap_or_default()),
            (Icon::Terminal, "MCP", Page::Mcp, String::new()),
            (Icon::Gear, "Settings", Page::Settings, String::new()),
        ];
        for (icon, label, page, badge) in items {
            let on_pinned = matches!(&self.page, Page::Dashboard(d) if pinned.iter().any(|(a, _)| a == d));
            let selected = match (&self.page, &page) {
                (Page::Automation(_), Page::Automations) | (Page::Run(_), Page::Runs) => true,
                (Page::Dashboard(_), Page::Dashboards) => !on_pinned,
                (a, b) => a == b,
            };
            let is_dashboards = page == Page::Dashboards;
            if widgets::nav_item(ui, Some(icon), label, &badge, selected).clicked() {
                self.page = page;
                self.refresh();
            }
            // Pinned dashboards get their own entry under Dashboards.
            if is_dashboards {
                for (name, title) in &pinned {
                    let sel = matches!(&self.page, Page::Dashboard(d) if d == name);
                    if widgets::nav_sub_item(ui, title, sel).clicked() {
                        self.open_dashboard(name);
                    }
                }
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(10.0);
            match (&self.engine, &self.snapshot) {
                (Some(e), Some(s)) => {
                    if !e.is_local() {
                        ui.weak("connected to a running engine");
                    }
                    if s.paused {
                        widgets::pill(ui, "scheduling paused", WARN);
                    }
                }
                _ => {
                    if let Some(err) = &self.engine_error {
                        ui.label(RichText::new(err).small().color(ERR));
                    }
                    widgets::pill(ui, "engine stopped", ERR);
                }
            }
        });
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|(_, bad, t)| t.elapsed() < Duration::from_secs(if *bad { 7 } else { 3 }));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("kiwi-toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let p = widgets::pal(ui);
                for (msg, bad, _) in &self.toasts {
                    egui::Frame::popup(ui.style())
                        .fill(p.card)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(360.0);
                            ui.label(RichText::new(msg).family(widgets::medium()).color(if *bad { p.destructive } else { p.fg }));
                        });
                }
            });
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn build_tray(tx: &Sender<Msg>, ctx: &egui::Context) -> (Option<TrayIcon>, Option<CheckMenuItem>) {
    let open = MenuItem::new("Open Kiwi", true, None);
    let pause = CheckMenuItem::new("Pause scheduling", true, false, None);
    let quit = MenuItem::new("Quit Kiwi", true, None);
    let menu = Menu::new();
    if menu.append_items(&[&open, &pause, &PredefinedMenuItem::separator(), &quit]).is_err() {
        return (None, None);
    }
    let ids = (open.id().clone(), pause.id().clone(), quit.id().clone());
    {
        let tx = tx.clone();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let msg = if e.id == ids.0 {
                TrayMsg::Open
            } else if e.id == ids.1 {
                TrayMsg::TogglePause
            } else if e.id == ids.2 {
                TrayMsg::Quit
            } else {
                return;
            };
            let _ = tx.send(Msg::Tray(msg));
            ctx.request_repaint();
        }));
    }
    {
        let ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |_e: TrayIconEvent| ctx.request_repaint()));
    }
    let size = 36;
    let icon = match tray_icon::Icon::from_rgba(crate::icon::tray_icon(size), size, size) {
        Ok(i) => i,
        Err(_) => return (None, None),
    };
    match TrayIconBuilder::new().with_menu(Box::new(menu)).with_icon_templated(icon).with_tooltip("Kiwi").build() {
        Ok(t) => (Some(t), Some(pause)),
        Err(e) => {
            tracing::warn!("menu bar icon unavailable: {e}");
            (None, None)
        }
    }
}

impl eframe::App for KiwiApp {
    /// Don't restore scroll positions and open sections between launches.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    /// Runs even while the window is hidden (menu bar mode).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_msgs(ctx);
        // Closing the window hides it; the engine keeps running in the menu bar.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        let interval = if matches!(self.page, Page::Run(_)) { 700 } else { 1500 };
        if self.last_refresh.is_none_or(|t| t.elapsed() > Duration::from_millis(interval)) {
            self.refresh();
        }
        ctx.request_repaint_after(Duration::from_millis(interval));

        // Test hook: KIWI_APP_SCREENSHOT=<png> renders a few frames, saves, quits.
        if let Some((path, frames)) = &mut self.screenshot {
            // Wait for the sign-in check, so its banner is in the picture.
            if !self.sign_in.checking {
                *frames += 1;
            }
            if *frames == 25 {
                let path = path.clone();
                let quitting = self.quitting.clone();
                let ctx2 = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let png = crate::icon::encode_png(&rgba, img.size[0] as u32, img.size[1] as u32);
                    if let Err(e) = std::fs::write(&path, png) {
                        eprintln!("screenshot failed: {e}");
                    }
                    quitting.store(true, Ordering::Relaxed);
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                    // Test hook only: don't leave an engine behind.
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        std::process::exit(0);
                    });
                })));
            }
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = widgets::pal(ui);
        egui::Panel::left("nav")
            .exact_size(220.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| self.nav(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 32, right: 0, top: 36, bottom: 10 }))
            .show(ui, |ui| {
                if let Some(err) = self.env_error.clone() {
                    ui.set_max_width(ui.available_width() - 32.0);
                    widgets::page_title(ui, "Configuration problem", None);
                    widgets::card(ui, |ui| {
                        ui.colored_label(ERR, err);
                    });
                    ui.add_space(8.0);
                    ui.weak(format!(
                        "Fix {} and Kiwi picks it up automatically.",
                        self.config_dir.join("kiwi.toml").display()
                    ));
                    return;
                }
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if let Some(px) = self.scroll_to {
                    area = area.vertical_scroll_offset(px);
                }
                area.show(ui, |ui| {
                    // The page's right padding lives inside the scroll area, so
                    // the scroll bar sits at the window edge.
                    egui::Frame::new().inner_margin(egui::Margin { right: 32, ..Default::default() }).show(ui, |ui| {
                        self.sign_in_banner(ui);
                        match self.page.clone() {
                            Page::Automations => self.page_automations(ui),
                            Page::Automation(_) => self.page_automation_form(ui),
                            Page::Runs => self.page_runs(ui),
                            Page::Run(_) => self.page_run(ui),
                            Page::Dashboards => self.page_dashboards(ui),
                            Page::Dashboard(name) => self.page_dashboard(ui, &name),
                            Page::Connectors => self.page_connectors(ui),
                            Page::Projects => self.page_projects(ui),
                            Page::Mcp => self.page_mcp(ui),
                            Page::Settings => self.page_settings(ui),
                        }
                        ui.add_space(30.0);
                        if self.scroll_bottom {
                            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                        }
                    });
                });
            });
        self.toasts(&ctx);
        // The top strip stands in for the hidden title bar: drag to move the
        // window, double-click to zoom. Added last so it wins in that strip.
        let strip = egui::Rect::from_min_size(ctx.content_rect().min, egui::vec2(ctx.content_rect().width(), TITLEBAR_HEIGHT));
        let r = ui.interact(strip, egui::Id::unique("titlebar-drag"), egui::Sense::click_and_drag());
        if r.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        } else if r.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }
}
