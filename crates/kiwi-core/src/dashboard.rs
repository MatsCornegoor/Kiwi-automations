//! Dashboards: snapshots that runs publish and the Kiwi app draws.
//!
//! A snapshot's `body` is a tree of nodes, each `{ "type": …, …fields }`.
//! A node is either a **primitive** (drawn by the app, see [`PRIMITIVES`])
//! or a **component**: a Rhai script with `fn render(props)` that returns
//! nodes. Components come from the run itself (local) or from the component
//! library (`~/.config/kiwi/components/<name>.rhai`).
//!
//! Components run once, when the snapshot is published: Kiwi expands them
//! into primitives and stores the expanded tree together with a copy of
//! every component it used. The app only draws primitives, and a snapshot
//! looks the same forever, whatever later happens to the library.
//!
//! Style is expressed only with tokens ([`TONES`], [`SIZES`],
//! [`TEXT_STYLES`]); there are no colors or pixel values.

use crate::config::is_valid_name;
use crate::paths::Paths;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;

/// Color roles. `c1`–`c8` are categorical (projects, series).
pub const TONES: &[&str] = &["neutral", "accent", "good", "warn", "bad", "info", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8"];
/// Spacing steps for `gap` and `size`.
pub const SIZES: &[&str] = &["none", "xs", "sm", "md", "lg", "xl"];
pub const TEXT_STYLES: &[&str] = &["title", "heading", "body", "muted", "caption", "mono", "number"];
pub const ALIGNS: &[&str] = &["start", "center", "end"];
pub const CHART_KINDS: &[&str] = &["bar", "line", "pie", "donut"];
/// Kinds a `spark` can be drawn as.
pub const SPARK_KINDS: &[&str] = &["line", "bar"];
/// URL schemes a link may use.
pub const URL_SCHEMES: &[&str] = &["https://", "http://", "mailto:"];

/// A tone color from the `dashboard_tones` setting: `#rrggbb` for both
/// themes, or `#light/#dark`. Returns (light, dark) as `0xrrggbb`.
pub fn parse_tone_color(s: &str) -> Result<(u32, u32)> {
    let hex = |h: &str| -> Result<u32> {
        let h = h.trim();
        let digits = h.strip_prefix('#').filter(|d| d.len() == 6 && d.chars().all(|c| c.is_ascii_hexdigit()));
        let Some(d) = digits else { bail!("`{h}` is not a color like #1ed760") };
        Ok(u32::from_str_radix(d, 16)?)
    };
    match s.split_once('/') {
        Some((l, d)) => Ok((hex(l)?, hex(d)?)),
        None => {
            let c = hex(s)?;
            Ok((c, c))
        }
    }
}

/// Check a whole `dashboard_tones` table: known tones and valid colors.
pub fn check_tone_colors(tones: &BTreeMap<String, String>) -> Result<()> {
    for (t, c) in tones {
        if !TONES.contains(&t.as_str()) {
            bail!("dashboard_tones: `{t}` is not a tone; tones are {}", TONES.join(", "));
        }
        parse_tone_color(c).with_context(|| format!("dashboard_tones.{t}"))?;
    }
    Ok(())
}

/// Largest snapshot (as JSON) a run may publish.
pub const MAX_SNAPSHOT_BYTES: usize = 5 * 1024 * 1024;
/// Components may call components this deep.
const MAX_DEPTH: usize = 16;

/// A primitive: its fields (required, optional) and which fields hold nodes.
pub struct Primitive {
    pub name: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
    pub about: &'static str,
}

pub const PRIMITIVES: &[Primitive] = &[
    Primitive { name: "column", required: &[], optional: &["children", "gap"], about: "children stacked vertically" },
    Primitive { name: "row", required: &[], optional: &["children", "gap", "align", "wrap"], about: "children side by side" },
    Primitive { name: "grid", required: &["columns"], optional: &["children", "gap"], about: "children in `columns` equal columns" },
    Primitive { name: "card", required: &[], optional: &["children", "title", "subtitle", "gap", "tone"], about: "a raised surface with an optional title" },
    Primitive { name: "text", required: &["text"], optional: &["style", "tone", "url"], about: "a line or paragraph of text; with `url` the whole text is a link" },
    Primitive {
        name: "markdown",
        required: &["text"],
        optional: &[],
        about: "simple markdown: `#`/`##`/`###` headings, `-` and `1.` lists, **bold**, *italic*, `code` and [links](https://…); blank lines separate paragraphs",
    },
    Primitive { name: "link", required: &["text", "url"], optional: &["style", "tone"], about: "a link that opens `url` (https, http or mailto) in the browser" },
    Primitive { name: "stat", required: &["label", "value"], optional: &["detail", "tone", "trend", "url"], about: "a big number with a label (KPI tile); `trend` is a list of numbers drawn as a sparkline, `url` makes the tile a link" },
    Primitive { name: "badge", required: &["text"], optional: &["tone"], about: "a small pill" },
    Primitive { name: "meter", required: &["value"], optional: &["max", "tone", "label"], about: "a horizontal progress bar" },
    Primitive { name: "cell", required: &[], optional: &["value", "tone", "label", "outline", "size", "align"], about: "a heatmap or calendar cell; `value` 0–1 sets the intensity, `label` is shown inside (`align` start for calendar-style names)" },
    Primitive {
        name: "table",
        required: &["columns", "rows"],
        optional: &[],
        about: "rows of values; columns are `{key, label, align?, style?}`; a row's `_tone` tints it and `_tooltip` explains it. A cell is text, a number, `{text, url?, tone?}` (a link or toned text) or `{spark: [numbers], tone?}` (a sparkline)",
    },
    Primitive { name: "bars", required: &["items"], optional: &["max", "unit"], about: "a horizontal bar chart; items are `{label, value, tone?, detail?}`" },
    Primitive {
        name: "chart",
        required: &["x", "series"],
        optional: &["kind", "unit", "height", "stacked", "min", "max", "tones"],
        about: "a bar, line, pie or donut chart; `x` are labels, series are `{name, values, tone?}`. `stacked` stacks the series, `min`/`max` fix the value axis. Pie and donut take one series: one slice per `x` label, colored by `tones` (one per label) or c1–c8",
    },
    Primitive { name: "spark", required: &["values"], optional: &["kind", "tone", "min", "max", "label"], about: "a small inline trend (line or bar) without axes, e.g. next to a number" },
    Primitive { name: "tabs", required: &["tabs"], optional: &[], about: "tabs are `{label, children}`; one is shown at a time" },
    Primitive { name: "collapsible", required: &["title"], optional: &["children", "open", "detail"], about: "a section that opens on click" },
    Primitive { name: "divider", required: &[], optional: &[], about: "a horizontal line" },
    Primitive { name: "spacer", required: &[], optional: &["size"], about: "empty space" },
    Primitive {
        name: "action",
        required: &["label", "automation"],
        optional: &["input", "tone", "detail", "key"],
        about: "a button that starts a run of `automation` with `input` as its item; clicking it is the user's confirmation",
    },
    Primitive {
        name: "lookup_pick",
        required: &["table", "key", "options"],
        optional: &["label"],
        about: "pick the value for `key` in lookup table `table` from `options` (`{label, value}`)",
    },
];

/// Fields every node may have.
const COMMON: &[&str] = &["type", "tooltip"];

pub fn primitive(name: &str) -> Option<&'static Primitive> {
    PRIMITIVES.iter().find(|p| p.name == name)
}

