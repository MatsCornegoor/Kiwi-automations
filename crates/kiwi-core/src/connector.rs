//! Connector discovery, manifests and the stdio JSON protocol host side.

use crate::config::is_valid_name;
use anyhow::{anyhow, bail, Context, Result};
use kiwi_connector_sdk::{
    ActRequest, Choice, ChoicesRequest, EnrichRequest, FetchRequest, Item, Page, Request, Response, RunInfo, PROTOCOL_VERSION,
};
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Protocol version floor.
    #[serde(default = "default_sdk")]
    pub sdk: String,
    /// Executable: relative to the connector dir, or a bare name looked up next to
    /// the kiwi binary and on PATH.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub provides: Provides,
    #[serde(default)]
    pub network: Network,
    /// Settings shown as a form in the app; stored in `[connectors.<id>]`.
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Item fields automations can map to projects, e.g. Todoist's
    /// `project_id`. With `choices = true` the connector lists their values.
    #[serde(default)]
    pub item_fields: Vec<ItemField>,
    /// Details per source (`[sources.<name>]`): its query fields, whether it
    /// supports `enrich`.
    #[serde(default)]
    pub sources: BTreeMap<String, SourceInfo>,
    /// Details per action (`[actions.<name>]`): its args.
    #[serde(default)]
    pub actions: BTreeMap<String, ActionInfo>,
    /// Ready-made actions (`[[presets]]`) the app offers as switches, e.g.
    /// "comment the pull request link when the run succeeds".
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// Seconds before a call is killed.
    #[serde(default = "default_timeout")]
    pub timeout: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provides {
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    /// The connector ships an `mcp.json` with MCP servers for Claude.
    #[serde(default)]
    pub mcp: bool,
}

/// One field of a connector's settings form.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub key: String,
    #[serde(default)]
    pub label: Option<String>,
    /// `text` (default), `secret`, `url`, `number` or `bool`.
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Query fields, shown as a form in the app and checked when an
    /// automation is saved. Undeclared keys are still passed through.
    #[serde(default)]
    pub fields: Vec<Field>,
    /// The connector answers `enrich` for items of this source.
    #[serde(default)]
    pub enrich: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionInfo {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// The field a plain string means: `github.comment: "Done"` is
    /// `{ body: "Done" }` when this is `body`.
    #[serde(default)]
    pub text_arg: Option<String>,
}

/// A declared query field or action arg.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub key: String,
    #[serde(default)]
    pub label: Option<String>,
    /// `text` (default), `textarea`, `number`, `bool`, `select` or `multi`.
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<Value>,
    /// Fixed options for `select` / `multi`.
    #[serde(default)]
    pub options: Vec<Choice>,
    /// The connector lists options with `choices` (context
    /// `source.<name>` / `action.<name>`).
    #[serde(default)]
    pub choices: bool,
    /// Other fields whose values the choices depend on (sent as `values`).
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Shown in the app's automation editor. The rest are set in the
    /// automation file (or through the kiwi MCP).
    #[serde(default)]
    pub primary: bool,
}

/// A ready-made action: one of the connector's actions with fixed args, for
/// one moment of a run. Turning it on adds `<id>.<action>: <args>` to that
/// list in the automation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    /// `start`, `success` or `failure`.
    pub when: String,
    pub action: String,
    #[serde(default)]
    pub args: Value,
}

pub const PRESET_WHEN: &[&str] = &["start", "success", "failure"];

pub const FIELD_KINDS: &[&str] = &["text", "textarea", "number", "bool", "select", "multi"];

impl Field {
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.key)
    }
}

