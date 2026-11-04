use crate::paths::{expand, Paths};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// `~/.config/flow/flow.toml`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowConfig {
    /// Root folder for mirrors, worktrees, logs and state. The only folder
    /// Claude can touch.
    #[serde(default = "default_root")]
    pub root: String,
    #[serde(default = "default_concurrency")]
    pub max_concurrent_runs: usize,
    /// Show a desktop notification when a run finishes.
    #[serde(default = "yes")]
    pub notify: bool,
    /// Optional long-lived Claude token (`claude setup-token`), e.g.
    /// `keychain:flow-claude`. Passed as `CLAUDE_CODE_OAUTH_TOKEN`.
    #[serde(default)]
    pub claude_token: Option<String>,
    /// Path to the `claude` binary (default: found on PATH).
    #[serde(default)]
    pub claude_bin: Option<String>,
    /// Command used by `flow open` (default: `open` on macOS, `xdg-open` on Linux).
    #[serde(default)]
    pub open_command: Option<String>,
    /// Serve the web UI from flowd (on 127.0.0.1 only).
    #[serde(default = "yes")]
    pub ui: bool,
    #[serde(default = "default_ui_port")]
    pub ui_port: u16,
    #[serde(default)]
    pub isolation: IsolationConfig,
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectConfig>,
    /// Per-plugin configuration, passed to the plugin as `config`.
    #[serde(default)]
    pub plugins: BTreeMap<String, toml::Table>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    /// Git remote to mirror (e.g. `git@github.com:me/webshop.git`).
    #[serde(default)]
    pub remote: Option<String>,
    /// Or a local checkout to mirror from.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "default_base")]
    pub base: String,
    /// Shell script run in each fresh worktree (install dependencies, ...).
    #[serde(default)]
    pub setup: Option<String>,
    /// `owner/name` on GitHub; used for routing items to projects.
    #[serde(default)]
    pub repo: Option<String>,
    /// Extra network domains allowed for runs in this project.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

impl ProjectConfig {
    /// The URL or path the mirror clones from.
    pub fn source(&self) -> Result<String> {
        if let Some(r) = &self.remote {
            return Ok(r.clone());
        }
        if let Some(p) = &self.path {
            return Ok(expand(p).to_string_lossy().into_owned());
        }
        bail!("project needs either `remote` or `path`")
    }
}

/// Global isolation knobs; merged into every run's generated settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsolationConfig {
    /// Extra paths sandboxed commands may read (package caches, toolchains).
    #[serde(default = "default_allow_read")]
    pub allow_read: Vec<String>,
    /// Extra paths sandboxed commands may write.
    #[serde(default = "default_allow_write")]
    pub allow_write: Vec<String>,
    /// Network domains sandboxed commands may reach.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Paths that are always unreadable, on top of the defaults.
    #[serde(default)]
    pub deny_read: Vec<String>,
}

impl Default for IsolationConfig {
    fn default() -> Self {
        Self {
            allow_read: default_allow_read(),
            allow_write: default_allow_write(),
            allowed_domains: vec![],
            deny_read: vec![],
        }
    }
}