/// A component copied into a snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentCopy {
    pub source: String,
    /// `library` or `local`.
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub automation: String,
    pub run_id: String,
    pub created_at: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Expanded nodes: primitives only.
    pub body: Vec<Value>,
    /// Every component the body used, by name.
    #[serde(default)]
    pub components: BTreeMap<String, ComponentCopy>,
    /// `lookup_pick` nodes for keys the run couldn't link. Shown with the
    /// automation's settings, not on the dashboard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Value>,
    /// The body and suggestions as published, before components were
    /// expanded, so the snapshot can be re-rendered with today's library.
    /// Missing on snapshots made before Kiwi kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SnapshotSource>,
    /// When the snapshot was last re-rendered ([`rerender`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerendered_at: Option<String>,
}

/// A snapshot's unexpanded nodes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SnapshotSource {
    pub body: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Value>,
}

/// What a run hands to [`publish`].
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Draft {
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    pub body: Vec<Value>,
    /// Local components: name → Rhai source with `fn render(props)`.
    #[serde(default)]
    pub components: BTreeMap<String, String>,
    /// `lookup_pick` nodes only.
    #[serde(default)]
    pub suggestions: Vec<Value>,
}

// ---------------------------------------------------------------- storage

pub fn dashboard_dir(paths: &Paths, automation: &str) -> PathBuf {
    paths.dashboards_dir().join(automation)
}

pub fn snapshot_file(paths: &Paths, automation: &str, run_id: &str) -> PathBuf {
    dashboard_dir(paths, automation).join(format!("{run_id}.json"))
}

/// Where a run's publishes go until the run succeeds.
pub fn draft_file(paths: &Paths, automation: &str, run_id: &str) -> PathBuf {
    dashboard_dir(paths, automation).join(".drafts").join(format!("{run_id}.json"))
}

/// Turn the run's last publish into its snapshot. False when it published nothing.
pub fn finalize(paths: &Paths, automation: &str, run_id: &str) -> Result<bool> {
    let draft = draft_file(paths, automation, run_id);
    if !draft.exists() {
        return Ok(false);
    }
    let to = snapshot_file(paths, automation, run_id);
    std::fs::rename(&draft, &to).with_context(|| format!("moving {} to {}", draft.display(), to.display()))?;
    Ok(true)
}

/// Delete old snapshots so at most `keep` remain (newest kept). Returns the
/// run ids it removed.
pub fn prune(paths: &Paths, automation: &str, keep: usize) -> Result<Vec<String>> {
    let ids = snapshot_ids(paths, automation);
    let mut removed = vec![];
    for id in ids.into_iter().skip(keep.max(1)) {
        std::fs::remove_file(snapshot_file(paths, automation, &id)).with_context(|| format!("removing snapshot {id}"))?;
        removed.push(id);
    }
    Ok(removed)
}

/// Delete one snapshot. The run itself and its log stay.
pub fn remove_snapshot(paths: &Paths, automation: &str, run_id: &str) -> Result<()> {
    if !is_valid_name(automation) {
        bail!("`{automation}` is not an automation name");
    }
    if !is_valid_run_id(run_id) {
        bail!("`{run_id}` is not a run id");
    }
    let f = snapshot_file(paths, automation, run_id);
    if !f.exists() {
        bail!("`{automation}` has no snapshot from run `{run_id}`");
    }
    std::fs::remove_file(&f).with_context(|| format!("removing {}", f.display()))
}

/// Run ids are file names: no separators or dots.
fn is_valid_run_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Expand a stored snapshot again from its source: library components as
/// they are now (or the stored copy if one was removed from the library),
/// local components as the run wrote them. Title, summary, run and creation
/// time stay. Errors leave the stored snapshot untouched.
pub fn rerender(paths: &Paths, automation: &str, run_id: &str) -> std::result::Result<Snapshot, Vec<String>> {
    if !is_valid_name(automation) || !is_valid_run_id(run_id) {
        return Err(vec![format!("no snapshot `{automation}`/`{run_id}`")]);
    }
    let old = load(paths, automation, run_id).map_err(|e| vec![format!("{e:#}")])?;
    let Some(src) = old.source.clone() else {
        return Err(vec!["this snapshot was made before Kiwi kept the source of snapshots, so it can't be re-rendered; rerun the automation instead".into()]);
    };
    let mut local = BTreeMap::new();
    let mut fallback = BTreeMap::new();
    for (n, c) in &old.components {
        if c.origin == "local" {
            local.insert(n.clone(), c.source.clone());
        } else {
            fallback.insert(n.clone(), c.source.clone());
        }
    }
    let draft = Draft { title: old.title.clone(), summary: old.summary.clone(), body: src.body, components: local, suggestions: src.suggestions };
    let mut snap = build_with(paths, automation, run_id, draft, fallback)?;
    snap.created_at = old.created_at;
    snap.rerendered_at = Some(chrono::Local::now().to_rfc3339());
    write_atomic(&snapshot_file(paths, automation, run_id), &snap).map_err(|e| vec![format!("saving the snapshot failed: {e:#}")])?;
    Ok(snap)
}

