//! Timer plugin: yields one item per time bucket, so dedupe turns it into
//! "at most once per hour/day/week/month" — a catch-up friendly timer.
//!
//! query: { every: "hour" | "day" | "week" | "month" }   (default: day)

use anyhow::{bail, Result};
use chrono::{Datelike, Local};
use flow_plugin_sdk::{get, serve, ActRequest, FetchRequest, Item, Plugin};
use serde_json::Value;

struct Timer;

pub fn bucket(every: &str, now: chrono::DateTime<Local>) -> Result<String> {
    Ok(match every {
        "hour" => now.format("%Y-%m-%dT%H").to_string(),
        "day" => now.format("%Y-%m-%d").to_string(),
        "week" => {
            let w = now.iso_week();
            format!("{}-W{:02}", w.year(), w.week())
        }
        "month" => now.format("%Y-%m").to_string(),
        other => bail!("unknown bucket `{other}` (use hour, day, week or month)"),
    })
}

impl Plugin for Timer {
    fn fetch(&self, req: FetchRequest) -> Result<Vec<Item>> {
        if req.source != "tick" {
            bail!("unknown source `{}`", req.source);
        }
        let every = get::str(&req.query, "every").unwrap_or("day");
        let now = Local::now();
        let b = bucket(every, now)?;
        Ok(vec![Item::new(format!("timer:{every}:{b}"), &b)
            .field("title", format!("{every} tick {b}"))
            .field("bucket", b.clone())
            .field("every", every)
            .field("now", now.to_rfc3339())])
    }

    fn act(&self, req: ActRequest) -> Result<Value> {
        bail!("timer has no actions (got `{}`)", req.action)
    }
}

fn main() {
    serve(Timer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn buckets() {
        let t = Local.with_ymd_and_hms(2026, 11, 4, 13, 5, 0).unwrap();
        assert_eq!(bucket("hour", t).unwrap(), "2026-11-04T13");
        assert_eq!(bucket("day", t).unwrap(), "2026-11-04");
        assert_eq!(bucket("week", t).unwrap(), "2026-W45");
        assert_eq!(bucket("month", t).unwrap(), "2026-11");
        assert!(bucket("year", t).is_err());
    }
}
