//! Kiwi — the desktop app. Runs the engine and shows automations, runs,
//! connectors, projects and settings. Closing the window keeps Kiwi running
//! in the menu bar.
//!
//!   kiwi-app [--background] [--config-dir DIR] [--page SPEC]
//!   kiwi-app --export-icon icon.png [SIZE]
//!
//! KIWI_APP_SCREENSHOT=<png> renders the page, saves a screenshot and quits
//! (used by the dev build to check pages).

mod app;
mod dashview;
mod engine;
mod events;
mod form;
mod icon;
mod pages;
mod signin;
mod widgets;

use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("KIWI_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,eframe=warn,egui_glow=warn")),
        )
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr)
        .init();

    let mut args = std::env::args().skip(1);
    let mut background = false;
    let mut config_dir = kiwi_core::Paths::config_dir_default();
    let mut page = std::env::var("KIWI_APP_PAGE").ok();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--background" => background = true,
            "--config-dir" => config_dir = kiwi_core::paths::expand(&args.next().unwrap_or_default()),
            "--page" => page = args.next(),
            "--export-icon" => {
                let path = args.next().unwrap_or_else(|| "icon.png".into());
                let size: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1024);
                std::fs::write(&path, icon::encode_png(&icon::app_icon(size), size, size))?;
                return Ok(());
            }
            "-V" | "--version" => {
                println!("kiwi-app {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-h" | "--help" => {
                println!("kiwi-app [--background] [--config-dir DIR] [--page SPEC]\n\nThe Kiwi desktop app. --background starts in the menu bar only.");
                return Ok(());
            }
            // macOS passes -psn_… when launched from Finder on old systems.
            other if other.starts_with("-psn") => {}
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    let screenshot = std::env::var("KIWI_APP_SCREENSHOT").ok().map(PathBuf::from);

    let icon_size = 256;
    let viewport = egui::ViewportBuilder::default()
        .with_title("Kiwi")
        .with_app_id("dev.kiwi.app")
        .with_inner_size([1180.0, 800.0])
        .with_min_inner_size([820.0, 520.0])
        .with_icon(Arc::new(egui::IconData { rgba: icon::app_icon(icon_size), width: icon_size, height: icon_size }))
        .with_visible(!background)
        // No title bar: content runs to the top edge and the traffic-light
        // buttons float over the sidebar (see `app::TITLEBAR_HEIGHT`).
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    let options = eframe::NativeOptions { viewport, persist_window: screenshot.is_none(), ..Default::default() };
    let opts = app::Options { config_dir, page, screenshot };
    eframe::run_native("Kiwi", options, Box::new(move |cc| Ok(Box::new(app::KiwiApp::new(cc, opts)))))
        .map_err(|e| anyhow::anyhow!("{e}"))
}