fn write_atomic(f: &Path, snap: &Snapshot) -> Result<()> {
    std::fs::create_dir_all(f.parent().context("no parent folder")?)?;
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(snap)?)?;
    std::fs::rename(&tmp, f)?;
    Ok(())
}

/// Drop a failed run's draft.
pub fn discard_draft(paths: &Paths, automation: &str, run_id: &str) {
    let _ = std::fs::remove_file(draft_file(paths, automation, run_id));
}

/// Run ids of an automation's snapshots, newest first.
pub fn snapshot_ids(paths: &Paths, automation: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dashboard_dir(paths, automation)) else { return vec![] };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    // Run ids start with a timestamp, so they sort by age.
    ids.sort_by(|a, b| b.cmp(a));
    ids
}

/// How dashboards are ordered in the app and `dashboards_list`: pinned
/// first, then by `order` (unset last), then by title.
pub fn sort_key(opts: &crate::automation::DashboardOpts, title: &str) -> (bool, i64, String) {
    (!opts.pinned, opts.order.map_or(i64::MAX, i64::from), title.to_lowercase())
}

/// Automations that have at least one snapshot.
pub fn automations_with_snapshots(paths: &Paths) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(paths.dashboards_dir()) else { return vec![] };
    let mut out: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !snapshot_ids(paths, n).is_empty())
        .collect();
    out.sort();
    out
}

pub fn load(paths: &Paths, automation: &str, run_id: &str) -> Result<Snapshot> {
    let f = snapshot_file(paths, automation, run_id);
    let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", f.display()))
}

/// The newest snapshot older than `run_id` (or the newest of all).
pub fn previous(paths: &Paths, automation: &str, run_id: Option<&str>) -> Option<Snapshot> {
    snapshot_ids(paths, automation)
        .into_iter()
        .find(|id| run_id.is_none_or(|r| id.as_str() < r))
        .and_then(|id| load(paths, automation, &id).ok())
}

// ---------------------------------------------------------------- library

#[derive(Debug, Clone, Serialize)]
pub struct LibraryComponent {
    pub name: String,
    pub path: PathBuf,
    /// The first `//` comment line.
    pub description: Option<String>,
}

pub fn description(source: &str) -> Option<String> {
    source
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .and_then(|l| l.strip_prefix("//"))
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

pub fn library(dir: &Path) -> Vec<LibraryComponent> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<LibraryComponent> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "rhai"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            let description = std::fs::read_to_string(&p).ok().and_then(|t| description(&t));
            Some(LibraryComponent { name, path: p, description })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn library_source(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(format!("{name}.rhai"))).ok()
}

fn check_component_name(name: &str) -> Result<()> {
    if !is_valid_name(name) {
        bail!("component name `{name}` may only contain letters, digits, `-` and `_`");
    }
    if primitive(name).is_some() {
        bail!("`{name}` is a primitive; pick another name");
    }
    Ok(())
}

/// Add or replace a library component after checking it compiles and has `fn render(props)`.
pub fn write_library(dir: &Path, name: &str, source: &str) -> Result<PathBuf> {
    check_component_name(name)?;
    compile(name, source)?;
    std::fs::create_dir_all(dir)?;
    let p = dir.join(format!("{name}.rhai"));
    std::fs::write(&p, source)?;
    Ok(p)
}

pub fn remove_library(dir: &Path, name: &str) -> Result<()> {
    let p = dir.join(format!("{name}.rhai"));
    if !p.exists() {
        bail!("no component named `{name}` in the library");
    }
    std::fs::remove_file(p)?;
    Ok(())
}

// ---------------------------------------------------------------- rhai

fn engine() -> rhai::Engine {
    let mut e = rhai::Engine::new();
    e.set_max_operations(2_000_000);
    e.set_max_call_levels(64);
    e.set_max_expr_depths(64, 64);
    e.set_max_string_size(1_000_000);
    e.set_max_array_size(100_000);
    e.set_max_map_size(10_000);
    e.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    e.disable_symbol("eval");
    e.on_print(|_| {});
    e.on_debug(|_, _, _| {});
    e
}

fn compile(name: &str, source: &str) -> Result<rhai::AST> {
    let ast = engine().compile(source).map_err(|e| anyhow::anyhow!("component `{name}` doesn't compile: {e}"))?;
    if !ast.iter_functions().any(|f| f.name == "render" && f.params.len() == 1) {
        bail!("component `{name}` must define `fn render(props)`");
    }
    Ok(ast)
}

// ---------------------------------------------------------------- expand + validate

/// Expands components and validates primitives, collecting every error.
pub struct Expander<'a> {
    engine: rhai::Engine,
    library_dir: &'a Path,
    local: BTreeMap<String, String>,
    /// Library components to use when the library no longer has them
    /// (a snapshot's stored copies, when re-rendering).
    fallback: BTreeMap<String, String>,
    compiled: BTreeMap<String, rhai::AST>,
    pub used: BTreeMap<String, ComponentCopy>,
    pub errors: Vec<String>,
}

impl<'a> Expander<'a> {
    pub fn new(library_dir: &'a Path, local: BTreeMap<String, String>) -> Self {
        Self { engine: engine(), library_dir, local, fallback: BTreeMap::new(), compiled: BTreeMap::new(), used: BTreeMap::new(), errors: vec![] }
    }

    fn err(&mut self, path: &str, msg: impl AsRef<str>) {
        if self.errors.len() < 50 {
            self.errors.push(format!("{path}: {}", msg.as_ref()));
        }
    }

    /// The compiled component `name`: local first, then the library.
    fn component(&mut self, name: &str) -> Result<Option<rhai::AST>> {
        if let Some(ast) = self.compiled.get(name) {
            return Ok(Some(ast.clone()));
        }
        let (source, origin) = match self.local.get(name) {
            Some(s) => (s.clone(), "local"),
            None => match library_source(self.library_dir, name).or_else(|| self.fallback.get(name).cloned()) {
                Some(s) => (s, "library"),
                None => return Ok(None),
            },
        };
        let ast = compile(name, &source)?;
        self.compiled.insert(name.to_string(), ast.clone());
        self.used.insert(name.to_string(), ComponentCopy { source, origin: origin.into() });
        Ok(Some(ast))
    }

