//! Edit kiwi.toml from the app while keeping the user's comments and layout.

use crate::config::{KiwiConfig, ProjectConfig};
use anyhow::{bail, Context, Result};
use std::path::Path;
use toml_edit::{value, Array, DocumentMut, Item, Table};

fn load(file: &Path) -> Result<DocumentMut> {
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    text.parse::<DocumentMut>().with_context(|| format!("parsing {}", file.display()))
}

/// Validate with the real config parser before writing.
fn save(file: &Path, doc: &DocumentMut) -> Result<()> {
    let text = doc.to_string();
    KiwiConfig::parse(&text).context("the change would make kiwi.toml invalid")?;
    std::fs::write(file, text)?;
    Ok(())
}

fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> &'a mut Table {
    if !doc.contains_key(name) {
        let mut t = Table::new();
        t.set_implicit(true);
        doc[name] = Item::Table(t);
    }
    doc[name].as_table_mut().expect("table")
}

/// Set (or with `None`/empty, remove) `[connectors.<id>].<key>`.
pub fn set_connector_setting(file: &Path, id: &str, key: &str, val: Option<&str>) -> Result<()> {
    let mut doc = load(file)?;
    let connectors = table(&mut doc, "connectors");
    if !connectors.contains_key(id) {
        connectors[id] = Item::Table(Table::new());
    }
    let t = connectors[id].as_table_mut().context("[connectors.<id>] is not a table")?;
    match val.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => t[key] = value(v),
        None => {
            t.remove(key);
        }
    }
    save(file, &doc)
}

/// Add or replace `[projects.<name>]`.
pub fn set_project(file: &Path, name: &str, p: &ProjectConfig) -> Result<()> {
    if !crate::config::is_valid_name(name) {
        bail!("project name may only contain letters, digits, `-` and `_`");
    }
    let mut doc = load(file)?;
    let projects = table(&mut doc, "projects");
    let mut t = match projects.get(name).and_then(Item::as_table) {
        Some(existing) => existing.clone(),
        None => Table::new(),
    };
    let mut set = |k: &str, v: &Option<String>| match v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => t[k] = value(v),
        None => {
            t.remove(k);
        }
    };
    set("remote", &p.remote);
    set("path", &p.path);
    set("repo", &p.repo);
    set("setup", &p.setup);
    t["base"] = value(if p.base.trim().is_empty() { "main" } else { p.base.trim() });
    if p.allowed_domains.is_empty() {
        t.remove("allowed_domains");
    } else {
        t["allowed_domains"] = value(p.allowed_domains.iter().collect::<Array>());
    }
    projects[name] = Item::Table(t);
    save(file, &doc)
}

pub fn remove_project(file: &Path, name: &str) -> Result<()> {
    let mut doc = load(file)?;
    if let Some(p) = doc.get_mut("projects").and_then(Item::as_table_mut) {
        p.remove(name);
    }
    save(file, &doc)
}

/// Set a top-level scalar (`max_concurrent_runs`, `notify`, `claude_token`, ...).
pub fn set_global(file: &Path, key: &str, val: Option<toml_edit::Value>) -> Result<()> {
    let mut doc = load(file)?;
    match val {
        Some(v) => doc[key] = Item::Value(v),
        None => {
            doc.remove(key);
        }
    }
    save(file, &doc)
}

/// Set `[<name>].<key>` to a string, or remove it (and the table once empty).
pub fn set_table_string(file: &Path, name: &str, key: &str, val: Option<&str>) -> Result<()> {
    let mut doc = load(file)?;
    match val {
        Some(v) => {
            let t = table(&mut doc, name);
            t.set_implicit(false);
            t[key] = value(v);
        }
        None => {
            if let Some(t) = doc.get_mut(name).and_then(Item::as_table_mut) {
                t.remove(key);
                if t.is_empty() {
                    doc.remove(name);
                }
            }
        }
    }
    save(file, &doc)
}

/// Set `[isolation].<key>` to a list of strings.
pub fn set_isolation_list(file: &Path, key: &str, list: &[String]) -> Result<()> {
    let mut doc = load(file)?;
    let t = table(&mut doc, "isolation");
    t[key] = value(list.iter().collect::<Array>());
    save(file, &doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_keep_comments() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("kiwi.toml");
        std::fs::write(&f, "# my config\nmax_concurrent_runs = 2 # keep\n\n[projects.web]\npath = \"/x\" # local\n").unwrap();

        set_connector_setting(&f, "github", "token", Some("keychain:kiwi-github-token")).unwrap();
        set_project(&f, "api", &ProjectConfig { remote: Some("git@x:y.git".into()), path: None, base: "".into(), setup: Some("make".into()), repo: Some("me/api".into()), allowed_domains: vec!["pypi.org".into()] }).unwrap();
        set_global(&f, "max_concurrent_runs", Some(4.into())).unwrap();
        set_isolation_list(&f, "allowed_domains", &["crates.io".into()]).unwrap();

        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("# my config") && text.contains("# local"), "{text}");
        let cfg = KiwiConfig::parse(&text).unwrap();
        assert_eq!(cfg.max_concurrent_runs, 4);
        assert_eq!(cfg.projects["api"].base, "main");
        assert_eq!(cfg.projects["web"].path.as_deref(), Some("/x"));
        assert_eq!(cfg.connectors["github"]["token"].as_str(), Some("keychain:kiwi-github-token"));
        assert_eq!(cfg.isolation.allowed_domains, vec!["crates.io"]);

        set_connector_setting(&f, "github", "token", None).unwrap();
        remove_project(&f, "api").unwrap();
        let cfg = KiwiConfig::load(dir.path()).unwrap();
        assert!(!cfg.projects.contains_key("api"));
        assert!(cfg.connectors["github"].get("token").is_none());

        // Invalid changes are refused and nothing is written.
        assert!(set_global(&f, "max_concurrent_runs", Some(0.into())).is_err());
        assert_eq!(KiwiConfig::load(dir.path()).unwrap().max_concurrent_runs, 4);
    }
}
