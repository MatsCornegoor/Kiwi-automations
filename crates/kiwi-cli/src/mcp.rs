//! `kiwi mcp`: an MCP server over stdio, so Claude Code (or any MCP client)
//! can control kiwi: automations, runs, projects, settings, the engine and
//! connectors, including building new connectors.
//!
//! Newline-delimited JSON-RPC 2.0 on stdin/stdout. Nothing else may write to
//! stdout while serving; logs go to stderr.

use crate::mcp_tools;
use anyhow::Result;
use kiwi_core::builtin::{AUTOMATION_GUIDE, CONNECTOR_GUIDE};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Kiwi runs Claude Code automations locally: connectors (GitHub, Todoist, or custom) and schedules start \
sandboxed Claude sessions in git worktrees of registered projects. Use these tools to manage automations, runs, projects, \
settings, the engine, connectors, skills and scripts. To build a new connector, read `connector_guide` first and create it \
with `connector_create`; to write an automation, read `automation_guide` first. For a small custom step (notify a chat, \
call an API, update a file) write a script with `script_write` instead of a connector; for reusable instructions or \
helper scripts Claude runs during a run, write a skill with `skill_write`. The Kiwi app shows only the common settings; \
everything else in the automation file is changed through these tools. Create automations disabled and confirm with \
the user before enabling them or starting runs.";

pub fn serve(config_dir: &Path) -> Result<()> {
    let server = Server { config_dir: config_dir.to_path_buf() };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let out: Vec<Value> = batch.iter().filter_map(|m| server.handle(m)).collect();
                (!out.is_empty()).then(|| Value::Array(out))
            }
            Ok(msg) => server.handle(&msg),
            Err(e) => Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(r) = reply {
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn error(id: Value, code: i64, msg: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
}

struct Server {
    config_dir: PathBuf,
}

impl Server {
    /// Answer one message; `None` for notifications.
    fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            // Notifications (`notifications/initialized`, `notifications/cancelled`, …).
            return None;
        };
        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": mcp_tools::list() })),
            "tools/call" => Ok(self.call_tool(&params)),
            "prompts/list" => Ok(prompts_list()),
            "prompts/get" => prompts_get(&params),
            "resources/list" => Ok(resources_list()),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            "resources/read" => resources_read(&params),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, m)) => error(id, code, &m),
        })
    }

    fn initialize(&self, params: &Value) -> Value {
        let asked = params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSIONS[0]);
        let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": {}, "prompts": {}, "resources": {} },
            "serverInfo": { "name": "kiwi", "title": "Kiwi", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        })
    }

    fn call_tool(&self, params: &Value) -> Value {
        let name = params["name"].as_str().unwrap_or("");
        let args = match params.get("arguments") {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            _ => json!({}),
        };
        // Tool errors are results with `isError`, so Claude sees the message.
        match mcp_tools::call(&self.config_dir, name, &args) {
            Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
            Err(e) => json!({ "content": [{ "type": "text", "text": format!("error: {e:#}") }], "isError": true }),
        }
    }
}

fn prompts_list() -> Value {
    json!({ "prompts": [{
        "name": "build-connector",
        "title": "Build a kiwi connector",
        "description": "Build, install and test a new kiwi connector for a service",
        "arguments": [
            { "name": "service", "description": "The service to connect, e.g. Linear, Jira, a REST API", "required": true },
            { "name": "items", "description": "What to fetch, e.g. issues in team ENG with label claude", "required": false },
            { "name": "actions", "description": "What to do after a run, e.g. comment, move to In Review", "required": false },
        ],
    }]})
}

fn prompts_get(params: &Value) -> Result<Value, (i64, String)> {
    let name = params["name"].as_str().unwrap_or("");
    if name != "build-connector" {
        return Err((-32602, format!("unknown prompt `{name}`")));
    }
    let arg = |k: &str| params["arguments"][k].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string);
    let mut ask = format!("Build a kiwi connector for **{}**.", arg("service").unwrap_or_else(|| "<ask me which service>".into()));
    ask.push_str(&format!("\n\n- Items to fetch: {}", arg("items").unwrap_or_else(|| "ask me".into())));
    ask.push_str(&format!("\n- Actions after a run: {}", arg("actions").unwrap_or_else(|| "ask me".into())));
    ask.push_str("\n\nFollow the guide below and use the kiwi MCP tools to create, configure and test it.\n\n");
    ask.push_str(CONNECTOR_GUIDE);
    Ok(json!({
        "description": "Build a kiwi connector",
        "messages": [{ "role": "user", "content": { "type": "text", "text": ask } }],
    }))
}

const RESOURCES: &[(&str, &str, &str, &str)] = &[
    ("kiwi://guide/connectors", "connector-guide", "How to build a kiwi connector", CONNECTOR_GUIDE),
    ("kiwi://guide/automations", "automation-guide", "The kiwi automation file format", AUTOMATION_GUIDE),
];

fn resources_list() -> Value {
    json!({ "resources": RESOURCES.iter().map(|(uri, name, desc, _)| json!({
        "uri": uri, "name": name, "description": desc, "mimeType": "text/markdown",
    })).collect::<Vec<_>>() })
}

fn resources_read(params: &Value) -> Result<Value, (i64, String)> {
    let uri = params["uri"].as_str().unwrap_or("");
    let (_, _, _, text) = RESOURCES.iter().find(|r| r.0 == uri).ok_or((-32002, format!("unknown resource `{uri}`")))?;
    Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server { config_dir: PathBuf::from("/nonexistent") }
    }

    #[test]
    fn handshake_and_listing() {
        let s = server();
        let r = s.handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "kiwi");
        assert!(s.handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = s.handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        let tools = r["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "connector_create"));
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        }
        let r = s.handle(&json!({"jsonrpc":"2.0","id":3,"method":"nope"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn guides_and_errors() {
        let s = server();
        let r = s.handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"connector_guide"}})).unwrap();
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("connector.toml"));
        let r = s.handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"automations_list"}})).unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = s.handle(&json!({"jsonrpc":"2.0","id":3,"method":"prompts/get","params":{"name":"build-connector","arguments":{"service":"Linear"}}})).unwrap();
        assert!(r["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("**Linear**"));
        let r = s.handle(&json!({"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"kiwi://guide/automations"}})).unwrap();
        assert!(r["result"]["contents"][0]["text"].as_str().unwrap().contains("frontmatter"));
    }
}