    pub fn expand_all(&mut self, nodes: &[Value], path: &str) -> Vec<Value> {
        let mut out = vec![];
        for (i, n) in nodes.iter().enumerate() {
            self.expand(n, &format!("{path}[{i}]"), 0, &mut out);
        }
        out
    }

    fn expand(&mut self, node: &Value, path: &str, depth: usize, out: &mut Vec<Value>) {
        let Some(obj) = node.as_object() else {
            self.err(path, format!("a node must be an object with a `type`, got {}", short(node)));
            return;
        };
        let Some(ty) = obj.get("type").and_then(Value::as_str) else {
            self.err(path, "a node needs a `type`");
            return;
        };
        let here = format!("{path} ({ty})");
        if let Some(p) = primitive(ty) {
            let mut node = obj.clone();
            self.check_fields(&here, p, &node);
            self.expand_children(&here, &mut node, depth);
            out.push(Value::Object(node));
            return;
        }
        if depth >= MAX_DEPTH {
            self.err(&here, format!("components nest deeper than {MAX_DEPTH} levels"));
            return;
        }
        let ast = match self.component(ty) {
            Ok(Some(ast)) => ast,
            Ok(None) => {
                let mut known: Vec<String> = PRIMITIVES.iter().map(|p| p.name.to_string()).collect();
                known.extend(self.local.keys().cloned());
                known.extend(library(self.library_dir).into_iter().map(|c| c.name));
                self.err(&here, format!("unknown type `{ty}`; known: {}", known.join(", ")));
                return;
            }
            Err(e) => {
                self.err(&here, format!("{e:#}"));
                return;
            }
        };
        let mut props = obj.clone();
        props.remove("type");
        let result = rhai::serde::to_dynamic(Value::Object(props))
            .map_err(|e| e.to_string())
            .and_then(|d| self.engine.call_fn::<rhai::Dynamic>(&mut rhai::Scope::new(), &ast, "render", (d,)).map_err(|e| e.to_string()))
            .and_then(|d| rhai::serde::from_dynamic::<Value>(&d).map_err(|e| e.to_string()));
        match result {
            Ok(Value::Array(nodes)) => {
                for (i, n) in nodes.iter().enumerate() {
                    self.expand(n, &format!("{here}→[{i}]"), depth + 1, out);
                }
            }
            Ok(Value::Null) | Ok(Value::Bool(false)) => {} // render nothing
            Ok(n) => self.expand(&n, &format!("{here}→"), depth + 1, out),
            Err(e) => self.err(&here, format!("render failed: {e}")),
        }
    }

    fn expand_children(&mut self, path: &str, node: &mut Map<String, Value>, depth: usize) {
        if let Some(children) = node.get("children").cloned() {
            match children {
                Value::Array(list) => {
                    let mut out = vec![];
                    for (i, c) in list.iter().enumerate() {
                        self.expand(c, &format!("{path}.children[{i}]"), depth, &mut out);
                    }
                    node.insert("children".into(), Value::Array(out));
                }
                other => self.err(path, format!("`children` must be a list of nodes, got {}", short(&other))),
            }
        }
        if let Some(Value::Array(tabs)) = node.get("tabs").cloned() {
            let mut new_tabs = vec![];
            for (i, t) in tabs.iter().enumerate() {
                let tp = format!("{path}.tabs[{i}]");
                let Some(t) = t.as_object() else {
                    self.err(&tp, "a tab must be `{label, children}`");
                    continue;
                };
                if !t.get("label").is_some_and(is_texty) {
                    self.err(&tp, "a tab needs a `label`");
                }
                let mut t = t.clone();
                self.expand_children(&tp, &mut t, depth);
                new_tabs.push(Value::Object(t));
            }
            node.insert("tabs".into(), Value::Array(new_tabs));
        }
    }

    fn check_fields(&mut self, path: &str, p: &Primitive, node: &Map<String, Value>) {
        for k in node.keys() {
            if !p.required.contains(&k.as_str()) && !p.optional.contains(&k.as_str()) && !COMMON.contains(&k.as_str()) {
                let mut fields: Vec<&str> = p.required.iter().chain(p.optional).copied().collect();
                fields.push("tooltip");
                self.err(path, format!("unknown field `{k}`; fields: {}", fields.join(", ")));
            }
        }
        for r in p.required {
            if !node.contains_key(*r) {
                self.err(path, format!("missing `{r}`"));
            }
        }
        for (k, v) in node {
            let msg = match k.as_str() {
                "tone" | "outline" => token(v, TONES),
                "gap" | "size" => token(v, SIZES),
                "style" => token(v, TEXT_STYLES),
                "align" => token(v, ALIGNS),
                "kind" if p.name == "spark" => token(v, SPARK_KINDS),
                "kind" => token(v, CHART_KINDS),
                "url" => url_error(v),
                "values" | "trend" => numbers(v),
                "tones" => (!v.as_array().is_some_and(|r| r.iter().all(|t| token(t, TONES).is_none()))).then(|| format!("must be a list of tones ({})", TONES.join(", "))),
                "text" | "label" | "title" | "subtitle" | "detail" | "tooltip" | "unit" | "value" if p.name != "cell" && p.name != "meter" => {
                    (!is_texty(v)).then(|| format!("must be text or a number, got {}", short(v)))
                }
                "value" | "max" | "min" | "height" => (!v.is_number()).then(|| format!("must be a number, got {}", short(v))),
                "columns" if p.name == "grid" => (!v.as_u64().is_some_and(|n| (1..=24).contains(&n))).then(|| "must be a whole number from 1 to 24".to_string()),
                "columns" => table_columns(v),
                "rows" => table_rows(v),
                "items" => (!v.as_array().is_some_and(|r| r.iter().all(|i| i.get("label").is_some_and(is_texty) && i.get("value").is_some_and(Value::is_number))))
                    .then(|| "must be a list of `{label, value}` with a number value".to_string()),
                "x" => (!v.as_array().is_some_and(|r| r.iter().all(is_texty))).then(|| "must be a list of labels".to_string()),
                "series" => (!v.as_array().is_some_and(|r| {
                    r.iter().all(|s| s.get("values").and_then(Value::as_array).is_some_and(|vals| vals.iter().all(|x| x.is_number() || x.is_null())))
                }))
                .then(|| "must be a list of `{name, values: [numbers]}`".to_string()),
                "automation" | "table" | "key" => v.as_str().is_none_or(|s| s.is_empty()).then(|| "must be a non-empty name".to_string()),
                "options" => (!v.as_array().is_some_and(|r| r.iter().all(|o| o.get("label").is_some_and(is_texty) && o.get("value").is_some())))
                    .then(|| "must be a list of `{label, value}`".to_string()),
                "open" | "wrap" | "stacked" => (!v.is_boolean()).then(|| "must be true or false".to_string()),
                _ => None,
            };
            if let Some(m) = msg {
                self.err(path, format!("`{k}` {m}"));
            }
        }
        if p.name == "action" {
            if let Some(a) = node.get("automation").and_then(Value::as_str) {
                if !is_valid_name(a) {
                    self.err(path, format!("`automation` `{a}` is not an automation name"));
                }
            }
        }
        if p.name == "chart" && matches!(node.get("kind").and_then(Value::as_str), Some("pie" | "donut")) {
            if node.get("series").and_then(Value::as_array).is_some_and(|s| s.len() != 1) {
                self.err(path, "pie and donut charts take exactly one series");
            }
            if node.get("stacked").is_some() {
                self.err(path, "`stacked` is for bar and line charts");
            }
        }
        if let (Some(lo), Some(hi)) = (node.get("min").and_then(Value::as_f64), node.get("max").and_then(Value::as_f64)) {
            if lo >= hi {
                self.err(path, "`min` must be less than `max`");
            }
        }
        if p.name == "cell" || p.name == "meter" {
            if let Some(v) = node.get("value").filter(|v| !v.is_number()) {
                self.err(path, format!("`value` must be a number, got {}", short(v)));
            }
            if let Some(v) = node.get("label").filter(|v| !is_texty(v)) {
                self.err(path, format!("`label` must be text, got {}", short(v)));
            }
        }
    }
}