fn default_root() -> String {
    std::env::var("FLOW_ROOT").unwrap_or_else(|_| "~/.flow".into())
}
fn default_concurrency() -> usize {
    2
}
fn default_ui_port() -> u16 {
    std::env::var("FLOW_UI_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(7878)
}
fn default_base() -> String {
    "main".into()
}
fn yes() -> bool {
    true
}
fn default_allow_read() -> Vec<String> {
    [
        "~/.npm",
        "~/.cargo",
        "~/.rustup",
        "~/.pnpm-store",
        "~/Library/pnpm",
        "~/Library/Caches",
        "~/.cache",
        "~/.gitconfig",
        "~/.config/git",
    ]
    .map(String::from)
    .to_vec()
}
fn default_allow_write() -> Vec<String> {
    ["~/.npm", "~/.pnpm-store", "~/Library/pnpm", "~/Library/Caches", "~/.cache", "~/.cargo/registry"]
        .map(String::from)
        .to_vec()
}

pub const DEFAULT_CONFIG: &str = r#"# flow configuration — see PLAN.md
# root = "~/.flow"                        # the only folder Claude can touch
max_concurrent_runs = 2
notify = true
ui = true                                 # web UI at http://127.0.0.1:<ui_port>
ui_port = 7878
# claude_token = "keychain:flow-claude"   # from `claude setup-token`

[isolation]
# Network domains sandboxed commands may reach (plugins add their own).
allowed_domains = ["registry.npmjs.org", "crates.io", "static.crates.io", "index.crates.io"]

# [projects.webshop]
# remote = "git@github.com:me/webshop.git"   # or: path = "~/code/webshop"
# repo = "me/webshop"                        # used for routing GitHub items
# base = "main"
# setup = "pnpm install --frozen-lockfile"

# [plugins.github]
# token = "cmd:gh auth token"                # or keychain:flow-github

# [plugins.todoist]
# token = "keychain:flow-todoist"
"#;

impl FlowConfig {
    pub fn parse(text: &str) -> Result<Self> {
        let cfg: FlowConfig = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn load(config_dir: &std::path::Path) -> Result<Self> {
        let file = config_dir.join("flow.toml");
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {} (run `flow init` first)", file.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", file.display()))
    }

    pub fn validate(&self) -> Result<()> {
        for (name, p) in &self.projects {
            if !is_valid_name(name) {
                bail!("project name `{name}` may only contain letters, digits, `-` and `_`");
            }
            p.source().with_context(|| format!("project `{name}`"))?;
        }
        if self.max_concurrent_runs == 0 {
            bail!("max_concurrent_runs must be at least 1");
        }
        Ok(())
    }

    /// `FLOW_ROOT` wins over the config file (handy for tests and trials).
    pub fn root(&self) -> PathBuf {
        match std::env::var("FLOW_ROOT") {
            Ok(r) if !r.is_empty() => expand(&r),
            _ => expand(&self.root),
        }
    }

    pub fn paths(&self, config_dir: PathBuf) -> Paths {
        Paths::new(config_dir, self.root())
    }

    pub fn project(&self, name: &str) -> Result<&ProjectConfig> {
        self.projects.get(name).with_context(|| format!("unknown project `{name}`"))
    }

    /// Plugin config as JSON, with secret references resolved.
    pub fn plugin_config(&self, plugin: &str) -> Result<serde_json::Map<String, serde_json::Value>> {
        let table = self.plugins.get(plugin).cloned().unwrap_or_default();
        let mut map = match serde_json::to_value(table)? {
            serde_json::Value::Object(m) => m,
            _ => Default::default(),
        };
        crate::secret::resolve_map(&mut map)?;
        Ok(map)
    }
}

pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_config() {
        let cfg = FlowConfig::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(cfg.max_concurrent_runs, 2);
        assert!(cfg.projects.is_empty());
        assert!(cfg.isolation.allowed_domains.contains(&"crates.io".to_string()));
    }

    #[test]
    fn parses_projects() {
        let cfg = FlowConfig::parse(
            r#"
            [projects.webshop]
            remote = "git@github.com:me/webshop.git"
            repo = "me/webshop"
            setup = "pnpm i"
            [projects.api]
            path = "~/code/api"
            base = "develop"
            [plugins.github]
            token = "literal"
            "#,
        )
        .unwrap();
        assert_eq!(cfg.projects["webshop"].base, "main");
        assert_eq!(cfg.projects["api"].base, "develop");
        assert_eq!(cfg.plugin_config("github").unwrap()["token"], "literal");
    }

    #[test]
    fn rejects_bad_projects() {
        assert!(FlowConfig::parse("[projects.x]\nbase='main'").is_err());
        assert!(FlowConfig::parse("[projects.\"a b\"]\npath='/x'").is_err());
    }
}