/// Problems with values for declared fields: `errors` (missing required
/// values, wrong types) and `warnings` (undeclared keys, unknown options).
/// Strings with `{{` are templates and pass any type check.
#[derive(Debug, Default, PartialEq)]
pub struct Check {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn check_values(fields: &[Field], values: &Value) -> Check {
    let mut c = Check::default();
    if fields.is_empty() {
        return c;
    }
    let empty = Map::new();
    let obj = values.as_object().unwrap_or(&empty);
    for f in fields {
        let v = obj.get(&f.key).filter(|v| !v.is_null() && v.as_str() != Some(""));
        let Some(v) = v else {
            if f.required && f.default.is_none() {
                c.errors.push(format!("`{}` is required", f.key));
            }
            continue;
        };
        if v.as_str().is_some_and(|s| s.contains("{{")) {
            continue;
        }
        let ok = match f.kind.as_str() {
            "number" => v.is_number() || v.as_str().is_some_and(|s| s.trim().parse::<f64>().is_ok()),
            "bool" => v.is_boolean(),
            "multi" => v.is_array() || v.is_string(),
            _ => v.is_string() || v.is_number(),
        };
        if !ok {
            c.errors.push(format!("`{}` should be {}", f.key, match f.kind.as_str() {
                "number" => "a number",
                "bool" => "true or false",
                "multi" => "a list",
                _ => "text",
            }));
            continue;
        }
        if !f.options.is_empty() && !f.choices {
            let given: Vec<String> = match v {
                Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect(),
                Value::String(s) => vec![s.clone()],
                x => vec![x.to_string()],
            };
            for g in given {
                if !f.options.iter().any(|o| o.value == g) {
                    c.warnings.push(format!(
                        "`{}` is `{g}`, not one of: {}",
                        f.key,
                        f.options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>().join(", ")
                    ));
                }
            }
        }
    }
    for k in obj.keys() {
        if !fields.iter().any(|f| &f.key == k) {
            c.warnings.push(format!("`{k}` isn't a declared field (passed through as is)"));
        }
    }
    c
}

/// Check an automation's trigger query and action args against what its
/// connectors declare. Connectors that aren't installed are skipped (that's
/// reported elsewhere).
pub fn check_automation(a: &crate::Automation, reg: &Registry) -> Check {
    let mut out = Check::default();
    fn add(out: &mut Check, place: String, c: Check) {
        out.errors.extend(c.errors.into_iter().map(|e| format!("{place}: {e}")));
        out.warnings.extend(c.warnings.into_iter().map(|w| format!("{place}: {w}")));
    }
    if let Some((cid, source)) = a.source() {
        if let Some(c) = reg.get(cid) {
            let q = if a.meta.trigger.query.is_null() { Value::Object(Map::new()) } else { a.meta.trigger.query.clone() };
            add(&mut out, format!("trigger.query ({cid}.{source})"), check_values(c.fields(&format!("source.{source}")), &q));
        }
    }
    let lists = [("on_start", a.on_start()), ("on_success", a.on_success()), ("on_failure", a.on_failure())];
    for (key, list) in lists {
        for spec in list.unwrap_or_default() {
            let Some(c) = reg.get(&spec.connector) else { continue };
            if !c.manifest.provides.actions.contains(&spec.action) {
                out.errors.push(format!("{key}: `{}` has no action `{}` (has: {})", spec.connector, spec.action, c.manifest.provides.actions.join(", ")));
                continue;
            }
            let info = c.manifest.actions.get(&spec.action);
            let args = match (&spec.args, info.and_then(|i| i.text_arg.as_deref())) {
                (Value::String(s), Some(k)) => serde_json::json!({ k: s }),
                (Value::String(_), None) => continue, // the connector reads plain text itself
                (Value::Null, _) => Value::Object(Map::new()),
                (v, _) => v.clone(),
            };
            add(&mut out, format!("{key} {}.{}", spec.connector, spec.action), check_values(c.fields(&format!("action.{}", spec.action)), &args));
        }
    }
    out
}

/// An item field automations can route on (see [`Manifest::item_fields`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemField {
    /// The field in `item.<key>`.
    pub key: String,
    /// What to call it in the app, e.g. "Todoist project".
    #[serde(default)]
    pub label: Option<String>,
    /// The connector answers `choices` calls for this field.
    #[serde(default)]
    pub choices: bool,
}

