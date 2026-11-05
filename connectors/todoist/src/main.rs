//! Todoist connector for kiwi (Todoist API v1).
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
use kiwi_connector_sdk::{get, serve, ActRequest, Choice, ChoicesRequest, Connector, EnrichRequest, FetchRequest, Item, Page};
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
            .context("todoist needs `token` in [connectors.todoist] (e.g. token = \"keychain:kiwi-todoist\")")?
            .to_string();
        let api = get::cfg(config, "api").unwrap_or(API).trim_end_matches('/').to_string();
        Ok(Self { api, token })
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let r = ureq::request(method, &format!("{}{}", self.api, path))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("User-Agent", "kiwi-todoist");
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

impl Client {
    /// The sync API: changes since `token` (`*` for everything) for the
    /// given resource types, plus a new token.
    fn sync(&self, token: &str, resources: &str) -> Result<Value> {
        let res = ureq::post(&format!("{}/sync", self.api))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("User-Agent", "kiwi-todoist")
            .send_form(&[("sync_token", token), ("resource_types", resources)]);
        match res {
            Ok(r) => Ok(r.into_json()?),
            Err(ureq::Error::Status(code, r)) => bail!("Todoist sync → {code}: {}", r.into_string().unwrap_or_default().chars().take(300).collect::<String>()),
            Err(e) => bail!("Todoist sync: {e}"),
        }
    }

    /// Every page of a list endpoint (`/projects`, `/labels`, ...).
    fn all(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let sep = if path.contains('?') { '&' } else { '?' };
            let mut p = format!("{path}{sep}limit=200");
            if let Some(c) = &cursor {
                p.push_str(&format!("&cursor={}", enc(c)));
            }
            let res = self.send("GET", &p, None)?;
            out.extend(res["results"].as_array().cloned().unwrap_or_default());
            cursor = res["next_cursor"].as_str().map(String::from);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }
}

/// Whether a task from the sync API matches the query's label, project and
/// section (what the REST endpoint would have filtered on).
pub fn matches_query(t: &Value, q: &Value) -> bool {
    if t["checked"].as_bool().unwrap_or(false) || t["is_deleted"].as_bool().unwrap_or(false) {
        return false;
    }
    let id = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
    if let Some(l) = get::str(q, "label") {
        if !t["labels"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(l))) {
            return false;
        }
    }
    for key in ["project_id", "section_id"] {
        if let Some(want) = get::str(q, key) {
            if id(&t[key]) != want {
                return false;
            }
        }
    }
    true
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

/// Choices for `project_id`: every active project, named by its path
/// ("Clients / HKU") so projects with the same name stay apart.
pub fn project_choices(projects: &[Value]) -> Vec<Choice> {
    // Archived projects can't get new tasks; leave them out.
    let id_of = |p: &Value| p["id"].as_str().map(String::from).unwrap_or_else(|| p["id"].to_string());
    let by_id: std::collections::HashMap<String, &Value> = projects.iter().map(|p| (id_of(p), p)).collect();
    let mut out: Vec<Choice> = projects
        .iter()
        .filter(|p| !p["is_archived"].as_bool().unwrap_or(false) && !p["is_deleted"].as_bool().unwrap_or(false))
        .map(|p| {
            let mut names = vec![p["name"].as_str().unwrap_or("?").to_string()];
            let mut parent = p["parent_id"].as_str().map(String::from);
            // Walk up, guarding against cycles.
            while let Some(id) = parent.filter(|_| names.len() < 10) {
                let Some(pp) = by_id.get(&id) else { break };
                names.push(pp["name"].as_str().unwrap_or("?").to_string());
                parent = pp["parent_id"].as_str().map(String::from);
            }
            names.reverse();
            Choice::new(id_of(p), names.join(" / "))
        })
        .collect();
    // Tell projects with the same name apart by the end of their id.
    let mut count = std::collections::HashMap::new();
    for c in &out {
        *count.entry(c.label.clone()).or_insert(0) += 1;
    }
    for c in &mut out {
        if count[&c.label] > 1 {
            let tail: String = c.value.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
            c.label = format!("{} (…{tail})", c.label);
        }
    }
    out.sort_by_key(|c| c.label.to_lowercase());
    out
}

