//! Registering kiwi's MCP server (`kiwi mcp`) with Claude Code.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Name of the server in Claude Code (`mcp__kiwi__…` tools).
pub const SERVER_NAME: &str = "kiwi";

/// The `kiwi` CLI next to `exe` (inside the app bundle, or next to the
/// app/CLI in `target/`), falling back to `kiwi` on PATH.
pub fn kiwi_exe_near(exe: &Path) -> PathBuf {
    if exe.file_name().is_some_and(|n| n == "kiwi") {
        return exe.to_path_buf();
    }
    match exe.parent().map(|d| d.join("kiwi")) {
        Some(p) if p.is_file() => p,
        _ => PathBuf::from("kiwi"),
    }
}

/// Arguments for `claude` that add the server for every project (user scope).
/// `--config-dir` is added unless it is `~/.config/kiwi`: Claude Code starts
/// the server without kiwi's environment (e.g. `KIWI_CONFIG_DIR`).
pub fn claude_add_args(kiwi_exe: &Path, config_dir: &Path) -> Vec<String> {
    let mut args: Vec<String> = ["mcp", "add", "--scope", "user", SERVER_NAME, "--"].map(String::from).to_vec();
    args.push(kiwi_exe.to_string_lossy().into_owned());
    if config_dir != crate::paths::home().join(".config/kiwi") {
        args.push("--config-dir".into());
        args.push(config_dir.to_string_lossy().into_owned());
    }
    args.push("mcp".into());
    args
}

/// The `claude mcp add …` command line, quoted for a shell.
pub fn shell_command(kiwi_exe: &Path, config_dir: &Path) -> String {
    std::iter::once("claude".to_string())
        .chain(claude_add_args(kiwi_exe, config_dir).iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Whether Claude Code has the server for every project (`~/.claude.json`);
/// `None` when that file can't be read.
pub fn is_registered() -> Option<bool> {
    let text = std::fs::read_to_string(crate::paths::home().join(".claude.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(v["mcpServers"].get(SERVER_NAME).is_some())
}

/// Add (or replace) the server in Claude Code's user config.
pub fn register(claude: &Path, kiwi_exe: &Path, config_dir: &Path) -> Result<()> {
    // `mcp add` refuses an existing name; replace it so the path stays current.
    let _ = Command::new(claude).args(["mcp", "remove", "--scope", "user", SERVER_NAME]).output();
    let out = Command::new(claude)
        .args(claude_add_args(kiwi_exe, config_dir))
        .output()
        .with_context(|| format!("running {}", claude.display()))?;
    if !out.status.success() {
        bail!("claude mcp add failed: {}{}", String::from_utf8_lossy(&out.stderr).trim(), String::from_utf8_lossy(&out.stdout).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line() {
        let cmd = shell_command(Path::new("/Applications/Kiwi.app/Contents/MacOS/kiwi"), Path::new("/tmp/my config"));
        assert_eq!(
            cmd,
            "claude mcp add --scope user kiwi -- /Applications/Kiwi.app/Contents/MacOS/kiwi --config-dir '/tmp/my config' mcp"
        );
        let default = shell_command(Path::new("kiwi"), &crate::paths::home().join(".config/kiwi"));
        assert_eq!(default, "claude mcp add --scope user kiwi -- kiwi mcp");
    }
}
