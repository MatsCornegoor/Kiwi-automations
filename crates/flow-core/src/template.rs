//! Prompt and action templates (`{{item.title}}`, `{{run.branch}}`, ...).

use anyhow::{Context, Result};
use serde_json::Value;

pub fn render(template: &str, ctx: &Value) -> Result<String> {
    let env = minijinja::Environment::new();
    env.render_str(template, ctx).with_context(|| format!("rendering template `{}`", truncate(template)))
}

/// Render every string inside a JSON value.
pub fn render_value(value: &Value, ctx: &Value) -> Result<Value> {
    Ok(match value {
        Value::String(s) => Value::String(render(s, ctx)?),
        Value::Array(a) => Value::Array(a.iter().map(|v| render_value(v, ctx)).collect::<Result<_>>()?),
        Value::Object(m) => Value::Object(
            m.iter().map(|(k, v)| Ok((k.clone(), render_value(v, ctx)?))).collect::<Result<_>>()?,
        ),
        other => other.clone(),
    })
}

fn truncate(s: &str) -> String {
    let s: String = s.chars().take(60).collect();
    s.replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders() {
        let ctx = json!({"item": {"title": "Bug", "labels": ["a", "b"]}, "run": {"branch": "flow/x"}});
        assert_eq!(render("{{item.title}} on {{run.branch}}", &ctx).unwrap(), "Bug on flow/x");
        assert_eq!(render("{{ item.labels | join(', ') }}", &ctx).unwrap(), "a, b");
        assert_eq!(render("{{ item.missing }}", &ctx).unwrap(), "");
        let v = render_value(&json!({"body": "Hi {{item.title}}", "n": 1}), &ctx).unwrap();
        assert_eq!(v, json!({"body": "Hi Bug", "n": 1}));
    }
}
