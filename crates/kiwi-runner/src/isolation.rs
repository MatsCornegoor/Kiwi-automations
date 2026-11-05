//! Per-run isolation: generated Claude Code settings (layer 1) and an
//! optional Seatbelt profile wrapping the whole process (layer 2, strict).

use kiwi_core::automation::IsolationMode;
use kiwi_core::config::IsolationConfig;
use kiwi_core::paths::{canonical, expand, home};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Everything needed to generate the isolation for one run.
pub struct Spec<'a> {
    pub mode: IsolationMode,
    pub root: &'a Path,
    pub worktree: &'a Path,
    pub mirror: &'a Path,
    pub run_dir: &'a Path,
    pub global: &'a IsolationConfig,
    pub allowed_tools: Vec<String>,
    pub denied_tools: Vec<String>,
    pub allowed_domains: Vec<String>,
    /// MCP server names attached to the run (allowed as `mcp__<name>`).
    pub mcp_servers: Vec<String>,
}

/// MCP tools (GitHub's server and look-alikes) that write commits or merge
/// into any branch, including protected ones. Kiwi commits locally and
/// pushes only its own branches, so these are always denied.
const BRANCH_WRITE_TOOLS: &[&str] =
    &["push_files", "create_or_update_file", "delete_file", "merge_pull_request", "update_ref", "create_commit"];

/// Credentials that must never be readable from Bash.
const SECRET_PATHS: &[&str] = &[
    "~/.ssh",
    "~/.aws",
    "~/.gnupg",
    "~/.config/gh",
    "~/.docker/config.json",
    "~/.netrc",
    "~/.npmrc",
    "~/.kube",
    "~/.config/gcloud",
];

/// Environment variables hidden from Bash even if they were set.
pub const SECRET_ENV: &[&str] = &[
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "TODOIST_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "NPM_TOKEN",
];

fn abs(p: &Path) -> String {
    canonical(p).to_string_lossy().into_owned()
}

fn expand_all(list: &[String]) -> Vec<String> {
    list.iter().map(|p| expand(p).to_string_lossy().into_owned()).collect()
}

/// Turn the automation's tool list into permission allow rules. Bare file
/// editing tools are scoped to the worktree; everything else passes through.
pub fn allow_rules(tools: &[String], worktree: &Path, mcp_servers: &[String]) -> Vec<String> {
    let wt = abs(worktree);
    let mut out = vec![];
    for t in tools {
        match t.as_str() {
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => out.push(format!("{t}(/{wt}/**)")),
            _ => out.push(t.clone()),
        }
    }
    for s in mcp_servers {
        out.push(format!("mcp__{s}"));
    }
    out.sort();
    out.dedup();
    out
}