impl Connector for Todoist {
    /// Projects (mapping and source), labels (source and the label action)
    /// and sections of the chosen project.
    fn choices(&self, req: ChoicesRequest) -> Result<Vec<Choice>> {
        let c = Client::new(&req.config)?;
        let names = |list: Vec<Value>| -> Vec<Choice> {
            let mut out: Vec<Choice> = list.iter().filter_map(|l| l["name"].as_str()).map(|n| Choice::new(n, n)).collect();
            out.sort_by_key(|c| c.label.to_lowercase());
            out
        };
        match req.field.as_str() {
            "project_id" => Ok(project_choices(&c.all("/projects")?)),
            "label" | "labels" | "add" | "remove" => {
                // Personal labels plus shared ones (labels used on tasks
                // without being created explicitly).
                let mut list = c.all("/labels")?;
                if let Ok(shared) = c.all("/labels/shared") {
                    for n in shared.iter().filter_map(Value::as_str) {
                        if !list.iter().any(|l| l["name"].as_str() == Some(n)) {
                            list.push(json!({ "name": n }));
                        }
                    }
                }
                Ok(names(list))
            }
            "section_id" => {
                let path = match req.values.get("project_id").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                    Some(p) => format!("/sections?project_id={}", enc(p)),
                    None => "/sections".into(),
                };
                let id_of = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                let mut out: Vec<Choice> = c.all(&path)?.iter().map(|sct| Choice::new(id_of(&sct["id"]), sct["name"].as_str().unwrap_or("?"))).collect();
                out.sort_by_key(|c| c.label.to_lowercase());
                Ok(out)
            }
            other => bail!("no choices for `{other}`"),
        }
    }

    fn fetch(&self, req: FetchRequest) -> Result<Vec<Item>> {
        if req.source != "tasks" {
            bail!("unknown source `{}`", req.source);
        }
        let c = Client::new(&req.config)?;
        fetch_all(&c, &req.query)
    }

    /// Incremental with the sync API: the cursor is a sync token, and later
    /// polls get only tasks that changed. Queries with a Todoist `filter`
    /// can't be checked locally, so they always fetch everything.
    fn fetch_page(&self, req: FetchRequest) -> Result<Page> {
        if req.source != "tasks" {
            bail!("unknown source `{}`", req.source);
        }
        let c = Client::new(&req.config)?;
        if get::str(&req.query, "filter").is_some() {
            return Ok(Page { items: fetch_all(&c, &req.query)?, cursor: None });
        }
        match req.cursor.as_deref() {
            Some(token) => {
                let res = c.sync(token, "[\"items\"]")?;
                let items = res["items"].as_array().cloned().unwrap_or_default().iter().filter(|t| matches_query(t, &req.query)).map(task_item).collect();
                Ok(Page { items, cursor: res["sync_token"].as_str().map(String::from) })
            }
            None => {
                // Take the token first, so nothing changed during the fetch is missed.
                let token = c.sync("*", "[\"user\"]")?["sync_token"].as_str().map(String::from);
                Ok(Page { items: fetch_all(&c, &req.query)?, cursor: token })
            }
        }
    }

    /// The task's comments, for a task that is about to run.
    fn enrich(&self, req: EnrichRequest) -> Result<Item> {
        let c = Client::new(&req.config)?;
        let mut item = req.item;
        let Some(id) = item.str("task_id").map(String::from) else { return Ok(item) };
        let comments: Vec<Value> = c
            .all(&format!("/comments?task_id={}", enc(&id)))?
            .iter()
            .map(|cm| json!({ "content": cm["content"], "posted_at": cm["posted_at"] }))
            .collect();
        let text = comments.iter().map(|cm| format!("({}) {}", cm["posted_at"].as_str().unwrap_or(""), cm["content"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n\n");
        item = item.field("comments", Value::Array(comments)).field("comments_text", text);
        Ok(item)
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


/// Every task matching the query, through the REST API.
fn fetch_all(c: &Client, q: &Value) -> Result<Vec<Item>> {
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

    #[test]
    fn sync_items_are_filtered_like_the_rest_api() {
        let t = serde_json::json!({ "id": "1", "labels": ["kiwi"], "project_id": "P", "section_id": null, "checked": false });
        assert!(matches_query(&t, &serde_json::json!({ "label": "kiwi" })));
        assert!(matches_query(&t, &serde_json::json!({ "label": "kiwi", "project_id": "P" })));
        assert!(!matches_query(&t, &serde_json::json!({ "label": "other" })));
        assert!(!matches_query(&t, &serde_json::json!({ "project_id": "Q" })));
        let done = serde_json::json!({ "id": "2", "labels": ["kiwi"], "checked": true });
        assert!(!matches_query(&done, &serde_json::json!({ "label": "kiwi" })), "completed tasks drop out");
    }

    #[test]
    fn project_choices_use_paths() {
        let projects = serde_json::json!([
            { "id": "1", "name": "Clients" },
            { "id": "2", "name": "Strategy", "parent_id": "1" },
            { "id": "3", "name": "Strategy" },
            { "id": "abc12345", "name": "Strategy" },
            { "id": "4", "name": "Old", "is_archived": true }
        ]);
        let c = project_choices(projects.as_array().unwrap());
        let labels: Vec<&str> = c.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Clients", "Clients / Strategy", "Strategy (…2345)", "Strategy (…3)"]);
        assert_eq!(c[1].value, "2");
    }
}
