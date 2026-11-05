//! Protocol types and a tiny runtime for writing kiwi connectors.
//!
//! A connector is an executable. For every call, kiwi spawns it, writes one JSON
//! [`Request`] line to stdin and reads one JSON [`Response`] line from stdout.
//! Anything written to stderr ends up in kiwi's logs.
//!
//! ```no_run
//! use kiwi_connector_sdk::{Connector, FetchRequest, ActRequest, Item, serve};
//!
//! struct Hello;
//! impl Connector for Hello {
//!     fn fetch(&self, req: FetchRequest) -> anyhow::Result<Vec<Item>> {
//!         Ok(vec![Item::new("hello:1", "1").field("title", "Hello")])
//!     }
//!     fn act(&self, req: ActRequest) -> anyhow::Result<serde_json::Value> {
//!         anyhow::bail!("no actions")
//!     }
//! }
//! fn main() { serve(Hello) }
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{BufRead, Write};

/// Protocol version spoken by this SDK. Connectors declare the minimum they need
/// with `sdk = "1"` in `connector.toml`.
pub const PROTOCOL_VERSION: u32 = 1;

/// A unit of work produced by a source.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    /// Stable identifier, unique within the connector (e.g. `gh:owner/repo#42`).
    pub id: String,
    /// Revision marker; when it changes the item counts as updated
    /// (e.g. an `updated_at` timestamp).
    #[serde(default)]
    pub rev: String,
    /// Arbitrary fields exposed to prompt templates as `item.<field>`.
    #[serde(default)]
    pub fields: Map<String, Value>,
}

impl Item {
    pub fn new(id: impl Into<String>, rev: impl Into<String>) -> Self {
        Self { id: id.into(), rev: rev.into(), fields: Map::new() }
    }

    pub fn field(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_string(), value.into());
        self
    }

    /// Read a string field.
    pub fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
}

/// Information about the run an action is executed for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunInfo {
    pub id: String,
    pub automation: String,
    pub project: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub pushed: bool,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    /// The pull request opened for this run, if any.
    #[serde(default)]
    pub pr_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchRequest {
    pub source: String,
    #[serde(default)]
    pub query: Value,
    #[serde(default)]
    pub config: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActRequest {
    pub action: String,
    #[serde(default)]
    pub item: Option<Item>,
    #[serde(default)]
    pub run: RunInfo,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub config: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Request {
    Fetch(FetchRequest),
    Act(ActRequest),
    /// Health check; connectors answer with their protocol version.
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Response {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Item>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
}

impl Response {
    pub fn items(items: Vec<Item>) -> Self {
        Self { ok: true, items: Some(items), ..Default::default() }
    }
    pub fn result(value: Value) -> Self {
        Self { ok: true, result: Some(value), ..Default::default() }
    }
    pub fn error(msg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(msg.into()), ..Default::default() }
    }
}

/// Implement this for your connector and hand it to [`serve`].
pub trait Connector {
    fn fetch(&self, req: FetchRequest) -> anyhow::Result<Vec<Item>>;
    fn act(&self, req: ActRequest) -> anyhow::Result<Value>;
}

/// Handle a single request (useful for tests).
pub fn handle<P: Connector>(connector: &P, req: Request) -> Response {
    match req {
        Request::Ping => Response { ok: true, protocol: Some(PROTOCOL_VERSION), ..Default::default() },
        Request::Fetch(r) => match connector.fetch(r) {
            Ok(items) => Response::items(items),
            Err(e) => Response::error(format!("{e:#}")),
        },
        Request::Act(r) => match connector.act(r) {
            Ok(v) => Response::result(v),
            Err(e) => Response::error(format!("{e:#}")),
        },
    }
}

/// Read one request from stdin, write one response to stdout, exit.
pub fn serve<P: Connector>(connector: P) {
    let stdin = std::io::stdin();
    let mut line = String::new();
    let response = match stdin.lock().read_line(&mut line) {
        Ok(_) => match serde_json::from_str::<Request>(line.trim()) {
            Ok(req) => handle(&connector, req),
            Err(e) => Response::error(format!("invalid request: {e}")),
        },
        Err(e) => Response::error(format!("failed to read stdin: {e}")),
    };
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, &response);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

/// Helpers for reading values from a request's `config` / `query` / `args`.
pub mod get {
    use serde_json::{Map, Value};

    pub fn str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
        v.get(key).and_then(Value::as_str)
    }

    pub fn cfg<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
        m.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
    }

    /// A string or a list of strings.
    pub fn list(v: &Value, key: &str) -> Vec<String> {
        match v.get(key) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let line = r#"{"op":"fetch","source":"issues","query":{"label":"claude"}}"#;
        let req: Request = serde_json::from_str(line).unwrap();
        match req {
            Request::Fetch(f) => {
                assert_eq!(f.source, "issues");
                assert_eq!(get::str(&f.query, "label"), Some("claude"));
            }
            _ => panic!("expected fetch"),
        }
        let ping: Request = serde_json::from_str(r#"{"op":"ping"}"#).unwrap();
        assert!(matches!(ping, Request::Ping));
    }

    #[test]
    fn response_shape() {
        let r = Response::items(vec![Item::new("a", "1").field("title", "x")]);
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains(r#""ok":true"#));
        assert!(s.contains(r#""title":"x""#));
        assert!(!s.contains("error"));
    }
}
