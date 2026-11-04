//! Built-in connectors, embedded so `flow init` can install them without the
//! source repository. Their executables (`flow-github`, ...) are installed
//! next to `flow` by `cargo install`; the source is embedded too so
//! `flow connector fork` can create an editable copy.

use anyhow::{Context, Result};
use std::path::Path;

pub struct BuiltinFile {
    pub path: &'static str,
    pub contents: &'static str,
    /// Only written when forking (source code).
    pub source_only: bool,
}

pub struct Builtin {
    pub id: &'static str,
    pub files: &'static [BuiltinFile],
}

macro_rules! f {
    ($connector:literal, $path:literal) => {
        BuiltinFile {
            path: $path,
            contents: include_str!(concat!("../../../connectors/", $connector, "/", $path)),
            source_only: false,
        }
    };
    ($connector:literal, $path:literal, source) => {
        BuiltinFile {
            path: $path,
            contents: include_str!(concat!("../../../connectors/", $connector, "/", $path)),
            source_only: true,
        }
    };
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "github",
        files: &[
            f!("github", "connector.toml"),
            f!("github", "mcp.json"),
            f!("github", "skills/fix-issue/SKILL.md"),
            f!("github", "skills/review-pr/SKILL.md"),
            f!("github", "src/main.rs", source),
        ],
    },
    Builtin {
        id: "todoist",
        files: &[
            f!("todoist", "connector.toml"),
            f!("todoist", "skills/do-task/SKILL.md"),
            f!("todoist", "src/main.rs", source),
        ],
    },
];

/// The SDK source path at build time, used by forks to depend on the SDK.
pub const SDK_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../flow-connector-sdk");

pub fn get(id: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.id == id)
}

/// Write a built-in connector's runtime files (manifest, skills, MCP config).
/// Existing files are left alone unless `overwrite` is set.
pub fn install(b: &Builtin, connectors_dir: &Path, overwrite: bool) -> Result<bool> {
    let dir = connectors_dir.join(b.id);
    if dir.exists() && !overwrite {
        return Ok(false);
    }
    for f in b.files.iter().filter(|f| !f.source_only) {
        let p = dir.join(f.path);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, f.contents).with_context(|| format!("writing {}", p.display()))?;
    }
    Ok(true)
}

/// Dependencies of each built-in, for the fork's Cargo.toml.
fn deps(id: &str) -> &'static str {
    match id {
        "github" | "todoist" => "ureq = { version = \"2\", features = [\"json\"] }\n",
        _ => "",
    }
}

/// Write a forkable copy of a built-in under a new id, including its source
/// and a standalone Cargo.toml. Returns the binary name.
pub fn write_fork(b: &Builtin, dest: &Path, new_id: &str) -> Result<String> {
    let bin = format!("flow-{new_id}");
    for f in b.files {
        let p = dest.join(f.path);
        std::fs::create_dir_all(p.parent().unwrap())?;
        let mut contents = f.contents.to_string();
        if f.path == "connector.toml" {
            contents = rename_manifest(&contents, new_id, &format!("target/release/{bin}"));
        }
        std::fs::write(&p, contents)?;
    }
    let cargo = format!(
        "[package]\nname = \"{bin}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"{bin}\"\npath = \"src/main.rs\"\n\n\
         [dependencies]\nanyhow = \"1\"\nserde_json = \"1\"\nflow-connector-sdk = {{ path = \"{sdk}\" }}\n{deps}\n\
         # Standalone crate, not part of any parent workspace.\n[workspace]\n",
        sdk = SDK_PATH,
        deps = deps(b.id),
    );
    std::fs::write(dest.join("Cargo.toml"), cargo)?;
    Ok(bin)
}

/// Rewrite `id` and `command` in a manifest, keeping everything else.
pub fn rename_manifest(text: &str, new_id: &str, command: &str) -> String {
    text.lines()
        .map(|l| {
            if l.starts_with("id ") || l.starts_with("id=") {
                format!("id = \"{new_id}\"")
            } else if l.starts_with("command ") || l.starts_with("command=") {
                format!("command = \"{command}\"")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::Registry;

    #[test]
    fn builtins_install_and_parse() {
        let dir = tempfile::tempdir().unwrap();
        for b in BUILTINS {
            assert!(install(b, dir.path(), false).unwrap());
            assert!(!install(b, dir.path(), false).unwrap());
        }
        let reg = Registry::load(dir.path());
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.connectors.len(), 2);
        let gh = reg.require("github").unwrap();
        for s in &gh.manifest.provides.skills {
            assert!(gh.skill_dir(s).join("SKILL.md").exists());
        }
        assert!(gh.mcp_file().is_some());
    }

    #[test]
    fn fork_renames_identity() {
        let dir = tempfile::tempdir().unwrap();
        let bin = write_fork(get("github").unwrap(), dir.path(), "my-github").unwrap();
        assert_eq!(bin, "flow-my-github");
        let p = crate::connector::Connector::load(dir.path()).unwrap();
        assert_eq!(p.id(), "my-github");
        assert_eq!(p.manifest.command, "target/release/flow-my-github");
        assert!(dir.path().join("src/main.rs").exists());
        assert!(std::fs::read_to_string(dir.path().join("Cargo.toml")).unwrap().contains("flow-connector-sdk"));
    }
}

/// A ready-to-paste Claude Code prompt for building a new connector.
pub const CONNECTOR_PROMPT: &str = include_str!("../../../docs/connector-prompt.md");

/// The connector prompt with the "What I want" section filled in. Empty
/// values keep the placeholder so Claude asks about them.
pub fn connector_prompt(service: &str, items: &str, actions: &str, language: &str) -> String {
    let mut out = String::new();
    for line in CONNECTOR_PROMPT.lines() {
        let filled = [("- **Service:**", service), ("- **Items to fetch:**", items), ("- **Actions after a run:**", actions), ("- **Language:**", language)]
            .iter()
            .find(|(prefix, v)| line.starts_with(prefix) && !v.trim().is_empty())
            .map(|(prefix, v)| format!("{prefix} {}", v.trim()));
        out.push_str(&filled.unwrap_or_else(|| line.to_string()));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn fills_the_what_i_want_section() {
        let p = connector_prompt("Linear", "issues in team ENG labelled claude", "", "Python");
        assert!(p.contains("- **Service:** Linear\n"));
        assert!(p.contains("- **Items to fetch:** issues in team ENG labelled claude\n"));
        assert!(p.contains("- **Actions after a run:** <ACTIONS"), "empty keeps the placeholder");
        assert!(p.contains("- **Language:** Python\n"));
        assert!(p.contains("## The protocol"));
    }
}