/// The generated `settings.json` passed with `--settings`.
pub fn settings(spec: &Spec) -> Value {
    let home = home();
    let mut deny_read = vec![home.to_string_lossy().into_owned()];
    deny_read.extend(expand_all(&spec.global.deny_read));
    // Run configs contain rendered MCP credentials.
    deny_read.push(abs(&spec.root.join("runs")));

    let mut allow_read = vec![abs(spec.root)];
    allow_read.extend(expand_all(&spec.global.allow_read));

    let mut allow_write = vec![abs(spec.mirror)];
    allow_write.extend(expand_all(&spec.global.allow_write));

    let mut domains = spec.global.allowed_domains.clone();
    domains.extend(spec.allowed_domains.iter().cloned());
    domains.sort();
    domains.dedup();

    let mut deny = spec.denied_tools.clone();
    // Never let Claude edit its own isolation.
    deny.push(format!("Edit(/{}/**)", abs(spec.run_dir)));
    deny.push(format!("Read(/{}/**)", abs(spec.run_dir)));
    // Pushing and merging go through kiwi, which never pushes to protected
    // branches (see `protected_branches`).
    deny.extend(["Bash(git push)", "Bash(git push:*)", "Bash(gh pr merge:*)"].map(String::from));
    for server in &spec.mcp_servers {
        deny.extend(BRANCH_WRITE_TOOLS.iter().map(|t| format!("mcp__{server}__{t}")));
    }

    // In strict mode the outer Seatbelt profile contains the whole process;
    // macOS refuses nested sandboxes, so the inner Bash sandbox is turned off
    // and the permission rules + outer profile do the work.
    let inner_sandbox = spec.mode == IsolationMode::Standard;

    json!({
        "permissions": {
            "defaultMode": "dontAsk",
            "blockReadsOutsideWorkingDirectories": true,
            "allow": allow_rules(&spec.allowed_tools, spec.worktree, &spec.mcp_servers),
            "deny": deny,
            "disableBypassPermissionsMode": "disable"
        },
        "sandbox": {
            "enabled": inner_sandbox,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "failIfUnavailable": inner_sandbox,
            "filesystem": {
                "denyRead": deny_read,
                "allowRead": allow_read,
                "allowWrite": allow_write
            },
            "credentials": {
                "files": SECRET_PATHS.iter().map(|p| json!({ "path": p, "mode": "deny" })).collect::<Vec<_>>(),
                "envVars": SECRET_ENV.iter().map(|v| json!({ "name": v, "mode": "deny" })).collect::<Vec<_>>()
            },
            "network": {
                "allowedDomains": domains,
                "strictAllowlist": true
            }
        },
        "enableAllProjectMcpServers": false,
        "includeCoAuthoredBy": false
    })
}

fn sb_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Seatbelt profile for strict mode: writes only inside the kiwi root and the
/// few places Claude Code itself needs; secrets and personal folders are
/// unreadable.
pub fn seatbelt_profile(spec: &Spec, tmpdir: &Path) -> String {
    let h = abs(&home());
    let mut write: Vec<String> = vec![
        format!("(subpath {})", sb_quote(&abs(spec.root))),
        format!("(subpath {})", sb_quote(&format!("{h}/.claude"))),
        format!("(regex #\"^{}/\\.claude\\.json\")", regex_escape(&h)),
        format!("(subpath {})", sb_quote(&format!("{h}/Library/Caches"))),
        format!("(subpath {})", sb_quote(&format!("{h}/.cache"))),
        format!("(subpath {})", sb_quote(&format!("{h}/.local/state"))),
        format!("(subpath {})", sb_quote(&format!("{h}/.local/share/claude"))),
        format!("(subpath {})", sb_quote(&abs(tmpdir))),
        "(subpath \"/private/tmp\")".into(),
        "(subpath \"/private/var/folders\")".into(),
        "(regex #\"^/dev/\")".into(),
    ];
    for p in expand_all(&spec.global.allow_write) {
        write.push(format!("(subpath {})", sb_quote(&p)));
    }
    let mut deny_read: Vec<String> = SECRET_PATHS
        .iter()
        .chain(["~/Documents", "~/Desktop", "~/Downloads", "~/Pictures", "~/Movies", "~/Music"].iter())
        .map(|p| format!("(subpath {})", sb_quote(&expand(p).to_string_lossy())))
        .collect();
    for p in expand_all(&spec.global.deny_read) {
        deny_read.push(format!("(subpath {})", sb_quote(&p)));
    }
    format!(
        ";; Generated by kiwi for one run (isolation: strict).\n\
         (version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (allow file-write*\n  {}\n)\n\
         (deny file-read*\n  {}\n)\n\
         ;; Network only via kiwi's allowlist proxy on localhost.\n\
         (deny network-outbound)\n\
         (allow network-outbound (remote ip \"localhost:*\"))\n\
         (allow network-outbound (remote unix-socket))\n",
        write.join("\n  "),
        deny_read.join("\n  ")
    )
}

