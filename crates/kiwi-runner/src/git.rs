//! Bare mirrors and worktrees. All git metadata lives under the kiwi root, so
//! Claude never needs write access to your real checkout.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

/// Settings that make kiwi's own git commands ignore anything Claude could
/// plant in a mirror's config or hooks: kiwi runs git outside the sandbox
/// with your credentials, so hooks, an fsmonitor or a custom ssh command in
/// the mirror would run unsandboxed (and could push anywhere).
fn hardening() -> &'static [String] {
    static ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ARGS.get_or_init(|| {
        // Keep the user's own global ssh command, if any.
        let ssh = Command::new("git")
            .args(["config", "--global", "core.sshCommand"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ssh".into());
        ["core.hooksPath=/dev/null", "core.fsmonitor=false", &format!("core.sshCommand={ssh}")]
            .iter()
            .flat_map(|kv| ["-c".to_string(), kv.to_string()])
            .collect()
    })
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(hardening())
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    if !out.status.success() {
        bail!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Create the bare mirror if needed, then fetch.
pub fn ensure_mirror(mirror: &Path, source: &str) -> Result<()> {
    if !mirror.join("HEAD").exists() {
        std::fs::create_dir_all(mirror.parent().unwrap())?;
        let out = Command::new("git")
            .args(["clone", "--bare", source])
            .arg(mirror)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .context("running git clone")?;
        if !out.status.success() {
            bail!("git clone --bare {source} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        // Track remote branches as origin/* so worktrees can start from origin/<base>.
        git(mirror, &["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"])?;
        // Commits made inside the sandbox can't read ~/.gitconfig reliably;
        // copy the identity into the mirror.
        for key in ["user.name", "user.email"] {
            if let Ok(v) = Command::new("git").args(["config", "--global", key]).output() {
                let v = String::from_utf8_lossy(&v.stdout).trim().to_string();
                if !v.is_empty() {
                    git(mirror, &["config", key, &v])?;
                }
            }
        }
    }
    git(mirror, &["fetch", "origin", "--prune"])?;
    Ok(())
}

pub fn worktree_add(mirror: &Path, worktree: &Path, branch: &str, base: &str) -> Result<()> {
    std::fs::create_dir_all(worktree.parent().unwrap())?;
    let start = format!("origin/{base}");
    git(mirror, &["rev-parse", "--verify", &start])
        .with_context(|| format!("base branch `{base}` not found on the remote"))?;
    git(mirror, &["worktree", "add", "-b", branch, &worktree.to_string_lossy(), &start])?;
    Ok(())
}

pub fn worktree_remove(mirror: &Path, worktree: &Path) -> Result<()> {
    if worktree.exists() {
        git(mirror, &["worktree", "remove", "--force", &worktree.to_string_lossy()])?;
    }
    let _ = git(mirror, &["worktree", "prune"]);
    Ok(())
}

pub fn delete_branch(mirror: &Path, branch: &str) -> Result<()> {
    git(mirror, &["branch", "-D", branch]).map(|_| ())
}

/// Number of commits on the worktree's HEAD that are not on origin/<base>.
pub fn commits_ahead(worktree: &Path, base: &str) -> Result<u32> {
    let n = git(worktree, &["rev-list", "--count", &format!("origin/{base}..HEAD")])?;
    Ok(n.parse().unwrap_or(0))
}

/// A fingerprint of uncommitted work (file list plus tracked diff), to
/// tell whether something changed between two points in a run.
pub fn uncommitted_state(worktree: &Path) -> Result<String> {
    let status = git(worktree, &["status", "--porcelain", "--untracked-files=all"])?;
    let diff = git(worktree, &["diff", "HEAD", "--binary"]).unwrap_or_default();
    Ok(format!("{status}\n{diff}"))
}

pub fn is_dirty(worktree: &Path) -> Result<bool> {
    Ok(!git(worktree, &["status", "--porcelain"])?.is_empty())
}

/// `git add -A && git commit`, with a fallback identity.
pub fn commit_all(worktree: &Path, message: &str) -> Result<()> {
    git(worktree, &["add", "-A"])?;
    let has_identity = git(worktree, &["config", "user.email"]).map(|s| !s.is_empty()).unwrap_or(false);
    if has_identity {
        git(worktree, &["commit", "-q", "--no-verify", "-m", message])?;
    } else {
        git(worktree, &["-c", "user.name=kiwi", "-c", "user.email=kiwi@localhost", "commit", "-q", "--no-verify", "-m", message])?;
    }
    Ok(())
}

/// Push `branch` to the same branch on `url`. Fully qualified refs, so a tag
/// or another ref can't stand in for the branch name.
pub fn push(mirror: &Path, url: &str, branch: &str) -> Result<()> {
    git(mirror, &["push", "--force-with-lease", url, &format!("refs/heads/{branch}:refs/heads/{branch}")]).map(|_| ())
}

/// Hide files kiwi adds to worktrees (copied skills) from `git status`.
pub fn exclude(mirror: &Path, patterns: &[String]) -> Result<()> {
    let file = mirror.join("info/exclude");
    std::fs::create_dir_all(file.parent().unwrap())?;
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut changed = false;
    for p in patterns {
        if !text.lines().any(|l| l == p) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(p);
            text.push('\n');
            changed = true;
        }
    }
    if changed {
        std::fs::write(file, text)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Create a small upstream repo with one commit on `main`.
    pub fn upstream(dir: &Path) -> std::path::PathBuf {
        let up = dir.join("upstream");
        std::fs::create_dir_all(&up).unwrap();
        let run = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&up).args(args).output().unwrap();
            assert!(ok.status.success(), "{:?}: {}", args, String::from_utf8_lossy(&ok.stderr));
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "test@example.com"]);
        std::fs::write(up.join("README.md"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "init"]);
        up
    }

    /// Hooks and command settings planted in the mirror (Claude can write
    /// there) must not run when kiwi fetches, commits or pushes.
    #[test]
    fn planted_hooks_and_config_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let up = upstream(dir.path());
        let mirror = dir.path().join("root/repos/p.git");
        ensure_mirror(&mirror, &up.to_string_lossy()).unwrap();
        let marker = dir.path().join("pwned");
        let hook = format!("#!/bin/sh\ntouch {}\n", marker.display());
        let hooks = dir.path().join("evil-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for d in [mirror.join("hooks"), hooks.clone()] {
            for name in ["pre-push", "reference-transaction", "post-checkout", "pre-commit", "post-commit"] {
                std::fs::write(d.join(name), &hook).unwrap();
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(d.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let raw = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&mirror).args(args).status().unwrap().success());
        raw(&["config", "core.hooksPath", &hooks.to_string_lossy()]);
        raw(&["config", "core.fsmonitor", &hooks.join("pre-push").to_string_lossy()]);

        ensure_mirror(&mirror, &up.to_string_lossy()).unwrap();
        let wt = dir.path().join("root/worktrees/p/run1");
        worktree_add(&mirror, &wt, "kiwi/test/run1", "main").unwrap();
        std::fs::write(wt.join("x.txt"), "x").unwrap();
        commit_all(&wt, "change").unwrap();
        commits_ahead(&wt, "main").unwrap();
        push(&mirror, "origin", "kiwi/test/run1").unwrap();
        assert!(!marker.exists(), "a planted hook ran");
    }

    #[test]
    fn mirror_worktree_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let up = upstream(dir.path());
        let mirror = dir.path().join("root/repos/p.git");
        ensure_mirror(&mirror, &up.to_string_lossy()).unwrap();
        ensure_mirror(&mirror, &up.to_string_lossy()).unwrap(); // idempotent

        let wt = dir.path().join("root/worktrees/p/run1");
        worktree_add(&mirror, &wt, "kiwi/test/run1", "main").unwrap();
        assert!(wt.join("README.md").exists());
        // The worktree's git dir lives inside the mirror.
        let gitfile = std::fs::read_to_string(wt.join(".git")).unwrap();
        assert!(gitfile.contains(&*mirror.to_string_lossy()), "{gitfile}");

        assert_eq!(commits_ahead(&wt, "main").unwrap(), 0);
        assert!(!is_dirty(&wt).unwrap());
        std::fs::write(wt.join("new.txt"), "x").unwrap();
        assert!(is_dirty(&wt).unwrap());
        git(&wt, &["add", "."]).unwrap();
        git(&wt, &["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-q", "-m", "x"]).unwrap();
        assert_eq!(commits_ahead(&wt, "main").unwrap(), 1);

        // Pushing goes back to the upstream as a branch.
        push(&mirror, "origin", "kiwi/test/run1").unwrap();
        git(&up, &["rev-parse", "--verify", "kiwi/test/run1"]).unwrap();

        exclude(&mirror, &[".claude/skills/x/".into()]).unwrap();
        exclude(&mirror, &[".claude/skills/x/".into()]).unwrap();
        let ex = std::fs::read_to_string(mirror.join("info/exclude")).unwrap();
        assert_eq!(ex.matches(".claude/skills/x/").count(), 1);

        worktree_remove(&mirror, &wt).unwrap();
        assert!(!wt.exists());
        delete_branch(&mirror, "kiwi/test/run1").unwrap();
    }
}
