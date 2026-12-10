use std::path::{Path, PathBuf};

/// Expand a leading `~` to the home directory.
pub fn expand(p: &str) -> PathBuf {
    if p == "~" {
        return home();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return home().join(rest);
    }
    PathBuf::from(p)
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Where kiwi keeps its configuration and its data.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `~/.config/kiwi` (override with `KIWI_CONFIG_DIR`).
    pub config_dir: PathBuf,
    /// `~/.kiwi` (override with `root` in kiwi.toml or `KIWI_ROOT`).
    pub root: PathBuf,
}

impl Paths {
    pub fn config_dir_default() -> PathBuf {
        std::env::var("KIWI_CONFIG_DIR")
            .map(|p| expand(&p))
            .unwrap_or_else(|_| home().join(".config/kiwi"))
    }

    pub fn new(config_dir: PathBuf, root: PathBuf) -> Self {
        Self { config_dir, root }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("kiwi.toml")
    }
    pub fn automations_dir(&self) -> PathBuf {
        self.config_dir.join("automations")
    }
    pub fn connectors_dir(&self) -> PathBuf {
        self.config_dir.join("connectors")
    }
    pub fn skills_dir(&self) -> PathBuf {
        self.config_dir.join("skills")
    }
    /// Small programs automations use as `script.<name>` actions.
    pub fn scripts_dir(&self) -> PathBuf {
        self.config_dir.join("scripts")
    }
    /// The component library: `<name>.rhai` files dashboards can use.
    pub fn components_dir(&self) -> PathBuf {
        self.config_dir.join("components")
    }
    /// Lookup tables: `<name>.json`, edited in the app or through MCP.
    pub fn lookups_dir(&self) -> PathBuf {
        self.config_dir.join("lookups")
    }
    /// Snapshots per automation: `<automation>/<run-id>.json`.
    pub fn dashboards_dir(&self) -> PathBuf {
        self.root.join("dashboards")
    }
    pub fn repos_dir(&self) -> PathBuf {
        self.root.join("repos")
    }
    pub fn mirror(&self, project: &str) -> PathBuf {
        self.repos_dir().join(format!("{project}.git"))
    }
    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }
    pub fn worktree(&self, project: &str, run_id: &str) -> PathBuf {
        self.worktrees_dir().join(project).join(run_id)
    }
    /// The empty working folder of a project-less run.
    pub fn workdir(&self, run_id: &str) -> PathBuf {
        self.root.join("work").join(run_id)
    }
    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn log_file(&self, run_id: &str) -> PathBuf {
        self.logs_dir().join(format!("{run_id}.jsonl"))
    }
    /// Readable Markdown transcript of the Claude session.
    pub fn transcript_file(&self, run_id: &str) -> PathBuf {
        self.logs_dir().join(format!("{run_id}.md"))
    }
    pub fn stderr_file(&self, run_id: &str) -> PathBuf {
        self.logs_dir().join(format!("{run_id}.stderr"))
    }
    pub fn db_file(&self) -> PathBuf {
        self.root.join("kiwi.db")
    }
    /// The daemon socket. Unix socket paths are limited to ~104 bytes, so a
    /// long root falls back to a short, root-specific path in /tmp.
    pub fn socket(&self) -> PathBuf {
        let p = self.root.join("kiwi.sock");
        if p.as_os_str().len() < 100 {
            return p;
        }
        // FNV-1a of the root path keeps different roots apart.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in self.root.to_string_lossy().bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        PathBuf::from(format!("/tmp/kiwi-{h:016x}.sock"))
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [
            self.config_dir.clone(),
            self.automations_dir(),
            self.connectors_dir(),
            self.skills_dir(),
            self.scripts_dir(),
            self.components_dir(),
            self.lookups_dir(),
            self.root.clone(),
            self.dashboards_dir(),
            self.repos_dir(),
            self.worktrees_dir(),
            self.runs_dir(),
            self.logs_dir(),
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

/// Canonicalize if possible (resolves `/var` → `/private/var` on macOS),
/// otherwise return the path unchanged.
pub fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_tilde() {
        assert_eq!(expand("~/x"), home().join("x"));
        assert_eq!(expand("/abs"), PathBuf::from("/abs"));
    }
}
