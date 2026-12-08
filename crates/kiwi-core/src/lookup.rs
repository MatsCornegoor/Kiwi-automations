//! Lookup tables: small key → value tables owned by Kiwi, such as
//! `teamleader-links` (repo → Teamleader project and task). The user edits
//! them in the app or through Kiwi's MCP; runs read them; a snapshot can
//! suggest rows the user picks with a `lookup_pick` node.
//!
//! Stored as `~/.config/kiwi/lookups/<name>.json`:
//! `{ "description": "…", "rows": { "<key>": <any JSON value> } }`.
//! A value is usually an object with a `label` for display.

use crate::config::is_valid_name;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Table {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub rows: BTreeMap<String, Value>,
}

fn file(dir: &Path, name: &str) -> Result<PathBuf> {
    if !is_valid_name(name) {
        bail!("lookup table name `{name}` may only contain letters, digits, `-` and `_`");
    }
    Ok(dir.join(format!("{name}.json")))
}

/// Table names, sorted.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    out.sort();
    out
}

/// The table, or an empty one if it doesn't exist yet.
pub fn load(dir: &Path, name: &str) -> Result<Table> {
    let f = file(dir, name)?;
    if !f.exists() {
        return Ok(Table::default());
    }
    let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", f.display()))
}

pub fn save(dir: &Path, name: &str, table: &Table) -> Result<()> {
    let f = file(dir, name)?;
    std::fs::create_dir_all(dir)?;
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(table)?)?;
    std::fs::rename(tmp, f)?;
    Ok(())
}

/// Set one row (`None` removes it), creating the table if needed.
pub fn set(dir: &Path, name: &str, key: &str, value: Option<Value>) -> Result<()> {
    if key.trim().is_empty() {
        bail!("the key is empty");
    }
    let mut t = load(dir, name)?;
    match value {
        Some(v) => {
            t.rows.insert(key.to_string(), v);
        }
        None => {
            t.rows.remove(key);
        }
    }
    save(dir, name, &t)
}

pub fn remove(dir: &Path, name: &str) -> Result<()> {
    let f = file(dir, name)?;
    if !f.exists() {
        bail!("no lookup table `{name}`");
    }
    std::fs::remove_file(f)?;
    Ok(())
}

/// A short text for a value: its `label`, else the text itself, else JSON.
pub fn label(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(m) => m.get("label").and_then(Value::as_str).map(String::from).unwrap_or_else(|| v.to_string()),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_load_remove() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(d.path(), "links").unwrap().rows.is_empty());
        set(d.path(), "links", "tm-app", Some(json!({ "label": "2933 › Development", "task": "X1" }))).unwrap();
        set(d.path(), "links", "web", Some(json!("internal"))).unwrap();
        let t = load(d.path(), "links").unwrap();
        assert_eq!(label(&t.rows["tm-app"]), "2933 › Development");
        assert_eq!(list(d.path()), ["links"]);
        set(d.path(), "links", "web", None).unwrap();
        assert_eq!(load(d.path(), "links").unwrap().rows.len(), 1);
        assert!(set(d.path(), "../x", "k", None).is_err());
        remove(d.path(), "links").unwrap();
        assert!(list(d.path()).is_empty());
    }
}
