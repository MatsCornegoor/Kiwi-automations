//! GitHub connector for kiwi.
//!
//! Sources
//! - `issues` / `prs`: GitHub search. Query keys: `q` (raw search string) or
//!   any of `repo`/`repos`, `label`/`labels`, `state` (default `open`),
//!   `assignee`, `author`, `extra` (appended verbatim). `limit` (default 50).
//! - `notifications`: your notifications. Query: `all`, `participating`.
//!
//! Actions (on the run's item unless `repo`/`number` are given in args)
//! - `comment` `{ body }` (a plain string also works)
//! - `label`   `{ labels: [..] }` or a string; `{ remove: [..] }` removes
//! - `close`   `{ comment? }`
//! - `open_pr` `{ title?, body?, draft? }` from the run's pushed branch
//!
//! Config: `token` (default: `gh auth token`), `api` (default api.github.com).

use anyhow::{bail, Context, Result};
use kiwi_connector_sdk::{get, serve, ActRequest, Choice, ChoicesRequest, Connector, EnrichRequest, FetchRequest, Item, Page};
use serde_json::{json, Map, Value};

struct GitHub;

struct Client {
    api: String,
    token: String,
}

impl Client {
    fn new(config: &Map<String, Value>) -> Result<Self> {
        let token = match get::cfg(config, "token") {
            Some(t) => t.to_string(),
            None => {
                let out = std::process::Command::new("gh")
                    .args(["auth", "token"])
                    .output()
                    .context("no `token` configured and `gh` is not available")?;
                if !out.status.success() {
                    bail!("no `token` configured and `gh auth token` failed; run `gh auth login`");
                }
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            }
        };
        let api = get::cfg(config, "api").unwrap_or("https://api.github.com").trim_end_matches('/').to_string();
        Ok(Self { api, token })
    }

