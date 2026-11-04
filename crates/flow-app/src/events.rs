//! Incrementally parse a run's stream-json log into a timeline.

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone)]
pub enum Event {
    System(String),
    Text(String),
    Tool { id: String, name: String, arg: String, input: String, result: Option<String>, error: bool },
    Result { ok: bool, summary: String, text: Option<String> },
}

#[derive(Default)]
pub struct Timeline {
    pub events: Vec<Event>,
    offset: u64,
    tools: HashMap<String, usize>,
}

fn tool_arg(input: &Value) -> String {
    ["command", "file_path", "path", "pattern", "url", "skill", "query", "description"]
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

impl Timeline {
    /// Read new complete lines from the log; returns true if anything changed.
    pub fn update(&mut self, path: &Path) -> bool {
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut reader = BufReader::new(f);
        let mut line = String::new();
        let mut changed = false;
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if !line.ends_with('\n') {
                        break;
                    }
                    self.offset += n as u64;
                    if let Ok(v) = serde_json::from_str::<Value>(line.trim_end()) {
                        self.push(&v);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    fn push(&mut self, v: &Value) {
        match v["type"].as_str() {
            Some("system") if v["subtype"] == "init" => {
                let mcp: Vec<String> = v["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| format!("{}:{}", m["name"].as_str().unwrap_or("?"), m["status"].as_str().unwrap_or("?")))
                    .collect();
                self.events.push(Event::System(format!(
                    "session {} · {} · {} tools · {}",
                    v["session_id"].as_str().unwrap_or("?"),
                    v["model"].as_str().unwrap_or("?"),
                    v["tools"].as_array().map(|a| a.len()).unwrap_or(0),
                    if mcp.is_empty() { "no MCP".into() } else { mcp.join(", ") }
                )));
            }
            Some("assistant") => {
                for c in v["message"]["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("text") => {
                            let t = c["text"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                self.events.push(Event::Text(t.to_string()));
                            }
                        }
                        Some("tool_use") => {
                            let id = c["id"].as_str().unwrap_or("").to_string();
                            self.tools.insert(id.clone(), self.events.len());
                            self.events.push(Event::Tool {
                                id,
                                name: c["name"].as_str().unwrap_or("?").to_string(),
                                arg: tool_arg(&c["input"]),
                                input: serde_json::to_string_pretty(&c["input"]).unwrap_or_default(),
                                result: None,
                                error: false,
                            });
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
                    let text = match &c["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n"),
                        _ => String::new(),
                    };
                    if let Some(&i) = c["tool_use_id"].as_str().and_then(|id| self.tools.get(id)) {
                        if let Some(Event::Tool { result, error, .. }) = self.events.get_mut(i) {
                            *result = Some(text.chars().take(20_000).collect());
                            *error = c["is_error"] == true;
                        }
                    }
                }
            }
            Some("result") => {
                let denials = v["permission_denials"].as_array().map(|a| a.len()).unwrap_or(0);
                self.events.push(Event::Result {
                    ok: v["is_error"] != true,
                    summary: format!(
                        "{} · {} turns · ${:.2}{}",
                        v["subtype"].as_str().unwrap_or(""),
                        v["num_turns"].as_i64().unwrap_or(0),
                        v["total_cost_usd"].as_f64().unwrap_or(0.0),
                        if denials > 0 { format!(" · {denials} permission denial(s)") } else { String::new() }
                    ),
                    text: v["result"].as_str().map(String::from),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_timeline_incrementally() {
        let dir = std::env::temp_dir().join(format!("flow-tl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("log.jsonl");
        std::fs::write(&f, concat!(
            r#"{"type":"system","subtype":"init","session_id":"s","model":"m","tools":["Bash"]}"#, "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#, "\n",
        )).unwrap();
        let mut tl = Timeline::default();
        assert!(tl.update(&f));
        assert_eq!(tl.events.len(), 2);
        let mut text = std::fs::read_to_string(&f).unwrap();
        text.push_str(concat!(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"denied"}]}}"#, "\n",
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"total_cost_usd":0.1,"result":"ok"}"#, "\n",
            r#"{"type":"partial"#,
        ));
        std::fs::write(&f, text).unwrap();
        assert!(tl.update(&f));
        assert!(matches!(&tl.events[1], Event::Tool { error: true, result: Some(r), .. } if r == "denied"));
        assert!(matches!(&tl.events[2], Event::Result { ok: true, .. }));
        assert!(!tl.update(&f), "partial line is not consumed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
