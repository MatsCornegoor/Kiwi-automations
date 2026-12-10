//! `kiwi mcp dashboard`: the MCP server a run of an automation with a
//! dashboard gets (`mcp__kiwi_dashboard__…`). It publishes the run's
//! snapshot, validating it right away so Claude can fix mistakes, and gives
//! read-only access to the component library, earlier snapshots and lookup
//! tables. It can't change anything but this run's own draft snapshot.

use anyhow::{bail, Context, Result};
use kiwi_core::dashboard::{self, Draft};
use kiwi_core::Paths;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Server name in the run's mcp.json (`mcp__kiwi_dashboard__…`).
pub const SERVER_NAME: &str = "kiwi_dashboard";

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

pub struct Ctx {
    pub paths: Paths,
    pub automation: String,
    pub run_id: String,
}

pub fn serve(ctx: Ctx) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                writeln!(stdout, "{}", json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } }))?;
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else { continue };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let reply = match msg["method"].as_str().unwrap_or("") {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSIONS[0]);
                let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
                json!({ "jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER_NAME, "title": "Kiwi dashboard", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Publish this run's dashboard snapshot with snapshot_publish. Read the kiwi-dashboard skill first.",
                }})
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools() } }),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let result = match call(&ctx, name, &args) {
                    Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                    Err(e) => json!({ "content": [{ "type": "text", "text": format!("error: {e:#}") }], "isError": true }),
                };
                json!({ "jsonrpc": "2.0", "id": id, "result": result })
            }
            m => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {m}") } }),
        };
        writeln!(stdout, "{reply}")?;
        stdout.flush()?;
    }
    Ok(())
}

fn tools() -> Value {
    json!([
        {
            "name": "snapshot_publish",
            "description": "Publish this run's dashboard snapshot. Kiwi expands components, validates every node and returns all problems at once; fix them and publish again. Each publish replaces the previous one; the last valid publish becomes the snapshot when the run succeeds.",
            "inputSchema": { "type": "object", "required": ["title", "body"], "properties": {
                "title": { "type": "string", "description": "e.g. `Week 49 · 30 Nov – 6 Dec`" },
                "summary": { "type": "string", "description": "One line shown under the title" },
                "body": { "type": "array", "items": { "type": "object" }, "description": "Nodes: `{type, …fields}`; primitives or component names" },
                "components": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Local components: name → Rhai source defining `fn render(props)`" },
                "suggestions": { "type": "array", "items": { "type": "object" }, "description": "`lookup_pick` nodes for keys you couldn't link. They show with the automation's settings, not on the dashboard; the body may not hold any." }
            }}
        },
        {
            "name": "primitives_list",
            "description": "The primitives, their fields and the style tokens (tones, sizes, text styles).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "components_list",
            "description": "Components in the library, with their descriptions.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "component_get",
            "description": "The Rhai source of a library component, to see which props it takes.",
            "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": { "type": "string" } } }
        },
        {
            "name": "component_test",
            "description": "Render a component (from the library, or `source` for a local one) with sample props and get an outline of the result, or its errors.",
            "inputSchema": { "type": "object", "required": ["name"], "properties": {
                "name": { "type": "string" },
                "source": { "type": "string", "description": "Rhai source; omit to test the library component" },
                "props": { "type": "object" }
            }}
        },
        {
            "name": "snapshot_previous",
            "description": "The previous snapshot of this dashboard (title, summary, body), e.g. to compare with last week.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "lookup_get",
            "description": "Read a lookup table (key → value), e.g. `teamleader-links`. Read-only; the user edits tables in the Kiwi app.",
            "inputSchema": { "type": "object", "required": ["table"], "properties": { "table": { "type": "string" } } }
        }
    ])
}

fn call(ctx: &Ctx, name: &str, args: &Value) -> Result<String> {
    let lib = ctx.paths.components_dir();
    match name {
        "snapshot_publish" => {
            let draft: Draft = serde_json::from_value(args.clone()).context("arguments: need `title` and `body`")?;
            match dashboard::publish(&ctx.paths, &ctx.automation, &ctx.run_id, draft) {
                Ok(snap) => {
                    let used: Vec<String> = snap.components.iter().map(|(n, c)| format!("{n} ({})", c.origin)).collect();
                    Ok(format!(
                        "Published `{}`. It becomes the dashboard's snapshot when the run succeeds.\nComponents used: {}\nSuggestions: {}\n\nOutline:\n{}",
                        snap.title,
                        if used.is_empty() { "none".into() } else { used.join(", ") },
                        snap.suggestions.len(),
                        dashboard::outline(&snap.body)
                    ))
                }
                Err(errors) => bail!("the snapshot was not published; fix these and publish again:\n- {}", errors.join("\n- ")),
            }
        }
        "primitives_list" => Ok(primitives_text()),
        "components_list" => {
            let all = dashboard::library(&lib);
            if all.is_empty() {
                return Ok("The library is empty: define components locally in snapshot_publish's `components`.".into());
            }
            Ok(all.iter().map(|c| format!("- {}: {}", c.name, c.description.as_deref().unwrap_or("(no description)"))).collect::<Vec<_>>().join("\n"))
        }
        "component_get" => {
            let n = args["name"].as_str().context("`name` is required")?;
            dashboard::library_source(&lib, n).with_context(|| format!("no component `{n}` in the library"))
        }
        "component_test" => {
            let n = args["name"].as_str().context("`name` is required")?;
            match dashboard::render_component(&lib, n, args["source"].as_str(), args.get("props").cloned().unwrap_or(json!({}))) {
                Ok(nodes) => Ok(dashboard::outline(&nodes)),
                Err(errors) => bail!("- {}", errors.join("\n- ")),
            }
        }
        "snapshot_previous" => match dashboard::previous(&ctx.paths, &ctx.automation, Some(&ctx.run_id)) {
            Some(s) => Ok(serde_json::to_string_pretty(&json!({ "run_id": s.run_id, "title": s.title, "summary": s.summary, "body": s.body }))?),
            None => Ok("This dashboard has no earlier snapshot.".into()),
        },
        "lookup_get" => {
            let t = args["table"].as_str().context("`table` is required")?;
            let table = kiwi_core::lookup::load(&ctx.paths.lookups_dir(), t)?;
            Ok(serde_json::to_string_pretty(&table)?)
        }
        _ => bail!("unknown tool `{name}`"),
    }
}

pub fn primitives_text() -> String {
    let mut s = String::from("Primitives (every node may also have `tooltip`):\n");
    for p in dashboard::PRIMITIVES {
        let mut fields: Vec<String> = p.required.iter().map(|f| format!("{f}*")).collect();
        fields.extend(p.optional.iter().map(|f| f.to_string()));
        s.push_str(&format!("- {} [{}]: {}\n", p.name, fields.join(", "), p.about));
    }
    s.push_str(&format!(
        "\n(* = required)\n\nTokens:\n- tone, outline: {}\n- gap, size: {}\n- style: {}\n- align: {}\n- chart kind: {}\n",
        dashboard::TONES.join(", "),
        dashboard::SIZES.join(", "),
        dashboard::TEXT_STYLES.join(", "),
        dashboard::ALIGNS.join(", "),
        dashboard::CHART_KINDS.join(", ")
    ));
    s
}
