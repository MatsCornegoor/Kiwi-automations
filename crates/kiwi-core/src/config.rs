use crate::paths::{expand, Paths};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// `~/.config/kiwi/kiwi.toml`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KiwiConfig {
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
    /// `keychain:kiwi-claude`. Passed as `CLAUDE_CODE_OAUTH_TOKEN`.
    #[serde(default)]
    pub claude_token: Option<String>,
    /// App theme: `system` (default), `light` or `dark`.
    #[serde(default)]
    pub theme: Option<String>,
    /// Path to the `claude` binary (default: found on PATH).
    #[serde(default)]
    pub claude_bin: Option<String>,
    /// Command used by `kiwi open` (default: `open` on macOS, `xdg-open` on Linux).
    #[serde(default)]
    pub open_command: Option<String>,
    #[serde(default)]
    pub isolation: IsolationConfig,
    /// Branches kiwi never pushes to and Claude can't write to. Each
    /// project's base branch is always protected too. A trailing `*` matches
    /// a prefix (`release/*`).
    #[serde(default = "default_protected_branches")]
    pub protected_branches: Vec<String>,
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectConfig>,
    /// Per-connector configuration, passed to the connector as `config`.
    #[serde(default)]
    pub connectors: BTreeMap<String, toml::Table>,
    /// Dashboard tone colors that replace Kiwi's own: tone → `#rrggbb`, or
    /// `#light/#dark` for a color per theme. Snapshots keep using tone
    /// names, so changing these recolors every dashboard.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dashboard_tones: BTreeMap<String, String>,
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

fn default_protected_branches() -> Vec<String> {
    vec!["main".into(), "master".into()]
}

fn default_root() -> String {
    std::env::var("KIWI_ROOT").unwrap_or_else(|_| "~/.kiwi".into())
}
fn default_concurrency() -> usize {
    2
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

pub const DEFAULT_CONFIG: &str = r#"# kiwi configuration — see PLAN.md
# root = "~/.kiwi"                        # the only folder Claude can touch
max_concurrent_runs = 2
notify = true
# Branches kiwi never pushes to; each project's base branch is always protected.
protected_branches = ["main", "master"]
# claude_token = "keychain:kiwi-claude"   # from `claude setup-token`

[isolation]
# Network domains sandboxed commands may reach (connectors add their own).
allowed_domains = ["registry.npmjs.org", "crates.io", "static.crates.io", "index.crates.io"]

# [projects.webshop]
# remote = "git@github.com:me/webshop.git"   # or: path = "~/code/webshop"
# repo = "me/webshop"                        # used for routing GitHub items
# base = "main"
# setup = "pnpm install --frozen-lockfile"

# [connectors.github]
# token = "cmd:gh auth token"                # or keychain:kiwi-github

# [connectors.todoist]
# token = "keychain:kiwi-todoist"
"#;

impl KiwiConfig {
    pub fn parse(text: &str) -> Result<Self> {
        let cfg: KiwiConfig = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn load(config_dir: &std::path::Path) -> Result<Self> {
        let file = config_dir.join("kiwi.toml");
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {} (run `kiwi init` first)", file.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", file.display()))
    }

    pub fn validate(&self) -> Result<()> {
        for (name, p) in &self.projects {
            if !is_valid_name(name) {
                bail!("project name `{name}` may only contain letters, digits, `-` and `_`");
            }
            if name == crate::automation::NO_PROJECT {
                bail!("`{name}` can't be a project name: `projects: none` means an automation without a project");
            }
            p.source().with_context(|| format!("project `{name}`"))?;
        }
        if self.max_concurrent_runs == 0 {
            bail!("max_concurrent_runs must be at least 1");
        }
        Ok(())
    }

    /// `KIWI_ROOT` wins over the config file (handy for tests and trials).
    pub fn root(&self) -> PathBuf {
        match std::env::var("KIWI_ROOT") {
            Ok(r) if !r.is_empty() => expand(&r),
            _ => expand(&self.root),
        }
    }

    pub fn paths(&self, config_dir: PathBuf) -> Paths {
        Paths::new(config_dir, self.root())
    }

    /// Whether `branch` may never be pushed to in `project`.
    pub fn is_protected(&self, project: &ProjectConfig, branch: &str) -> bool {
        let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        branch == project.base
            || self.protected_branches.iter().any(|p| match p.strip_suffix('*') {
                Some(prefix) => branch.starts_with(prefix),
                None => p == branch,
            })
    }

    pub fn project(&self, name: &str) -> Result<&ProjectConfig> {
        self.projects.get(name).with_context(|| format!("unknown project `{name}`"))
    }

    /// Connector config as JSON, with secret references resolved.
    pub fn connector_config(&self, connector: &str) -> Result<serde_json::Map<String, serde_json::Value>> {
        let table = self.connectors.get(connector).cloned().unwrap_or_default();
        let mut map = match serde_json::to_value(table)? {
            serde_json::Value::Object(m) => m,
            _ => Default::default(),
        };
        crate::secret::resolve_map(&mut map)?;
        Ok(map)
    }
}

