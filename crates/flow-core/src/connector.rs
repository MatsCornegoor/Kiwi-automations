//! Connector discovery, manifests and the stdio JSON protocol host side.

use crate::config::is_valid_name;
use anyhow::{anyhow, bail, Context, Result};
use flow_connector_sdk::{ActRequest, FetchRequest, Item, Request, Response, RunInfo, PROTOCOL_VERSION};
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
    /// the flow binary and on PATH.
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
        let sdk: u32 = manifest.sdk.parse().map_err(|_| anyhow!("invalid sdk version `{}`", manifest.sdk))?;
        if sdk > PROTOCOL_VERSION {
            bail!("connector `{}` needs protocol {sdk}, this flow speaks {PROTOCOL_VERSION}", manifest.id);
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
        bail!("connector `{}`: command `{cmd}` not found next to flow or on PATH", self.id())
    }

    fn call(&self, req: &Request) -> Result<Response> {
        let exe = self.command_path()?;
        let mut child = Command::new(&exe)
            .args(&self.manifest.args)
            .current_dir(&self.dir)
            .env("FLOW_CONNECTOR_DIR", &self.dir)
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
        if !self.manifest.provides.sources.iter().any(|s| s == source) {
            bail!("connector `{}` has no source `{source}` (has: {})", self.id(), self.manifest.provides.sources.join(", "));
        }
        let req = Request::Fetch(FetchRequest { source: source.into(), query: query.clone(), config });
        Ok(self.call(&req)?.items.unwrap_or_default())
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
        self.get(id).with_context(|| format!("connector `{id}` is not installed (see `flow connector list`)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_manifest_and_calls_script_connector() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("echo");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("connector.toml"),
            "id = \"echo\"\ncommand = \"run.sh\"\n[provides]\nsources = [\"things\"]\nactions = [\"say\"]\n",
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
    }
}
