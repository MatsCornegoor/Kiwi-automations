//! Pull requests: Claude writes `.flow/pr.md` with the `flow-pr` skill inside
//! the sandbox; flow pushes and runs `gh pr create` outside it, with your own
//! git and GitHub credentials.

use crate::git;
use anyhow::{bail, Context, Result};
use flow_core::config::ProjectConfig;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const PR_FILE: &str = ".flow/pr.md";

/// `owner/name` from a GitHub URL (ssh, https or scp-style).
pub fn github_repo(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("git@github.com:")
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .or_else(|| url.strip_prefix("https://github.com/"))
        .or_else(|| url.strip_prefix("http://github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

/// Where the branch must be pushed for a PR: the project's remote, or the
/// `origin` of a local checkout (a local path itself can't host a PR).
pub fn push_url(project: &ProjectConfig) -> Result<String> {
    if let Some(r) = &project.remote {
        return Ok(r.clone());
    }
    let path = flow_core::paths::expand(project.path.as_deref().unwrap_or_default());
    git::git(&path, &["remote", "get-url", "origin"])
        .with_context(|| format!("{} has no `origin` remote to open a pull request against", path.display()))
}

/// Title and body from `.flow/pr.md` (`# Title` then the body).
pub fn read_pr_text(worktree: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(worktree.join(PR_FILE)).ok()?;
    let mut lines = text.lines();
    let title = lines.by_ref().find(|l| !l.trim().is_empty())?.trim().trim_start_matches('#').trim().to_string();
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    (!title.is_empty()).then_some((title, body))
}

fn gh_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("FLOW_GH") {
        return Some(PathBuf::from(p));
    }
    flow_core::connector::which("gh").or_else(|| ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"].iter().map(PathBuf::from).find(|p| p.is_file()))
}

pub struct PrRequest<'a> {
    pub mirror: &'a Path,
    pub project: &'a ProjectConfig,
    pub branch: &'a str,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub body_file: PathBuf,
}

/// Push the branch and open the PR. Returns the PR URL.
pub fn open(req: PrRequest) -> Result<String> {
    let url = push_url(req.project)?;
    let repo = req
        .project
        .repo
        .clone()
        .or_else(|| github_repo(&url))
        .with_context(|| format!("can't tell the GitHub repo from `{url}`; set `repo = \"owner/name\"` on the project"))?;
    git::git(req.mirror, &["push", "--force-with-lease", &url, &format!("{0}:{0}", req.branch)]).context("pushing the branch")?;
    std::fs::write(&req.body_file, &req.body)?;
    let gh = gh_bin().context("the GitHub CLI `gh` is not installed (brew install gh, then gh auth login)")?;
    let mut cmd = Command::new(gh);
    cmd.args(["pr", "create", "--repo", &repo, "--head", req.branch, "--base", &req.project.base, "--title", &req.title, "--body-file"])
        .arg(&req.body_file);
    if req.draft {
        cmd.arg("--draft");
    }
    let out = cmd.env("GH_PROMPT_DISABLED", "1").output().context("running gh pr create")?;
    if !out.status.success() {
        bail!("gh pr create failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let pr_url = stdout.lines().rev().find(|l| l.starts_with("http")).unwrap_or("").trim().to_string();
    if pr_url.is_empty() {
        bail!("gh pr create printed no URL: {}", stdout.trim());
    }
    Ok(pr_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_urls() {
        assert_eq!(github_repo("git@github.com:me/web.git").as_deref(), Some("me/web"));
        assert_eq!(github_repo("https://github.com/me/web").as_deref(), Some("me/web"));
        assert_eq!(github_repo("ssh://git@github.com/me/web.git/").as_deref(), Some("me/web"));
        assert_eq!(github_repo("git@gitlab.com:me/web.git"), None);
    }

    #[test]
    fn reads_pr_text() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".flow")).unwrap();
        std::fs::write(dir.path().join(PR_FILE), "\n# Fix add()\n\n## Summary\nIt subtracted.\n").unwrap();
        let (t, b) = read_pr_text(dir.path()).unwrap();
        assert_eq!(t, "Fix add()");
        assert_eq!(b, "## Summary\nIt subtracted.");
    }
}