/// Create the default `kiwi.toml` and install the built-in connectors when
/// there is no config yet, so a first start never needs a setup step. An
/// existing config is never touched. Returns whether it was created.
pub fn ensure_default(config_dir: &std::path::Path) -> Result<bool> {
    let file = config_dir.join("kiwi.toml");
    if file.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(config_dir).with_context(|| format!("creating {}", config_dir.display()))?;
    std::fs::write(&file, DEFAULT_CONFIG).with_context(|| format!("writing {}", file.display()))?;
    // Connectors live in the config folder; the data root is created when
    // the config is loaded.
    for b in crate::builtin::BUILTINS {
        crate::builtin::install(b, &config_dir.join("connectors"), false)?;
    }
    tracing::info!(config = %file.display(), "created the default configuration");
    Ok(true)
}

pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_config() {
        let cfg = KiwiConfig::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(cfg.max_concurrent_runs, 2);
        assert!(cfg.projects.is_empty());
        assert!(cfg.isolation.allowed_domains.contains(&"crates.io".to_string()));
    }

    #[test]
    fn parses_projects() {
        let cfg = KiwiConfig::parse(
            r#"
            [projects.webshop]
            remote = "git@github.com:me/webshop.git"
            repo = "me/webshop"
            setup = "pnpm i"
            [projects.api]
            path = "~/code/api"
            base = "develop"
            [connectors.github]
            token = "literal"
            "#,
        )
        .unwrap();
        assert_eq!(cfg.projects["webshop"].base, "main");
        assert_eq!(cfg.projects["api"].base, "develop");
        assert_eq!(cfg.connector_config("github").unwrap()["token"], "literal");
    }

    #[test]
    fn creates_the_default_config_once() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        assert!(ensure_default(&cfg).unwrap());
        assert!(KiwiConfig::load(&cfg).is_ok());
        assert!(cfg.join("connectors/github/connector.toml").exists());
        std::fs::write(cfg.join("kiwi.toml"), "max_concurrent_runs = 5\n").unwrap();
        assert!(!ensure_default(&cfg).unwrap());
        assert_eq!(KiwiConfig::load(&cfg).unwrap().max_concurrent_runs, 5);
    }

    #[test]
    fn protected_branches() {
        let cfg = KiwiConfig::parse("protected_branches = [\"main\", \"release/*\"]\n[projects.web]\npath = \"/x\"\nbase = \"develop\"\n").unwrap();
        let web = &cfg.projects["web"];
        for b in ["main", "refs/heads/main", "develop", "release/1.2"] {
            assert!(cfg.is_protected(web, b), "{b}");
        }
        for b in ["kiwi/fix/123", "feature/main", "releases"] {
            assert!(!cfg.is_protected(web, b), "{b}");
        }
        // Defaults when the key is missing.
        assert_eq!(KiwiConfig::parse("").unwrap().protected_branches, ["main", "master"]);
    }

    #[test]
    fn rejects_bad_projects() {
        assert!(KiwiConfig::parse("[projects.x]\nbase='main'").is_err());
        assert!(KiwiConfig::parse("[projects.\"a b\"]\npath='/x'").is_err());
    }
}