fn is_texty(v: &Value) -> bool {
    v.is_string() || v.is_number()
}

fn token(v: &Value, allowed: &[&str]) -> Option<String> {
    match v.as_str() {
        Some(s) if allowed.contains(&s) => None,
        _ => Some(format!("must be one of {}, got {}", allowed.join(", "), short(v))),
    }
}

fn url_error(v: &Value) -> Option<String> {
    match v.as_str() {
        Some(u) if is_safe_url(u) => None,
        _ => Some(format!("must be a link starting with {}, got {}", URL_SCHEMES.join(", "), short(v))),
    }
}

/// Whether `u` is a link the app may open: https, http or mailto, nothing else.
pub fn is_safe_url(u: &str) -> bool {
    let lower = u.trim().to_ascii_lowercase();
    URL_SCHEMES.iter().any(|s| lower.starts_with(s) && lower.len() > s.len()) && !u.chars().any(char::is_whitespace)
}

fn numbers(v: &Value) -> Option<String> {
    (!v.as_array().is_some_and(|r| r.iter().all(|x| x.is_number() || x.is_null()))).then(|| "must be a list of numbers".to_string())
}

/// Rows are objects; a cell is a scalar, `{text, url?, tone?}` or `{spark, tone?}`.
fn table_rows(v: &Value) -> Option<String> {
    let Some(rows) = v.as_array() else { return Some("must be a list of objects".into()) };
    for (i, r) in rows.iter().enumerate() {
        let Some(r) = r.as_object() else { return Some("must be a list of objects".into()) };
        for (k, c) in r {
            if k.starts_with('_') {
                continue;
            }
            let Some(o) = c.as_object() else { continue };
            let bad = |m: String| Some(format!("row {i}, `{k}`: {m}"));
            for f in o.keys() {
                if !["text", "url", "tone", "spark"].contains(&f.as_str()) {
                    return bad(format!("unknown cell field `{f}`; a cell is text, a number, `{{text, url?, tone?}}` or `{{spark, tone?}}`"));
                }
            }
            match (o.get("text"), o.get("spark")) {
                (Some(t), None) if is_texty(t) => {}
                (None, Some(sp)) => {
                    if let Some(m) = numbers(sp) {
                        return bad(format!("`spark` {m}"));
                    }
                    if o.contains_key("url") {
                        return bad("a spark cell can't have a `url`".into());
                    }
                }
                _ => return bad("a cell object needs `text` (text or a number) or `spark`, not both".into()),
            }
            if let Some(m) = o.get("url").and_then(url_error) {
                return bad(format!("`url` {m}"));
            }
            if let Some(m) = o.get("tone").and_then(|t| token(t, TONES)) {
                return bad(format!("`tone` {m}"));
            }
        }
    }
    None
}

fn table_columns(v: &Value) -> Option<String> {
    let Some(cols) = v.as_array() else { return Some("must be a list of `{key, label}`".into()) };
    for c in cols {
        if !c.get("key").is_some_and(Value::is_string) {
            return Some("every column needs a `key`".into());
        }
        if let Some(a) = c.get("align") {
            if let Some(m) = token(a, ALIGNS) {
                return Some(format!("column align {m}"));
            }
        }
        if let Some(s) = c.get("style") {
            if let Some(m) = token(s, TEXT_STYLES) {
                return Some(format!("column style {m}"));
            }
        }
    }
    None
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 60 {
        format!("{}…", &s[..s.char_indices().nth(57).map(|(i, _)| i).unwrap_or(s.len())])
    } else {
        s
    }
}

/// Expand and validate a draft. Errors list every problem with its path.
pub fn build(paths: &Paths, automation: &str, run_id: &str, draft: Draft) -> std::result::Result<Snapshot, Vec<String>> {
    build_with(paths, automation, run_id, draft, BTreeMap::new())
}

