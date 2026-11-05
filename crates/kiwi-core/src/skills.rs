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

pub const BUNDLED: &[BundledSkill] = &[BundledSkill {
    name: "kiwi-pr",
    files: &[("SKILL.md", include_str!("../../../skills/kiwi-pr/SKILL.md"))],
}];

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
    let Some(b) = bundled(name) else { return Ok(false) };
    for (p, c) in b.files {
        let f = dest.join(p);
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, c).with_context(|| format!("writing {}", f.display()))?;
    }
    Ok(true)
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
