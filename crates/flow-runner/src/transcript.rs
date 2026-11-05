//! A readable Markdown transcript of a Claude session, rendered from the
//! stream-json log. Nothing is shortened: it holds the prompt, every
//! message, thinking block, tool call with its full input, and tool result.

use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// Render the transcript for `log` (stream-json lines) and `prompt`.
pub fn render(title: &str, prompt: &str, log: &str) -> String {
    let mut md = format!("# {title}\n\n");
    let mut pending_tools = 0usize;
    md.push_str("## Prompt\n\n");
    md.push_str(&fence(prompt.trim(), "markdown"));
    for line in log.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("system") if v["subtype"] == "init" => {
                let _ = writeln!(
                    md,
                    "\n_Session `{}` · model `{}` · {} tools · cwd `{}`_\n",
                    v["session_id"].as_str().unwrap_or("?"),
                    v["model"].as_str().unwrap_or("?"),
                    v["tools"].as_array().map(|a| a.len()).unwrap_or(0),
                    v["cwd"].as_str().unwrap_or("?"),
                );
            }
            Some("assistant") => {
                for c in v["message"]["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("text") => {
                            let t = c["text"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                let _ = write!(md, "\n## Claude\n\n{t}\n");
                            }
                        }
                        Some("thinking") => {
                            let t = c["thinking"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                let quoted: Vec<String> = t.lines().map(|l| format!("> {l}")).collect();
                                let _ = write!(md, "\n### Thinking\n\n{}\n", quoted.join("\n"));
                            }
                        }
                        Some("tool_use") => {
                            pending_tools += 1;
                            let _ = write!(
                                md,
                                "\n### Tool call: {} `{}`\n\n{}",
                                c["name"].as_str().unwrap_or("?"),
                                c["id"].as_str().unwrap_or(""),
                                fence(&serde_json::to_string_pretty(&c["input"]).unwrap_or_default(), "json"),
                            );
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                for c in v["message"]["content"].as_array().into_iter().flatten() {
                    if c["type"] != "tool_result" {
                        continue;
                    }
                    pending_tools = pending_tools.saturating_sub(1);
                    let text = match &c["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a
                            .iter()
                            .map(|x| match x["type"].as_str() {
                                Some("text") => x["text"].as_str().unwrap_or("").to_string(),
                                Some(other) => format!("[{other}]"),
                                None => String::new(),
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                        _ => String::new(),
                    };
                    let _ = write!(
                        md,
                        "\n### Tool result `{}`{}\n\n{}",
                        c["tool_use_id"].as_str().unwrap_or(""),
                        if c["is_error"] == true { " (error)" } else { "" },
                        fence(&text, ""),
                    );
                }
            }
            Some("result") => {
                let denials = v["permission_denials"].as_array().cloned().unwrap_or_default();
                let _ = write!(
                    md,
                    "\n## Result: {}{}\n\n{} turns · ${:.2} · {:.0}s\n",
                    v["subtype"].as_str().unwrap_or("?"),
                    if v["is_error"] == true { " (error)" } else { "" },
                    v["num_turns"].as_i64().unwrap_or(0),
                    v["total_cost_usd"].as_f64().unwrap_or(0.0),
                    v["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0,
                );
                if let Some(r) = v["result"].as_str().filter(|r| !r.trim().is_empty()) {
                    let _ = write!(md, "\n{}\n", r.trim());
                }
                if !denials.is_empty() {
                    md.push_str("\n### Permission denials\n\n");
                    for d in denials {
                        let _ = writeln!(md, "- `{}` {}", d["tool_name"].as_str().unwrap_or("?"), d["tool_input"]);
                    }
                }
            }
            _ => {}
        }
    }
    if pending_tools > 0 {
        md.push_str("\n_The session ended while a tool call was still running._\n");
    }
    md
}

/// Write the transcript for a finished session. Missing logs are not an
/// error: the run may have failed before Claude started.
pub fn write(title: &str, prompt: &str, log: &Path, out: &Path) -> std::io::Result<()> {
    let Ok(text) = std::fs::read_to_string(log) else { return Ok(()) };
    std::fs::write(out, render(title, prompt, &text))
}

/// A fenced code block whose fence is longer than any backtick run inside.
fn fence(body: &str, lang: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for ch in body.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let f = "`".repeat(longest.max(2) + 1);
    format!("{f}{lang}\n{}\n{f}\n", body.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_everything_unshortened() {
        let long = "x".repeat(50_000);
        let log = [
            r#"{"type":"system","subtype":"init","session_id":"s1","model":"m","tools":["Bash"],"cwd":"/w"}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"plan\nsteps"},{"type":"text","text":"Looking."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#.to_string(),
            serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":format!("```\n{long}")}]}}).to_string(),
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"total_cost_usd":0.5,"duration_ms":3000,"result":"Done.","permission_denials":[{"tool_name":"WebFetch","tool_input":{"url":"u"}}]}"#.to_string(),
        ]
        .join("\n");
        let md = render("Run r1", "Fix it", &log);
        for needle in ["## Prompt", "Fix it", "Session `s1`", "> plan\n> steps", "## Claude\n\nLooking.", "### Tool call: Bash `t1`", "\"command\": \"ls\"", "## Result: success", "Done.", "`WebFetch`"] {
            assert!(md.contains(needle), "missing {needle:?}");
        }
        assert!(md.contains(&long), "tool results are kept whole");
        assert!(md.contains("````\n```\n"), "fence is longer than the backticks inside");
        assert!(!md.contains("still running"));
    }

    #[test]
    fn notes_an_unfinished_tool_call() {
        let log = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}]}}"#;
        assert!(render("t", "p", log).contains("still running"));
    }
}