fn build_with(paths: &Paths, automation: &str, run_id: &str, draft: Draft, fallback: BTreeMap<String, String>) -> std::result::Result<Snapshot, Vec<String>> {
    let mut errors = vec![];
    let source = SnapshotSource { body: draft.body.clone(), suggestions: draft.suggestions.clone() };
    if draft.title.trim().is_empty() {
        errors.push("title: must not be empty".to_string());
    }
    for name in draft.components.keys() {
        if let Err(e) = check_component_name(name) {
            errors.push(format!("components.{name}: {e}"));
        }
    }
    let library_dir = paths.components_dir();
    let mut x = Expander::new(&library_dir, draft.components);
    x.fallback = fallback;
    let body = x.expand_all(&draft.body, "body");
    errors.extend(std::mem::take(&mut x.errors));
    if body.is_empty() && errors.is_empty() {
        errors.push("body: is empty".to_string());
    }
    let mut picks = vec![];
    find_type(&body, "lookup_pick", "body", &mut picks);
    for p in picks {
        errors.push(format!("{p}: lookup_pick goes in `suggestions`, not in the body"));
    }
    let suggestions = x.expand_all(&draft.suggestions, "suggestions");
    for (i, n) in suggestions.iter().enumerate() {
        if n["type"] != "lookup_pick" {
            errors.push(format!("suggestions[{i}]: must be a lookup_pick, got {}", n["type"]));
        }
    }
    errors.extend(std::mem::take(&mut x.errors));
    let snap = Snapshot {
        version: VERSION,
        automation: automation.to_string(),
        run_id: run_id.to_string(),
        created_at: chrono::Local::now().to_rfc3339(),
        title: draft.title.trim().to_string(),
        summary: draft.summary.filter(|s| !s.trim().is_empty()),
        body,
        components: x.used,
        suggestions,
        source: Some(source),
        rerendered_at: None,
    };
    if errors.is_empty() {
        let size = serde_json::to_string(&snap).map(|s| s.len()).unwrap_or(0);
        if size > MAX_SNAPSHOT_BYTES {
            errors.push(format!("the snapshot is {} KB; the limit is {} KB", size / 1024, MAX_SNAPSHOT_BYTES / 1024));
        }
    }
    if errors.is_empty() {
        Ok(snap)
    } else {
        Err(errors)
    }
}

/// Paths of every node of type `kind` under `nodes`.
fn find_type(nodes: &[Value], kind: &str, path: &str, out: &mut Vec<String>) {
    for (i, n) in nodes.iter().enumerate() {
        let here = format!("{path}[{i}]");
        if n["type"] == kind {
            out.push(here.clone());
        }
        if let Some(c) = n["children"].as_array() {
            find_type(c, kind, &format!("{here}.children"), out);
        }
        if let Some(tabs) = n["tabs"].as_array() {
            for (j, t) in tabs.iter().enumerate() {
                if let Some(c) = t["children"].as_array() {
                    find_type(c, kind, &format!("{here}.tabs[{j}].children"), out);
                }
            }
        }
    }
}

/// Validate a draft and save it as the run's draft snapshot.
pub fn publish(paths: &Paths, automation: &str, run_id: &str, draft: Draft) -> std::result::Result<Snapshot, Vec<String>> {
    let snap = build(paths, automation, run_id, draft)?;
    match write_atomic(&draft_file(paths, automation, run_id), &snap) {
        Ok(()) => Ok(snap),
        Err(e) => Err(vec![format!("saving the snapshot failed: {e:#}")]),
    }
}

/// Render one component with sample props, for testing it.
pub fn render_component(library_dir: &Path, name: &str, source: Option<&str>, props: Value) -> std::result::Result<Vec<Value>, Vec<String>> {
    let mut local = BTreeMap::new();
    if let Some(s) = source {
        local.insert(name.to_string(), s.to_string());
    }
    let mut node = match props {
        Value::Object(m) => m,
        Value::Null => Map::new(),
        other => return Err(vec![format!("props must be an object, got {}", short(&other))]),
    };
    node.insert("type".into(), Value::String(name.into()));
    let mut x = Expander::new(library_dir, local);
    let out = x.expand_all(&[Value::Object(node)], name);
    if x.errors.is_empty() {
        Ok(out)
    } else {
        Err(x.errors)
    }
}

/// A plain-text outline of nodes, so a run can check its layout.
pub fn outline(nodes: &[Value]) -> String {
    let mut s = String::new();
    for n in nodes {
        outline_node(n, 0, &mut s);
    }
    s
}

