//! Todoist connector for flow (Todoist API v1).
//!
//! Source `tasks`. Query keys:
//! - `filter`: a Todoist filter, e.g. `"@claude & !subtask"` (recommended)
//! - or `project_id` / `label` / `section_id`
//! - `limit` (default 50)
//!
//! Actions (on the run's task unless `task_id` is given in args)
//! - `comment` `{ content }` (a plain string also works)
//! - `close`
//! - `label`   `{ add: [..], remove: [..] }` or a string to add
//! - `update`  `{ content?, description? }`
//!
//! Config: `token` (required; Settings → Integrations → Developer).

use anyhow::{bail, Context, Result};
use flow_connector_sdk::{get, serve, ActRequest, FetchRequest, Item, Connector};
use serde_json::{json, Map, Value};

const API: &str = "https://api.todoist.com/api/v1";

struct Todoist;

struct Client {
    api: String,
    token: String,
}

impl Client {
    fn new(config: &Map<String, Value>) -> Result<Self> {
        let token = get::cfg(config, "token")
            .context("todoist needs `token` in [connectors.todoist] (e.g. token = \"keychain:flow-todoist\")")?
            .to_string();
        let api = get::cfg(config, "api").unwrap_or(API).trim_end_matches('/').to_string();
        Ok(Self { api, token })
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let r = ureq::request(method, &format!("{}{}", self.api, path))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("User-Agent", "flow-todoist");
        let res = match body {
            Some(b) => r.send_json(b),
            None => r.call(),
        };
        match res {
            Ok(resp) if resp.status() == 204 => Ok(Value::Null),
            Ok(resp) => Ok(resp.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                bail!("Todoist {method} {path} → {code}: {}", text.chars().take(300).collect::<String>())
            }
            Err(e) => bail!("Todoist {method} {path}: {e}"),
        }
    }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn task_item(t: &Value) -> Item {
    let id = t["id"].as_str().map(String::from).unwrap_or_else(|| t["id"].to_string());
    let rev = t["updated_at"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("{}|{}", t["content"], t["description"]));
    Item::new(format!("todoist:{id}"), rev)
        .field("task_id", id.clone())
        .field("title", t["content"].clone())
        .field("body", t["description"].as_str().unwrap_or(""))
        .field("labels", t["labels"].clone())
        .field("project_id", t["project_id"].clone())
        .field("section_id", t["section_id"].clone())
        .field("priority", t["priority"].clone())
        .field("due", t["due"]["date"].clone())
        .field("url", format!("https://app.todoist.com/app/task/{id}"))
}

fn task_id(req: &ActRequest) -> Result<String> {
    get::str(&req.args, "task_id")
        .map(String::from)
        .or_else(|| req.item.as_ref().and_then(|i| i.str("task_id").map(String::from)))
        .context("no `task_id` in args or item")
}

impl Connector for Todoist {
    fn fetch(&self, req: FetchRequest) -> Result<Vec<Item>> {
        if req.source != "tasks" {
            bail!("unknown source `{}`", req.source);
        }
        let c = Client::new(&req.config)?;
        let q = &req.query;
        let limit = q.get("limit").and_then(Value::as_u64).unwrap_or(50).min(200);
        let mut items = vec![];
        let mut cursor: Option<String> = None;
        loop {
            let mut path = if let Some(filter) = get::str(q, "filter") {
                format!("/tasks/filter?query={}&limit={limit}", enc(filter))
            } else {
                let mut p = format!("/tasks?limit={limit}");
                for key in ["project_id", "section_id", "label"] {
                    if let Some(v) = get::str(q, key) {
                        p.push_str(&format!("&{key}={}", enc(v)));
                    }
                }
                p
            };
            if let Some(c) = &cursor {
                path.push_str(&format!("&cursor={}", enc(c)));
            }
            let res = c.send("GET", &path, None)?;
            for t in res["results"].as_array().cloned().unwrap_or_default() {
                items.push(task_item(&t));
            }
            cursor = res["next_cursor"].as_str().map(String::from);
            if cursor.is_none() || items.len() as u64 >= limit {
                break;
            }
        }
        items.truncate(limit as usize);
        Ok(items)
    }

    fn act(&self, req: ActRequest) -> Result<Value> {
        let c = Client::new(&req.config)?;
        let id = task_id(&req)?;
        match req.action.as_str() {
            "comment" => {
                let content = match &req.args {
                    Value::String(s) => s.clone(),
                    a => get::str(a, "content").or_else(|| get::str(a, "body")).context("comment needs content")?.to_string(),
                };
                c.send("POST", "/comments", Some(json!({ "task_id": id, "content": content })))?;
                Ok(json!({ "commented": true }))
            }
            "close" => {
                c.send("POST", &format!("/tasks/{id}/close"), None)?;
                Ok(json!({ "closed": true }))
            }
            "label" => {
                let task = c.send("GET", &format!("/tasks/{id}"), None)?;
                let mut labels: Vec<String> = task["labels"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let mut add = get::list(&req.args, "add");
                if let Value::String(s) = &req.args {
                    add.push(s.clone());
                }
                for l in add {
                    if !labels.contains(&l) {
                        labels.push(l);
                    }
                }
                let remove = get::list(&req.args, "remove");
                labels.retain(|l| !remove.contains(l));
                c.send("POST", &format!("/tasks/{id}"), Some(json!({ "labels": labels })))?;
                Ok(json!({ "labels": labels }))
            }
            "update" => {
                let mut body = Map::new();
                for key in ["content", "description"] {
                    if let Some(v) = get::str(&req.args, key) {
                        body.insert(key.into(), v.into());
                    }
                }
                if body.is_empty() {
                    bail!("update needs `content` and/or `description`");
                }
                c.send("POST", &format!("/tasks/{id}"), Some(Value::Object(body)))?;
                Ok(json!({ "updated": true }))
            }
            other => bail!("unknown action `{other}`"),
        }
    }
}

fn main() {
    serve(Todoist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_task() {
        let t = json!({
            "id": "6X7rM8997g3RQmvh", "content": "Add dark mode", "description": "use tokens",
            "labels": ["claude"], "project_id": "p1", "priority": 4, "due": {"date": "2026-11-05"},
            "updated_at": "2026-11-04T10:00:00Z"
        });
        let i = task_item(&t);
        assert_eq!(i.id, "todoist:6X7rM8997g3RQmvh");
        assert_eq!(i.rev, "2026-11-04T10:00:00Z");
        assert_eq!(i.str("title"), Some("Add dark mode"));
        assert_eq!(i.str("due"), Some("2026-11-05"));
        assert_eq!(i.str("url"), Some("https://app.todoist.com/app/task/6X7rM8997g3RQmvh"));
    }

    #[test]
    fn encodes_filters() {
        assert_eq!(enc("@claude & #Work"), "%40claude%20%26%20%23Work");
    }
}