/// Wrap a command in `sandbox-exec` (macOS) for strict mode.
pub fn strict_wrapper(profile_file: &Path) -> Option<(PathBuf, Vec<String>)> {
    if cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").exists() {
        Some((PathBuf::from("/usr/bin/sandbox-exec"), vec!["-f".into(), profile_file.to_string_lossy().into_owned()]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec<'a>(mode: IsolationMode, root: &'a Path, wt: &'a Path, mirror: &'a Path, run: &'a Path, g: &'a IsolationConfig) -> Spec<'a> {
        Spec {
            mode,
            root,
            worktree: wt,
            mirror,
            run_dir: run,
            global: g,
            allowed_tools: vec!["Read".into(), "Edit".into(), "Bash(pnpm test:*)".into()],
            denied_tools: vec![],
            allowed_domains: vec!["github.com".into()],
            mcp_servers: vec!["github".into()],
        }
    }

    #[test]
    fn settings_scope_everything_to_the_root() {
        let g = IsolationConfig { allowed_domains: vec!["registry.npmjs.org".into()], ..Default::default() };
        let root = Path::new("/kiwiroot");
        let wt = Path::new("/kiwiroot/worktrees/p/r1");
        let mirror = Path::new("/kiwiroot/repos/p.git");
        let run = Path::new("/kiwiroot/runs/r1");
        let s = settings(&spec(IsolationMode::Standard, root, wt, mirror, run, &g));

        assert_eq!(s["permissions"]["defaultMode"], "dontAsk");
        assert_eq!(s["permissions"]["blockReadsOutsideWorkingDirectories"], true);
        let allow: Vec<String> = serde_json::from_value(s["permissions"]["allow"].clone()).unwrap();
        assert!(allow.contains(&"Edit(//kiwiroot/worktrees/p/r1/**)".to_string()), "{allow:?}");
        assert!(allow.contains(&"Bash(pnpm test:*)".to_string()));
        assert!(allow.contains(&"mcp__github".to_string()));
        assert!(!allow.contains(&"Edit".to_string()));

        assert_eq!(s["sandbox"]["enabled"], true);
        assert_eq!(s["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(s["sandbox"]["failIfUnavailable"], true);
        let deny: Vec<String> = serde_json::from_value(s["permissions"]["deny"].clone()).unwrap();
        assert!(deny.contains(&"Bash(git push:*)".to_string()));
        assert!(deny.contains(&"mcp__github__push_files".to_string()));
        assert!(deny.contains(&"mcp__github__merge_pull_request".to_string()));
        let deny_read: Vec<String> = serde_json::from_value(s["sandbox"]["filesystem"]["denyRead"].clone()).unwrap();
        assert!(deny_read.contains(&home().to_string_lossy().into_owned()));
        assert!(deny_read.contains(&"/kiwiroot/runs".to_string()));
        let allow_write: Vec<String> = serde_json::from_value(s["sandbox"]["filesystem"]["allowWrite"].clone()).unwrap();
        assert_eq!(allow_write[0], "/kiwiroot/repos/p.git");
        let domains: Vec<String> = serde_json::from_value(s["sandbox"]["network"]["allowedDomains"].clone()).unwrap();
        assert_eq!(domains, vec!["github.com", "registry.npmjs.org"]);
    }

    #[test]
    fn strict_mode_profile() {
        let g = IsolationConfig::default();
        let root = Path::new("/kiwiroot");
        let wt = Path::new("/kiwiroot/worktrees/p/r1");
        let s = spec(IsolationMode::Strict, root, wt, Path::new("/kiwiroot/repos/p.git"), Path::new("/kiwiroot/runs/r1"), &g);
        assert_eq!(settings(&s)["sandbox"]["enabled"], false);
        let profile = seatbelt_profile(&s, Path::new("/tmp"));
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains("(subpath \"/kiwiroot\")"));
        assert!(profile.contains("/.ssh\")"));
        assert!(profile.contains("(deny network-outbound)"));
    }
}
