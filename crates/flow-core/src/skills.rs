//! Skills bundled with flow (e.g. `flow-pr`). They are installed into
//! `~/.config/flow/skills/<name>/` and copied into a run's worktree when an
//! automation needs them. Optionally also into `~/.claude/skills/` so you can
//! use them in interactive Claude Code sessions.

use crate::paths::home;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub struct BundledSkill {
    pub name: &'static str,
    pub description: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

pub const BUNDLED: &[BundledSkill] = &[BundledSkill {
    name: "flow-pr",
    description: "Writes the pull request title and description at the end of a run; flow then pushes and opens the PR.",
    files: &[("SKILL.md", include_str!("../../../skills/flow-pr/SKILL.md"))],
}];

pub fn bundled(name: &str) -> Option<&'static BundledSkill> {
    BUNDLED.iter().find(|s| s.name == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    Installed,
    /// Installed, but differs from the bundled version.
    Modified,
}

/// Where Claude Code's own user skills live.
pub fn claude_skills_dir() -> PathBuf {
    home().join(".claude/skills")
}

pub fn status(skill: &BundledSkill, dir: &Path) -> Status {
    let base = dir.join(skill.name);
    if !base.join("SKILL.md").exists() {
        return Status::NotInstalled;
    }
    let same = skill.files.iter().all(|(p, c)| std::fs::read_to_string(base.join(p)).map(|t| t == *c).unwrap_or(false));
    if same {
        Status::Installed
    } else {
        Status::Modified
    }
}

/// Install (or update) a bundled skill into `dir`.
pub fn install(skill: &BundledSkill, dir: &Path) -> Result<PathBuf> {
    let base = dir.join(skill.name);
    for (p, c) in skill.files {
        let f = base.join(p);
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, c).with_context(|| format!("writing {}", f.display()))?;
    }
    Ok(base)
}

pub fn remove(name: &str, dir: &Path) -> Result<()> {
    if !crate::config::is_valid_name(name) {
        bail!("invalid skill name");
    }
    let base = dir.join(name);
    if base.exists() {
        std::fs::remove_dir_all(&base)?;
    }
    Ok(())
}

/// A skill folder installed in flow's skills directory.
#[derive(Debug, Clone)]
pub struct Installed {
    pub name: String,
    pub dir: PathBuf,
    pub description: Option<String>,
}

/// Every skill in `dir` (bundled or your own).
pub fn list(dir: &Path) -> Vec<Installed> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let p = e.path();
        let md = p.join("SKILL.md");
        if !md.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&md).unwrap_or_default();
        let description = crate::automation::split_frontmatter(&text)
            .ok()
            .and_then(|(y, _)| serde_yaml::from_str::<serde_yaml::Value>(y).ok())
            .and_then(|v| v.get("description").and_then(|d| d.as_str()).map(String::from));
        out.push(Installed { name: e.file_name().to_string_lossy().into_owned(), dir: p, description });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_status_remove() {
        let dir = tempfile::tempdir().unwrap();
        let s = bundled("flow-pr").unwrap();
        assert_eq!(status(s, dir.path()), Status::NotInstalled);
        install(s, dir.path()).unwrap();
        assert_eq!(status(s, dir.path()), Status::Installed);
        std::fs::write(dir.path().join("flow-pr/SKILL.md"), "---\nname: flow-pr\ndescription: mine\n---\nx").unwrap();
        assert_eq!(status(s, dir.path()), Status::Modified);
        let l = list(dir.path());
        assert_eq!(l[0].description.as_deref(), Some("mine"));
        remove("flow-pr", dir.path()).unwrap();
        assert_eq!(status(s, dir.path()), Status::NotInstalled);
    }
}