    fn req(&self, method: &str, path: &str) -> ureq::Request {
        let url = if path.starts_with("http") { path.to_string() } else { format!("{}{}", self.api, path) };
        ureq::request(method, &url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Accept", "application/vnd.github+json")
            .set("X-GitHub-Api-Version", "2022-11-28")
            .set("User-Agent", "kiwi-github")
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let r = self.req(method, path);
        let res = match body {
            Some(b) => r.send_json(b),
            None => r.call(),
        };
        match res {
            Ok(resp) => {
                if resp.status() == 204 {
                    return Ok(Value::Null);
                }
                Ok(resp.into_json().unwrap_or(Value::Null))
            }
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                bail!("GitHub {method} {path} → {code}: {}", text.chars().take(300).collect::<String>())
            }
            Err(e) => bail!("GitHub {method} {path}: {e}"),
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None)
    }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn quote(s: &str) -> String {
    if s.contains(' ') {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

/// Build a GitHub search query from structured keys.
pub fn search_query(kind: &str, q: &Value) -> String {
    if let Some(raw) = get::str(q, "q") {
        let mut s = raw.to_string();
        if !s.contains("is:issue") && !s.contains("is:pr") {
            s.push_str(&format!(" is:{kind}"));
        }
        return s;
    }
    let mut parts = vec![format!("is:{kind}")];
    let state = get::str(q, "state").unwrap_or("open");
    if state != "all" {
        parts.push(format!("state:{state}"));
    }
    for r in get::list(q, "repo").into_iter().chain(get::list(q, "repos")) {
        parts.push(format!("repo:{r}"));
    }
    for l in get::list(q, "label").into_iter().chain(get::list(q, "labels")) {
        parts.push(format!("label:{}", quote(&l)));
    }
    if let Some(a) = get::str(q, "assignee") {
        parts.push(format!("assignee:{a}"));
    }
    if let Some(a) = get::str(q, "author") {
        parts.push(format!("author:{a}"));
    }
    if let Some(e) = get::str(q, "extra") {
        parts.push(e.to_string());
    }
    parts.join(" ")
}

fn repo_from_api_url(url: &str) -> String {
    url.split("/repos/").nth(1).unwrap_or("").to_string()
}

fn issue_item(v: &Value, kind: &str) -> Item {
    let repo = repo_from_api_url(v["repository_url"].as_str().unwrap_or(""));
    let number = v["number"].as_i64().unwrap_or(0);
    let labels: Vec<Value> = v["labels"]
        .as_array()
        .map(|a| a.iter().filter_map(|l| l["name"].as_str().map(Value::from)).collect())
        .unwrap_or_default();
    Item::new(format!("gh:{repo}#{number}"), v["updated_at"].as_str().unwrap_or(""))
        .field("kind", kind)
        .field("repo", repo)
        .field("number", number)
        .field("title", v["title"].clone())
        .field("body", v["body"].as_str().unwrap_or(""))
        .field("url", v["html_url"].clone())
        .field("state", v["state"].clone())
        .field("author", v["user"]["login"].clone())
        .field("labels", Value::Array(labels))
        .field("updated_at", v["updated_at"].clone())
}

impl GitHub {
    /// `since`: only items updated at or after this time (the cursor).
    fn search(&self, c: &Client, kind: &str, q: &Value, since: Option<&str>) -> Result<Vec<Item>> {
        let mut query = search_query(kind, q);
        if let Some(t) = since {
            query.push_str(&format!(" updated:>={t}"));
        }
        let limit = q.get("limit").and_then(Value::as_u64).unwrap_or(50).min(100);
        let res = c.get(&format!("/search/issues?q={}&sort=updated&order=desc&per_page={limit}", enc(&query)))?;
        let mut items = vec![];
        for v in res["items"].as_array().cloned().unwrap_or_default() {
            let mut item = issue_item(&v, kind);
            if kind == "pr" {
                let repo = item.str("repo").unwrap_or_default().to_string();
                let n = item.fields["number"].as_i64().unwrap_or(0);
                if let Ok(pr) = c.get(&format!("/repos/{repo}/pulls/{n}")) {
                    item = item
                        .field("head", pr["head"]["ref"].clone())
                        .field("base", pr["base"]["ref"].clone())
                        .field("draft", pr["draft"].clone())
                        .field("head_sha", pr["head"]["sha"].clone());
                    // A new push to the PR is a new revision.
                    if let Some(sha) = pr["head"]["sha"].as_str() {
                        item.rev = sha.to_string();
                    }
                }
            }
            items.push(item);
        }
        Ok(items)
    }

    fn notifications(&self, c: &Client, q: &Value, since: Option<&str>) -> Result<Vec<Item>> {
        let all = q.get("all").and_then(Value::as_bool).unwrap_or(false);
        let part = q.get("participating").and_then(Value::as_bool).unwrap_or(false);
        let since = since.map(|t| format!("&since={}", enc(t))).unwrap_or_default();
        let res = c.get(&format!("/notifications?all={all}&participating={part}&per_page=50{since}"))?;
        let mut items = vec![];
        for n in res.as_array().cloned().unwrap_or_default() {
            let repo = n["repository"]["full_name"].as_str().unwrap_or("").to_string();
            let api_url = n["subject"]["url"].as_str().unwrap_or("");
            let html = api_url
                .replace("https://api.github.com/repos/", "https://github.com/")
                .replace("/pulls/", "/pull/");
            let number = api_url.rsplit('/').next().and_then(|s| s.parse::<i64>().ok());
            let mut item = Item::new(format!("gh-notification:{}", n["id"].as_str().unwrap_or("")), n["updated_at"].as_str().unwrap_or(""))
                .field("kind", "notification")
                .field("repo", repo)
                .field("title", n["subject"]["title"].clone())
                .field("type", n["subject"]["type"].clone())
                .field("reason", n["reason"].clone())
                .field("updated_at", n["updated_at"].clone())
                .field("url", html)
                .field("thread_id", n["id"].clone());
            if let Some(num) = number {
                item = item.field("number", num);
            }
            items.push(item);
        }
        Ok(items)
    }
}

/// Where an action applies: explicit args win over the item.
fn target(req: &ActRequest) -> Result<(String, i64)> {
    let repo = get::str(&req.args, "repo")
        .map(String::from)
        .or_else(|| req.item.as_ref().and_then(|i| i.str("repo").map(String::from)))
        .context("no `repo` in args or item")?;
    let number = req
        .args
        .get("number")
        .and_then(Value::as_i64)
        .or_else(|| req.item.as_ref().and_then(|i| i.fields.get("number").and_then(Value::as_i64)))
        .context("no issue/PR `number` in args or item")?;
    Ok((repo, number))
}

/// `"text"` or `{ body: "text" }`.
fn text_arg(args: &Value, key: &str) -> Option<String> {
    match args {
        Value::String(s) => Some(s.clone()),
        v => get::str(v, key).map(String::from),
    }
}

impl Connector for GitHub {
    /// Choices for `repo`: the repositories you can access, most recently
    /// pushed first (archived ones left out).
    fn choices(&self, req: ChoicesRequest) -> Result<Vec<Choice>> {
        // `repo` (item field) and `repos` (the issues/prs query field).
        if req.field != "repo" && req.field != "repos" {
            bail!("no choices for `{}`", req.field);
        }
        let c = Client::new(&req.config)?;
        let mut out = vec![];
        for page in 1..=5 {
            let res = c.get(&format!("/user/repos?per_page=100&page={page}&sort=pushed&affiliation=owner,collaborator,organization_member"))?;
            let repos = res.as_array().cloned().unwrap_or_default();
            for r in &repos {
                if r["archived"].as_bool().unwrap_or(false) {
                    continue;
                }
                if let Some(name) = r["full_name"].as_str() {
                    out.push(Choice::new(name, name));
                }
            }
            if repos.len() < 100 {
                break;
            }
        }
        Ok(out)
    }

    fn fetch(&self, req: FetchRequest) -> Result<Vec<Item>> {
        Ok(self.fetch_page(req)?.items)
    }

    /// Incremental: the cursor is the latest `updated_at` seen, and the next
    /// poll asks only for items updated since (GitHub's `updated:>=` and
    /// `since`). The same item can come back once; kiwi's dedupe skips it.
    fn fetch_page(&self, req: FetchRequest) -> Result<Page> {
        let c = Client::new(&req.config)?;
        let since = req.cursor.as_deref();
        let items = match req.source.as_str() {
            "issues" => self.search(&c, "issue", &req.query, since)?,
            "prs" => self.search(&c, "pr", &req.query, since)?,
            "notifications" => self.notifications(&c, &req.query, since)?,
            other => bail!("unknown source `{other}`"),
        };
        let newest = items.iter().filter_map(|i| i.str("updated_at").map(String::from)).max();
        let cursor = newest.or_else(|| req.cursor.clone());
        Ok(Page { items, cursor })
    }

    /// The comment thread of an issue or pull request that is about to run.
    fn enrich(&self, req: EnrichRequest) -> Result<Item> {
        let mut item = req.item;
        let (Some(repo), Some(n)) = (item.str("repo").map(String::from), item.fields.get("number").and_then(Value::as_i64)) else {
            return Ok(item);
        };
        let c = Client::new(&req.config)?;
        let res = c.get(&format!("/repos/{repo}/issues/{n}/comments?per_page=100"))?;
        let comments: Vec<Value> = res
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|cm| json!({ "author": cm["user"]["login"], "body": cm["body"], "created_at": cm["created_at"] }))
            .collect();
        let text = comments
            .iter()
            .map(|cm| format!("**@{}** ({}):\n{}", cm["author"].as_str().unwrap_or("?"), cm["created_at"].as_str().unwrap_or(""), cm["body"].as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n\n");
        item = item.field("comments", Value::Array(comments)).field("comments_text", text);
        Ok(item)
    }

    fn act(&self, req: ActRequest) -> Result<Value> {
        let c = Client::new(&req.config)?;
        match req.action.as_str() {
            "comment" => {
                let (repo, n) = target(&req)?;
                let body = text_arg(&req.args, "body").context("comment needs a body")?;
                let r = c.send("POST", &format!("/repos/{repo}/issues/{n}/comments"), Some(json!({ "body": body })))?;
                Ok(json!({ "url": r["html_url"] }))
            }
            "label" => {
                let (repo, n) = target(&req)?;
                let mut add = get::list(&req.args, "labels");
                if let Value::String(s) = &req.args {
                    add.push(s.clone());
                }
                if !add.is_empty() {
                    c.send("POST", &format!("/repos/{repo}/issues/{n}/labels"), Some(json!({ "labels": add })))?;
                }
                for l in get::list(&req.args, "remove") {
                    // 404 when the label isn't on the issue: ignore.
                    let _ = c.send("DELETE", &format!("/repos/{repo}/issues/{n}/labels/{}", enc(&l).replace('+', "%20")), None);
                }
                Ok(json!({ "added": add }))
            }
            "close" => {
                let (repo, n) = target(&req)?;
                if let Some(body) = text_arg(&req.args, "comment") {
                    c.send("POST", &format!("/repos/{repo}/issues/{n}/comments"), Some(json!({ "body": body })))?;
                }
                c.send("PATCH", &format!("/repos/{repo}/issues/{n}"), Some(json!({ "state": "closed" })))?;
                Ok(json!({ "closed": true }))
            }
            "open_pr" => {
                let run = &req.run;
                if !run.pushed {
                    bail!("open_pr needs the branch on the remote: set `push: true` in the automation");
                }
                if !run.changed {
                    return Ok(json!({ "skipped": "run made no changes" }));
                }
                let repo = get::str(&req.args, "repo")
                    .map(String::from)
                    .or_else(|| run.repo.clone())
                    .or_else(|| req.item.as_ref().and_then(|i| i.str("repo").map(String::from)))
                    .context("no repo: set `repo` on the project in kiwi.toml")?;
                let title = get::str(&req.args, "title")
                    .map(String::from)
                    .or_else(|| req.item.as_ref().and_then(|i| i.str("title").map(|t| format!("kiwi: {t}"))))
                    .unwrap_or_else(|| format!("kiwi: {}", run.automation));
                let mut body = get::str(&req.args, "body").map(String::from).unwrap_or_default();
                if body.is_empty() {
                    body = run.result.clone().unwrap_or_default();
                    if let Some(n) = req.item.as_ref().and_then(|i| i.fields.get("number").and_then(Value::as_i64)) {
                        body.push_str(&format!("\n\nCloses #{n}"));
                    }
                    body.push_str(&format!("\n\n_Opened by kiwi run `{}`._", run.id));
                }
                let draft = req.args.get("draft").and_then(Value::as_bool).unwrap_or(true);
                let r = c.send(
                    "POST",
                    &format!("/repos/{repo}/pulls"),
                    Some(json!({ "title": title, "body": body, "head": run.branch, "base": run.base, "draft": draft })),
                )?;
                Ok(json!({ "url": r["html_url"], "number": r["number"] }))
            }
            other => bail!("unknown action `{other}`"),
        }
    }
}

fn main() {
    serve(GitHub)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_search_queries() {
        let q = json!({"label": "claude", "repos": ["me/a", "me/b"]});
        assert_eq!(search_query("issue", &q), "is:issue state:open repo:me/a repo:me/b label:claude");
        let q = json!({"labels": ["needs review"], "state": "all", "author": "@me"});
        assert_eq!(search_query("pr", &q), "is:pr label:\"needs review\" author:@me");
        assert_eq!(search_query("issue", &json!({"q": "org:me bug"})), "org:me bug is:issue");
    }

    #[test]
    fn maps_issue() {
        let v = json!({
            "repository_url": "https://api.github.com/repos/me/webshop",
            "number": 42, "title": "Broken", "body": null, "html_url": "https://github.com/me/webshop/issues/42",
            "state": "open", "user": {"login": "bob"}, "labels": [{"name": "claude"}], "updated_at": "2026-11-01T00:00:00Z"
        });
        let i = issue_item(&v, "issue");
        assert_eq!(i.id, "gh:me/webshop#42");
        assert_eq!(i.str("repo"), Some("me/webshop"));
        assert_eq!(i.str("body"), Some(""));
        assert_eq!(i.fields["labels"], json!(["claude"]));
    }

    #[test]
    fn encodes() {
        assert_eq!(enc("is:issue label:\"a b\""), "is%3Aissue+label%3A%22a+b%22");
    }
}