fn outline_node(n: &Value, depth: usize, s: &mut String) {
    let ty = n["type"].as_str().unwrap_or("?");
    let label = ["title", "text", "label", "value"]
        .iter()
        .filter_map(|k| n.get(*k))
        .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
        .map(|t| {
            let first = t.lines().next().unwrap_or("");
            let cut: String = first.chars().take(60).collect();
            if cut.len() < t.len() { format!("{cut}…") } else { cut }
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let extra = match ty {
        "table" => format!(" ({} rows)", n["rows"].as_array().map_or(0, Vec::len)),
        "bars" => format!(" ({} items)", n["items"].as_array().map_or(0, Vec::len)),
        "chart" => format!(" ({} points × {} series)", n["x"].as_array().map_or(0, Vec::len), n["series"].as_array().map_or(0, Vec::len)),
        _ => String::new(),
    };
    s.push_str(&format!("{}{ty}{}{extra}\n", "  ".repeat(depth), if label.is_empty() { String::new() } else { format!(" {label}") }));
    // Collapse long runs of identical siblings (heatmap cells).
    if let Some(children) = n["children"].as_array() {
        let mut i = 0;
        while i < children.len() {
            let ty = children[i]["type"].as_str();
            let mut j = i + 1;
            while j < children.len() && children[j]["type"].as_str() == ty && ty == Some("cell") {
                j += 1;
            }
            if j - i > 3 {
                s.push_str(&format!("{}cell × {}\n", "  ".repeat(depth + 1), j - i));
            } else {
                for c in &children[i..j] {
                    outline_node(c, depth + 1, s);
                }
            }
            i = j;
        }
    }
    if let Some(tabs) = n["tabs"].as_array() {
        for t in tabs {
            s.push_str(&format!("{}tab {}\n", "  ".repeat(depth + 1), t["label"].as_str().unwrap_or("?")));
            for c in t["children"].as_array().into_iter().flatten() {
                outline_node(c, depth + 2, s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths() -> (tempfile::TempDir, Paths) {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::new(d.path().join("config"), d.path().join("root"));
        p.ensure().unwrap();
        (d, p)
    }

    const HEAT: &str = r#"// Hours as a row of heatmap cells
fn render(props) {
    let cells = [];
    for m in props.minutes {
        cells.push(#{ type: "cell", value: m / 60.0, tone: "accent" });
    }
    #{ type: "row", gap: "xs", children: cells }
}
"#;

    #[test]
    fn expands_local_and_library_components() {
        let (_d, p) = paths();
        write_library(&p.components_dir(), "kpi", "// KPI\nfn render(props) { #{ type: \"stat\", label: props.label, value: props.n } }").unwrap();
        let draft = Draft {
            title: "Week 49".into(),
            summary: None,
            body: vec![json!({ "type": "card", "title": "Hours", "children": [
                { "type": "kpi", "label": "Total", "n": 31.5 },
                { "type": "heat", "minutes": [0, 30, 60] }
            ]})],
            components: [("heat".to_string(), HEAT.to_string())].into(),
            ..Default::default()
        };
        let snap = publish(&p, "weekly", "261208-090000-aaaa", draft).unwrap();
        let card = &snap.body[0];
        assert_eq!(card["children"][0]["type"], "stat");
        assert_eq!(card["children"][1]["children"][2]["value"], 1.0);
        assert_eq!(snap.components["kpi"].origin, "library");
        assert_eq!(snap.components["heat"].origin, "local");

        // Not visible until the run succeeds.
        assert!(snapshot_ids(&p, "weekly").is_empty());
        assert!(finalize(&p, "weekly", "261208-090000-aaaa").unwrap());
        assert_eq!(snapshot_ids(&p, "weekly"), ["261208-090000-aaaa"]);
        // A later library change doesn't touch the stored snapshot.
        write_library(&p.components_dir(), "kpi", "fn render(props) { #{ type: \"text\", text: \"changed\" } }").unwrap();
        let back = load(&p, "weekly", "261208-090000-aaaa").unwrap();
        assert_eq!(back.body[0]["children"][0]["type"], "stat");
        assert!(previous(&p, "weekly", Some("261215-090000-bbbb")).is_some());
        assert!(previous(&p, "weekly", Some("261208-090000-aaaa")).is_none());
    }

    #[test]
    fn reports_every_problem_with_its_path() {
        let (_d, p) = paths();
        let draft = Draft {
            title: "x".into(),
            body: vec![
                json!({ "type": "text", "text": "hi", "colour": "#f00" }),
                json!({ "type": "stat", "label": "n", "value": 1, "tone": "red" }),
                json!({ "type": "nope" }),
                json!({ "type": "column", "children": [{ "type": "badge" }] }),
            ],
            ..Default::default()
        };
        let errors = build(&p, "a", "r", draft).unwrap_err();
        let all = errors.join("\n");
        assert!(all.contains("body[0] (text): unknown field `colour`"), "{all}");
        assert!(all.contains("body[1] (stat): `tone` must be one of"), "{all}");
        assert!(all.contains("body[2] (nope): unknown type `nope`"), "{all}");
        assert!(all.contains("body[3] (column).children[0] (badge): missing `text`"), "{all}");
    }

    #[test]
    fn lookup_picks_go_in_suggestions() {
        let (_d, p) = paths();
        let pick = json!({ "type": "lookup_pick", "table": "links", "key": "repo", "options": [] });
        let draft = Draft { title: "x".into(), body: vec![json!({ "type": "card", "children": [pick.clone()] })], ..Default::default() };
        let all = build(&p, "a", "r", draft).unwrap_err().join("\n");
        assert!(all.contains("body[0].children[0]: lookup_pick goes in `suggestions`"), "{all}");
        let draft = Draft { title: "x".into(), body: vec![json!({ "type": "text", "text": "hi" })], suggestions: vec![pick, json!({ "type": "text", "text": "no" })], ..Default::default() };
        let all = build(&p, "a", "r", draft).unwrap_err().join("\n");
        assert!(all.contains("suggestions[1]: must be a lookup_pick"), "{all}");
    }

    #[test]
    fn components_are_sandboxed_and_bounded() {
        let (_d, p) = paths();
        let looping = "fn render(props) { loop { } }";
        let errs = render_component(&p.components_dir(), "spin", Some(looping), json!({})).unwrap_err();
        assert!(errs[0].contains("render failed"), "{errs:?}");
        let import = "import \"std\" as s; fn render(props) { #{ type: \"divider\" } }";
        assert!(render_component(&p.components_dir(), "imp", Some(import), json!({})).is_err());
        let recursive = "fn render(props) { #{ type: \"me\" } }";
        let errs = render_component(&p.components_dir(), "me", Some(recursive), json!({})).unwrap_err();
        assert!(errs.join(" ").contains("deeper"), "{errs:?}");
        assert!(write_library(&p.components_dir(), "text", "fn render(p) { () }").is_err());
        assert!(write_library(&p.components_dir(), "bad", "fn draw(p) { () }").is_err());
    }

    #[test]
    fn links_markdown_sparks_and_charts() {
        let (_d, p) = paths();
        let ok = Draft {
            title: "x".into(),
            body: vec![
                json!({ "type": "link", "text": "PR #12", "url": "https://github.com/a/b/pull/12" }),
                json!({ "type": "text", "text": "mail", "url": "mailto:me@example.com" }),
                json!({ "type": "markdown", "text": "# Hi\n- **one** [two](https://x.y)" }),
                json!({ "type": "stat", "label": "Hours", "value": 31, "trend": [1, 2, null, 4], "url": "https://x.y" }),
                json!({ "type": "spark", "values": [1, 3, 2], "kind": "bar", "tone": "c2", "min": 0 }),
                json!({ "type": "chart", "x": ["a", "b"], "series": [{ "name": "s", "values": [1, 2] }, { "name": "t", "values": [3, 4] }], "stacked": true, "min": 0, "max": 10 }),
                json!({ "type": "chart", "kind": "donut", "x": ["a", "b"], "series": [{ "name": "s", "values": [1, 2] }], "tones": ["c1", "warn"] }),
                json!({ "type": "table", "columns": [{ "key": "pr" }, { "key": "trend" }], "rows": [
                    { "pr": { "text": "#12", "url": "https://x.y/12", "tone": "good" }, "trend": { "spark": [1, 2, 3] }, "_tone": "warn" },
                    { "pr": "plain", "trend": 3 }
                ]}),
            ],
            ..Default::default()
        };
        build(&p, "a", "r", ok).unwrap();

        let bad = Draft {
            title: "x".into(),
            body: vec![
                json!({ "type": "link", "text": "x", "url": "javascript:alert(1)" }),
                json!({ "type": "link", "text": "x", "url": "file:///etc/passwd" }),
                json!({ "type": "chart", "kind": "pie", "x": ["a"], "series": [{ "values": [1] }, { "values": [2] }] }),
                json!({ "type": "chart", "x": ["a"], "series": [{ "values": [1] }], "min": 5, "max": 1 }),
                json!({ "type": "spark", "values": ["a"], "kind": "pie" }),
                json!({ "type": "table", "columns": [{ "key": "a" }], "rows": [{ "a": { "text": "x", "url": "ftp://x" } }] }),
                json!({ "type": "table", "columns": [{ "key": "a" }], "rows": [{ "a": { "label": "x" } }] }),
                json!({ "type": "chart", "x": ["a"], "series": [{ "values": [1] }], "tones": ["red"] }),
            ],
            ..Default::default()
        };
        let all = build(&p, "a", "r", bad).unwrap_err().join("\n");
        assert!(all.contains("body[0] (link): `url` must be a link"), "{all}");
        assert!(all.contains("body[1] (link): `url` must be a link"), "{all}");
        assert!(all.contains("body[2] (chart): pie and donut charts take exactly one series"), "{all}");
        assert!(all.contains("body[3] (chart): `min` must be less than `max`"), "{all}");
        assert!(all.contains("body[4] (spark): `values` must be a list of numbers"), "{all}");
        assert!(all.contains("body[4] (spark): `kind` must be one of line, bar"), "{all}");
        assert!(all.contains("body[5] (table): `rows` row 0, `a`: `url`"), "{all}");
        assert!(all.contains("body[6] (table): `rows` row 0, `a`: unknown cell field `label`"), "{all}");
        assert!(all.contains("body[7] (chart): `tones` must be a list of tones"), "{all}");
    }

    #[test]
    fn rerender_remove_and_prune() {
        let (_d, p) = paths();
        write_library(&p.components_dir(), "kpi", "fn render(props) { #{ type: \"stat\", label: props.label, value: props.n } }").unwrap();
        for id in ["261201-090000-aaaa", "261208-090000-bbbb", "261215-090000-cccc"] {
            let draft = Draft {
                title: format!("Week {id}"),
                body: vec![json!({ "type": "kpi", "label": "Hours", "n": 3 }), json!({ "type": "heat", "minutes": [30] })],
                components: [("heat".to_string(), HEAT.to_string())].into(),
                ..Default::default()
            };
            publish(&p, "weekly", id, draft).unwrap();
            assert!(finalize(&p, "weekly", id).unwrap());
        }

        // Re-render picks up today's library; local components stay as written.
        write_library(&p.components_dir(), "kpi", "fn render(props) { #{ type: \"text\", text: props.label } }").unwrap();
        let before = load(&p, "weekly", "261215-090000-cccc").unwrap();
        let snap = rerender(&p, "weekly", "261215-090000-cccc").unwrap();
        assert_eq!(snap.body[0]["type"], "text");
        assert_eq!(snap.body[1]["children"][0]["type"], "cell");
        assert_eq!(snap.created_at, before.created_at);
        assert!(snap.rerendered_at.is_some());
        assert_eq!(load(&p, "weekly", "261215-090000-cccc").unwrap().body[0]["type"], "text");

        // A component removed from the library falls back to the stored copy.
        remove_library(&p.components_dir(), "kpi").unwrap();
        let snap = rerender(&p, "weekly", "261208-090000-bbbb").unwrap();
        assert_eq!(snap.body[0]["type"], "stat");
        assert_eq!(snap.components["kpi"].origin, "library");

        // A snapshot without source can't be re-rendered.
        let mut old = load(&p, "weekly", "261201-090000-aaaa").unwrap();
        old.source = None;
        write_atomic(&snapshot_file(&p, "weekly", "261201-090000-aaaa"), &old).unwrap();
        assert!(rerender(&p, "weekly", "261201-090000-aaaa").unwrap_err()[0].contains("can't be re-rendered"));

        remove_snapshot(&p, "weekly", "261208-090000-bbbb").unwrap();
        assert!(remove_snapshot(&p, "weekly", "261208-090000-bbbb").is_err());
        assert!(remove_snapshot(&p, "weekly", "../x").is_err());
        assert_eq!(snapshot_ids(&p, "weekly"), ["261215-090000-cccc", "261201-090000-aaaa"]);

        assert_eq!(prune(&p, "weekly", 1).unwrap(), ["261201-090000-aaaa"]);
        assert_eq!(snapshot_ids(&p, "weekly"), ["261215-090000-cccc"]);
    }

    #[test]
    fn tone_colors() {
        assert_eq!(parse_tone_color("#1ed760").unwrap(), (0x1ed760, 0x1ed760));
        assert_eq!(parse_tone_color("#52525b/#A1A1AA").unwrap(), (0x52525b, 0xa1a1aa));
        assert!(parse_tone_color("red").is_err());
        assert!(parse_tone_color("#12345").is_err());
        let ok: BTreeMap<String, String> = [("c1".to_string(), "#112233".to_string())].into();
        assert!(check_tone_colors(&ok).is_ok());
        let bad: BTreeMap<String, String> = [("purple".to_string(), "#112233".to_string())].into();
        assert!(check_tone_colors(&bad).is_err());
    }

    #[test]
    fn safe_urls() {
        assert!(is_safe_url("https://github.com/x"));
        assert!(is_safe_url("HTTP://x.y"));
        assert!(!is_safe_url("https://"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("https://x.y/a b"));
    }

    #[test]
    fn outline_collapses_cells() {
        let nodes = vec![json!({ "type": "row", "children": (0..24).map(|_| json!({ "type": "cell", "value": 0.5 })).collect::<Vec<_>>() })];
        assert_eq!(outline(&nodes), "row\n  cell × 24\n");
    }
}
