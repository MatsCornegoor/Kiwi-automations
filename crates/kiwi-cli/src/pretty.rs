//! Human-readable rendering of Claude's stream-json log.

use serde_json::Value;

fn truncate(s: &str, n: usize) -> String {
    let s = s.trim();
    let one_line: String = s.lines().next().unwrap_or("").to_string();
    let mut out: String = one_line.chars().take(n).collect();
    if one_line.chars().count() > n || s.lines().count() > 1 {
        out.push('…');
    }
    out
}

fn tool_summary(name: &str, input: &Value) -> String {
    let key = ["command", "file_path", "path", "pattern", "url", "skill", "query", "description"]
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str));
    match key {
        Some(v) => format!("{name} {}", truncate(v, 100)),
        None => name.to_string(),
    }
}

/// Render one stream-json line; `None` for events not worth showing.
pub fn event(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v["type"].as_str()? {
        "system" if v["subtype"] == "init" => Some(format!(
            "· session {} · model {}",
            v["session_id"].as_str().unwrap_or("?"),
            v["model"].as_str().unwrap_or("?")
        )),
        "assistant" => {
            let mut out = vec![];
            for c in v["message"]["content"].as_array()? {
                match c["type"].as_str() {
                    Some("text") => {
                        let t = c["text"].as_str().unwrap_or("").trim();
                        if !t.is_empty() {
                            out.push(t.to_string());
                        }
                    }
                    Some("tool_use") => {
                        out.push(format!("→ {}", tool_summary(c["name"].as_str().unwrap_or("?"), &c["input"])))
                    }
                    _ => {}
                }
            }
            (!out.is_empty()).then(|| out.join("\n"))
        }
        "user" => {
            let mut out = vec![];
            for c in v["message"]["content"].as_array()? {
                if c["type"] == "tool_result" && c["is_error"] == true {
                    let text = match &c["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join(" "),
                        _ => String::new(),
                    };
                    out.push(format!("  ✗ {}", truncate(&text, 160)));
                }
            }
            (!out.is_empty()).then(|| out.join("\n"))
        }
        "result" => Some(format!(
            "{} {} · {} turns · ${:.2}{}",
            if v["is_error"] == true { "✗" } else { "✓" },
            v["subtype"].as_str().unwrap_or(""),
            v["num_turns"].as_i64().unwrap_or(0),
            v["total_cost_usd"].as_f64().unwrap_or(0.0),
            match v["permission_denials"].as_array().map(|a| a.len()) {
                Some(n) if n > 0 => format!(" · {n} permission denial(s)"),
                _ => String::new(),
            }
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_events() {
        let tool = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","name":"Bash","input":{"command":"git status"}}]}}"#;
        assert_eq!(event(tool).unwrap(), "Looking.\n→ Bash git status");
        let err = r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"denied"}]}}"#;
        assert_eq!(event(err).unwrap(), "  ✗ denied");
        let ok = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"fine"}]}}"#;
        assert!(event(ok).is_none());
        let res = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":3,"total_cost_usd":0.5}"#;
        assert_eq!(event(res).unwrap(), "✓ success · 3 turns · $0.50");
    }
}