impl ItemField {
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.key)
    }
}

fn default_kind() -> String {
    "text".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

fn default_version() -> String {
    "0.0.0".into()
}
fn default_sdk() -> String {
    "1".into()
}
fn default_timeout() -> u64 {
    60
}

#[derive(Debug, Clone)]
pub struct Connector {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Connector {
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join("connector.toml");
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let manifest: Manifest = toml::from_str(&text).with_context(|| format!("parsing {}", file.display()))?;
        if !is_valid_name(&manifest.id) {
            bail!("connector id `{}` may only contain letters, digits, `-` and `_`", manifest.id);
        }
        if manifest.id == crate::scripts::PREFIX {
            bail!("the connector id `{}` is reserved for script actions", manifest.id);
        }
        let sdk: u32 = manifest.sdk.parse().map_err(|_| anyhow!("invalid sdk version `{}`", manifest.sdk))?;
        for name in manifest.sources.keys() {
            if !manifest.provides.sources.contains(name) {
                bail!("[sources.{name}] describes a source that isn't in provides.sources");
            }
        }
        for name in manifest.actions.keys() {
            if !manifest.provides.actions.contains(name) {
                bail!("[actions.{name}] describes an action that isn't in provides.actions");
            }
        }
        let all_fields = manifest
            .sources
            .iter()
            .flat_map(|(n, s)| s.fields.iter().map(move |f| (format!("sources.{n}"), f)))
            .chain(manifest.actions.iter().flat_map(|(n, a)| a.fields.iter().map(move |f| (format!("actions.{n}"), f))));
        for (place, f) in all_fields {
            if !FIELD_KINDS.contains(&f.kind.as_str()) {
                bail!("[{place}] field `{}` has kind `{}`; use one of {}", f.key, f.kind, FIELD_KINDS.join(", "));
            }
        }
        for p in &manifest.presets {
            if !PRESET_WHEN.contains(&p.when.as_str()) {
                bail!("[[presets]] `{}` has when = `{}`; use one of {}", p.label, p.when, PRESET_WHEN.join(", "));
            }
            if !manifest.provides.actions.contains(&p.action) {
                bail!("[[presets]] `{}` uses action `{}`, which isn't in provides.actions", p.label, p.action);
            }
        }
        if sdk > PROTOCOL_VERSION {
            bail!("connector `{}` needs protocol {sdk}, this kiwi speaks {PROTOCOL_VERSION}", manifest.id);
        }
        Ok(Self { dir: dir.to_path_buf(), manifest })
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn skill_dir(&self, skill: &str) -> PathBuf {
        self.dir.join("skills").join(skill)
    }

    pub fn mcp_file(&self) -> Option<PathBuf> {
        let f = self.dir.join("mcp.json");
        (self.manifest.provides.mcp && f.exists()).then_some(f)
    }

    /// Resolve the executable.
    pub fn command_path(&self) -> Result<PathBuf> {
        let cmd = &self.manifest.command;
        let local = self.dir.join(cmd);
        if local.is_file() {
            return Ok(local);
        }
        if cmd.contains('/') {
            bail!("connector `{}`: command `{}` not found (build it first?)", self.id(), local.display());
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(cmd);
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
        if let Some(found) = which(cmd) {
            return Ok(found);
        }
        bail!("connector `{}`: command `{cmd}` not found next to kiwi or on PATH", self.id())
    }

    fn call(&self, req: &Request) -> Result<Response> {
        let exe = self.command_path()?;
        let mut child = Command::new(&exe)
            .args(&self.manifest.args)
            .current_dir(&self.dir)
            .env("KIWI_CONNECTOR_DIR", &self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting connector `{}` ({})", self.id(), exe.display()))?;
        {
            let mut stdin = child.stdin.take().context("connector stdin")?;
            serde_json::to_writer(&mut stdin, req)?;
            stdin.write_all(b"\n")?;
        }
        let mut stdout = child.stdout.take().context("connector stdout")?;
        let mut stderr = child.stderr.take().context("connector stderr")?;
        let out_thread = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stdout.read_to_string(&mut s);
            s
        });
        let err_thread = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let status = match child.wait_timeout(Duration::from_secs(self.manifest.timeout))? {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("connector `{}` timed out after {}s", self.id(), self.manifest.timeout);
            }
        };
        let out = out_thread.join().unwrap_or_default();
        let err = err_thread.join().unwrap_or_default();
        if !err.trim().is_empty() {
            tracing::debug!(connector = self.id(), "stderr: {}", err.trim());
        }
        let line = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        if line.is_empty() {
            bail!(
                "connector `{}` exited with {status} without a response{}",
                self.id(),
                if err.trim().is_empty() { String::new() } else { format!(": {}", err.trim()) }
            );
        }
        let resp: Response = serde_json::from_str(line)
            .with_context(|| format!("connector `{}` returned invalid JSON: {line}", self.id()))?;
        if !resp.ok {
            bail!("connector `{}`: {}", self.id(), resp.error.unwrap_or_else(|| "unknown error".into()));
        }
        Ok(resp)
    }

    pub fn ping(&self) -> Result<u32> {
        Ok(self.call(&Request::Ping)?.protocol.unwrap_or(0))
    }

    pub fn fetch(&self, source: &str, query: &Value, config: Map<String, Value>) -> Result<Vec<Item>> {
        Ok(self.fetch_page(source, query, config, None)?.items)
    }

    /// Fetch with the cursor from the previous poll; returns the next cursor.
    pub fn fetch_page(&self, source: &str, query: &Value, config: Map<String, Value>, cursor: Option<String>) -> Result<Page> {
        if !self.manifest.provides.sources.iter().any(|s| s == source) {
            bail!("connector `{}` has no source `{source}` (has: {})", self.id(), self.manifest.provides.sources.join(", "));
        }
        let req = Request::Fetch(FetchRequest { source: source.into(), query: query.clone(), config, cursor });
        let resp = self.call(&req)?;
        Ok(Page { items: resp.items.unwrap_or_default(), cursor: resp.cursor })
    }

    /// Details for an item about to run, when the source supports `enrich`;
    /// otherwise the item as it is.
    pub fn enrich(&self, source: &str, item: Item, config: Map<String, Value>) -> Result<Item> {
        if !self.manifest.sources.get(source).is_some_and(|s| s.enrich) {
            return Ok(item);
        }
        let req = Request::Enrich(EnrichRequest { source: source.into(), item: item.clone(), config });
        // Enriching adds details; it can't change which item this is.
        let mut out = item;
        if let Some(e) = self.call(&req)?.item {
            out.fields.extend(e.fields);
        }
        Ok(out)
    }

    /// Fields declared for `source.<name>` or `action.<name>`.
    pub fn fields(&self, context: &str) -> &[Field] {
        match context.split_once('.') {
            Some(("source", n)) => self.manifest.sources.get(n).map(|s| s.fields.as_slice()).unwrap_or_default(),
            Some(("action", n)) => self.manifest.actions.get(n).map(|a| a.fields.as_slice()).unwrap_or_default(),
            _ => &[],
        }
    }

    /// The fields of `source.<name>` / `action.<name>` the app shows: those
    /// marked `primary`, or (when none is) the required ones, or the first two.
    pub fn primary_fields(&self, context: &str) -> Vec<Field> {
        let all = self.fields(context);
        let pick = |f: fn(&Field) -> bool| all.iter().filter(|x| f(x)).cloned().collect::<Vec<_>>();
        let primary = pick(|f| f.primary);
        if !primary.is_empty() {
            return primary;
        }
        let required = pick(|f| f.required);
        if !required.is_empty() {
            return required;
        }
        all.iter().take(2).cloned().collect()
    }

    /// Options for a declared source/action field with `choices = true`.
    pub fn field_choices(&self, context: &str, field: &str, values: Map<String, Value>, config: Map<String, Value>) -> Result<Vec<Choice>> {
        if !self.fields(context).iter().any(|f| f.key == field && f.choices) {
            bail!("connector `{}` doesn't list values for `{field}` in {context}", self.id());
        }
        let req = Request::Choices(ChoicesRequest { field: field.into(), context: Some(context.into()), values, config });
        Ok(self.call(&req)?.choices.unwrap_or_default())
    }

    /// Possible values of an item field declared with `choices = true`.
    pub fn choices(&self, field: &str, config: Map<String, Value>) -> Result<Vec<Choice>> {
        if !self.manifest.item_fields.iter().any(|f| f.key == field && f.choices) {
            bail!("connector `{}` doesn't list values for `{field}`", self.id());
        }
        let req = Request::Choices(ChoicesRequest { field: field.into(), context: None, values: Map::new(), config });
        Ok(self.call(&req)?.choices.unwrap_or_default())
    }

    pub fn act(
        &self,
        action: &str,
        item: Option<Item>,
        run: RunInfo,
        args: Value,
        config: Map<String, Value>,
    ) -> Result<Value> {
        if !self.manifest.provides.actions.iter().any(|s| s == action) {
            bail!("connector `{}` has no action `{action}` (has: {})", self.id(), self.manifest.provides.actions.join(", "));
        }
        let req = Request::Act(ActRequest { action: action.into(), item, run, args, config });
        Ok(self.call(&req)?.result.unwrap_or(Value::Null))
    }
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// All connectors in the connectors folder.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub connectors: Vec<Connector>,
    pub errors: Vec<(PathBuf, String)>,
}

impl Registry {
    pub fn load(dir: &Path) -> Self {
        let mut reg = Registry::default();
        let Ok(entries) = std::fs::read_dir(dir) else { return reg };
        let mut dirs: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for d in dirs {
            if !d.join("connector.toml").exists() {
                continue;
            }
            match Connector::load(&d) {
                Ok(p) => {
                    if reg.get(p.id()).is_some() {
                        reg.errors.push((d, format!("duplicate connector id `{}`", p.id())));
                    } else {
                        reg.connectors.push(p)
                    }
                }
                Err(e) => reg.errors.push((d, format!("{e:#}"))),
            }
        }
        reg
    }

    pub fn get(&self, id: &str) -> Option<&Connector> {
        self.connectors.iter().find(|p| p.id() == id)
    }

    pub fn require(&self, id: &str) -> Result<&Connector> {
        self.get(id).with_context(|| format!("connector `{id}` is not installed (see `kiwi connector list`)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &str, kind: &str) -> Field {
        Field { key: key.into(), label: None, kind: kind.into(), help: None, placeholder: None, required: false, default: None, options: vec![], choices: false, depends_on: vec![], primary: false }
    }

    #[test]
    fn checks_values_against_declared_fields() {
        let mut state = field("state", "select");
        state.options = vec![Choice::new("open", "Open"), Choice::new("closed", "Closed")];
        let mut body = field("body", "textarea");
        body.required = true;
        let fields = vec![field("limit", "number"), field("draft", "bool"), state, body];
        let c = check_values(&fields, &serde_json::json!({ "limit": "10", "draft": true, "state": "open", "body": "{{ run.result }}" }));
        assert_eq!(c, Check::default());
        let c = check_values(&fields, &serde_json::json!({ "limit": "lots", "draft": "yes", "state": "merged", "extra": 1 }));
        assert_eq!(c.errors, ["`limit` should be a number", "`draft` should be true or false", "`body` is required"]);
        assert_eq!(c.warnings.len(), 2, "{:?}", c.warnings);
        assert!(check_values(&[], &serde_json::json!({ "anything": 1 })).warnings.is_empty(), "undeclared sources check nothing");
    }

    #[test]
    fn checks_automations_against_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("chat");
        std::fs::create_dir_all(&c).unwrap();
        std::fs::write(
            c.join("connector.toml"),
            "id = \"chat\"\ncommand = \"x\"\n[provides]\nsources = [\"msgs\"]\nactions = [\"say\"]\n[[sources.msgs.fields]]\nkey = \"limit\"\nkind = \"number\"\n[actions.say]\ntext_arg = \"text\"\n[[actions.say.fields]]\nkey = \"text\"\nrequired = true\n",
        )
        .unwrap();
        let reg = Registry::load(dir.path());
        let parse = |extra: &str| crate::Automation::parse(Path::new("a.md"), &format!("---\ntrigger:\n  source: chat.msgs\n{extra}projects: [p]\n---\nx\n")).unwrap();
        let ok = parse("  query: { limit: 5 }\non_success:\n  - chat.say: \"Done {{ run.id }}\"\n");
        assert_eq!(check_automation(&ok, &reg), Check::default());
        let bad = parse("  query: { limit: many }\non_start:\n  - chat.say: { words: hi }\non_failure:\n  - chat.shout: x\n");
        let c = check_automation(&bad, &reg);
        assert_eq!(c.errors.len(), 3, "{:?}", c.errors);
        assert!(c.errors.iter().any(|e| e.contains("has no action `shout`")));
        assert!(c.warnings.iter().any(|w| w.contains("`words`")));
    }

    #[test]
    fn rejects_bad_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let write = |toml: &str| {
            std::fs::write(dir.path().join("connector.toml"), toml).unwrap();
            Connector::load(dir.path())
        };
        let base = "id = \"x\"\ncommand = \"run.sh\"\n[provides]\nsources = [\"things\"]\n";
        assert!(write(&format!("{base}[sources.things]\nenrich = true\n[[sources.things.fields]]\nkey = \"label\"\nkind = \"select\"\nchoices = true\n")).is_ok());
        assert!(write(&format!("{base}[sources.other]\n")).is_err(), "undeclared source");
        assert!(write(&format!("{base}[[sources.things.fields]]\nkey = \"a\"\nkind = \"dropdown\"\n")).is_err(), "bad kind");
    }

    #[test]
    fn loads_manifest_and_calls_script_connector() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("echo");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("connector.toml"),
            "id = \"echo\"\ncommand = \"run.sh\"\n[provides]\nsources = [\"things\"]\nactions = [\"say\"]\n[[item_fields]]\nkey = \"project\"\nlabel = \"Project\"\nchoices = true\n",
        )
        .unwrap();
        // A connector written in shell: echo back one item, or the args for acts.
        std::fs::write(
            p.join("run.sh"),
            r#"#!/bin/sh
read line
case "$line" in
  *'"op":"fetch"'*) echo '{"ok":true,"items":[{"id":"t1","rev":"r1","fields":{"title":"hello"}}]}' ;;
  *'"op":"act"'*) echo '{"ok":true,"result":"said"}' ;;
  *'"op":"choices"'*) echo '{"ok":true,"choices":[{"value":"p1","label":"Work"}]}' ;;
  *) echo '{"ok":true,"protocol":1}' ;;
esac
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let reg = Registry::load(dir.path());
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let connector = reg.require("echo").unwrap();
        assert_eq!(connector.ping().unwrap(), 1);
        let items = connector.fetch("things", &Value::Null, Map::new()).unwrap();
        assert_eq!(items[0].str("title"), Some("hello"));
        assert!(connector.fetch("nope", &Value::Null, Map::new()).is_err());
        let r = connector.act("say", None, RunInfo::default(), Value::Null, Map::new()).unwrap();
        assert_eq!(r, Value::String("said".into()));
        assert_eq!(connector.choices("project", Map::new()).unwrap(), vec![Choice::new("p1", "Work")]);
        assert!(connector.choices("title", Map::new()).is_err(), "only declared fields");
    }
}
