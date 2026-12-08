//! Skills bundled with Kiwi (e.g. `kiwi-pr`). They load automatically: when
//! a run needs one, Kiwi copies it into the worktree. A folder with the same
//! name in `~/.config/kiwi/skills/` overrides the bundled version, and any
//! other folder there is available as `skill: <name>`.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub struct BundledSkill {
    pub name: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

pub const BUNDLED: &[BundledSkill] = &[
    BundledSkill { name: "kiwi-pr", files: &[("SKILL.md", include_str!("../../../skills/kiwi-pr/SKILL.md"))] },
    BundledSkill { name: "kiwi-dashboard", files: &[("SKILL.md", include_str!("../../../skills/kiwi-dashboard/SKILL.md"))] },
];

pub fn bundled(name: &str) -> Option<&'static BundledSkill> {
    BUNDLED.iter().find(|s| s.name == name)
}

/// Copy skill `name` into `dest` (e.g. `<worktree>/.claude/skills/<name>`):
/// your override from `skills_dir` if present, else the bundled one.
/// Returns false when no such skill exists.
pub fn materialize(name: &str, skills_dir: &Path, dest: &Path) -> Result<bool> {
    let own = skills_dir.join(name);
    if own.join("SKILL.md").exists() {
        copy_dir(&own, dest)?;
        return Ok(true);
    }
    write_bundled(name, dest)
}

/// Write the bundled skill `name` into `dest`. Returns false when there is none.
pub fn write_bundled(name: &str, dest: &Path) -> Result<bool> {
    let Some(b) = bundled(name) else { return Ok(false) };
    for (p, c) in b.files {
        let f = dest.join(p);
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, c).with_context(|| format!("writing {}", f.display()))?;
    }
    Ok(true)
}

/// A skill in the config skills folder or bundled with Kiwi.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SkillInfo {
    pub name: String,
    /// `own` (only in the skills folder), `bundled`, or `override` (yours
    /// replaces the bundled one).
    pub kind: &'static str,
    pub description: Option<String>,
    /// The folder, for skills in the skills folder.
    pub dir: Option<PathBuf>,
    pub files: Vec<String>,
}

/// Skills in `skills_dir` plus the bundled ones, sorted by name.
pub fn list(skills_dir: &Path) -> Vec<SkillInfo> {
    let mut out: Vec<SkillInfo> = vec![];
    if let Ok(entries) = std::fs::read_dir(skills_dir) {
        for e in entries.filter_map(|e| e.ok()) {
            let dir = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if !dir.join("SKILL.md").is_file() || name.starts_with('.') {
                continue;
            }
            let description = std::fs::read_to_string(dir.join("SKILL.md")).ok().and_then(|t| frontmatter(&t).ok()).and_then(|(_, d)| d);
            let mut files = vec![];
            list_files(&dir, &dir, &mut files);
            out.push(SkillInfo { kind: if bundled(&name).is_some() { "override" } else { "own" }, name, description, dir: Some(dir), files });
        }
    }
    for b in BUNDLED {
        if out.iter().any(|s| s.name == b.name) {
            continue;
        }
        let description = b.files.iter().find(|(p, _)| *p == "SKILL.md").and_then(|(_, t)| frontmatter(t).ok()).and_then(|(_, d)| d);
        out.push(SkillInfo { name: b.name.into(), kind: "bundled", description, dir: None, files: b.files.iter().map(|(p, _)| p.to_string()).collect() });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `name` and `description` from a SKILL.md's YAML frontmatter.
pub fn frontmatter(text: &str) -> Result<(Option<String>, Option<String>)> {
    let (yaml, _) = crate::automation::split_frontmatter(text).context("SKILL.md must start with a `---` frontmatter block (name, description)")?;
    let v: serde_yaml::Value = serde_yaml::from_str(yaml).context("SKILL.md frontmatter is not valid YAML")?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok((get("name"), get("description")))
}

/// Check a SKILL.md for skill `name`: frontmatter with a matching `name`
/// and a `description` (Claude picks skills by their description).
pub fn validate(name: &str, skill_md: &str) -> Result<()> {
    let (n, d) = frontmatter(skill_md)?;
    match n {
        Some(n) if n == name => {}
        Some(n) => anyhow::bail!("SKILL.md says name: {n}, but the skill is `{name}`"),
        None => anyhow::bail!("SKILL.md frontmatter needs `name: {name}`"),
    }
    anyhow::ensure!(d.is_some(), "SKILL.md frontmatter needs a `description` saying when to use the skill");
    Ok(())
}

/// Relative paths of the files under `dir`.
pub fn list_files(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        if name == "target" || name == ".git" || name == "node_modules" || name == ".DS_Store" {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            list_files(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().into_owned());
        }
    }
}

/// Files under a materialized skill that are executable: scripts Claude may run.
pub fn executables(dir: &Path) -> Vec<String> {
    let mut files = vec![];
    list_files(dir, dir, &mut files);
    files.retain(|f| is_executable(&dir.join(f)));
    files
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to: PathBuf = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_unless_overridden() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("skills");
        let dest = dir.path().join("wt/kiwi-pr");
        assert!(materialize("kiwi-pr", &skills, &dest).unwrap());
        assert!(std::fs::read_to_string(dest.join("SKILL.md")).unwrap().contains("name: kiwi-pr"));

        std::fs::create_dir_all(skills.join("kiwi-pr")).unwrap();
        std::fs::write(skills.join("kiwi-pr/SKILL.md"), "mine").unwrap();
        let dest2 = dir.path().join("wt2/kiwi-pr");
        materialize("kiwi-pr", &skills, &dest2).unwrap();
        assert_eq!(std::fs::read_to_string(dest2.join("SKILL.md")).unwrap(), "mine");

        assert!(!materialize("nope", &skills, &dir.path().join("x")).unwrap());
    }
}
