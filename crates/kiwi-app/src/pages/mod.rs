pub mod automations;
pub mod connectors;
pub mod dashboards;
pub mod mcp;
pub mod projects;
pub mod runs;
pub mod settings;

use std::path::Path;

/// Open a file or folder with the default app (Finder, editor, ...).
pub fn open_path(path: &Path) -> anyhow::Result<()> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let status = std::process::Command::new(opener).arg(path).status()?;
    anyhow::ensure!(status.success(), "{opener} exited with {status}");
    Ok(())
}
