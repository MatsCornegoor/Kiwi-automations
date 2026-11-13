//! SQLite state: seen items (dedupe), runs and scheduler state.

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub struct Db {
    conn: Connection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Skipped,
}

impl RunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::Skipped => "skipped",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "queued" => RunStatus::Queued,
            "running" => RunStatus::Running,
            "succeeded" => RunStatus::Succeeded,
            "skipped" => RunStatus::Skipped,
            _ => RunStatus::Failed,
        }
    }
    pub fn is_final(&self) -> bool {
        matches!(self, RunStatus::Succeeded | RunStatus::Failed | RunStatus::Skipped)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub automation: String,
    pub project: String,
    pub item_id: Option<String>,
    pub item_json: Option<String>,
    pub status: RunStatus,
    pub reason: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub session_id: Option<String>,
    pub cost_usd: Option<f64>,
    pub turns: Option<i64>,
    pub changed: bool,
    pub pushed: bool,
    pub result: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    /// 1 for the first run, 2 for its first retry, ...
    #[serde(default = "one")]
    pub attempt: u32,
    /// The failed run this one retries.
    #[serde(default)]
    pub retry_of: Option<String>,
    /// For a failed run: when the engine starts its retry.
    #[serde(default)]
    pub retry_at: Option<DateTime<Local>>,
    pub created_at: DateTime<Local>,
    pub started_at: Option<DateTime<Local>>,
    pub finished_at: Option<DateTime<Local>>,
}

fn one() -> u32 {
    1
}

/// Stored by older versions instead of a revision for items no route matched.
const UNROUTED: &str = "\u{0}unrouted";

/// Whether an item is new to an automation (see [`Db::check_item`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Seen {
    New,
    Changed,
    Unchanged,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS runs (
  id TEXT PRIMARY KEY,
  automation TEXT NOT NULL,
  project TEXT NOT NULL,
  item_id TEXT,
  item_json TEXT,
  status TEXT NOT NULL,
  reason TEXT,
  branch TEXT,
  worktree TEXT,
  session_id TEXT,
  cost_usd REAL,
  turns INTEGER,
  changed INTEGER NOT NULL DEFAULT 0,
  pushed INTEGER NOT NULL DEFAULT 0,
  result TEXT,
  created_at TEXT NOT NULL,
  started_at TEXT,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS runs_automation ON runs(automation, created_at);
CREATE TABLE IF NOT EXISTS seen (
  automation TEXT NOT NULL,
  item_id TEXT NOT NULL,
  rev TEXT NOT NULL,
  first_seen TEXT NOT NULL,
  last_seen TEXT NOT NULL,
  PRIMARY KEY (automation, item_id)
);
CREATE TABLE IF NOT EXISTS cursors (
  automation TEXT PRIMARY KEY,
  key TEXT NOT NULL,
  cursor TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS automation_state (
  automation TEXT PRIMARY KEY,
  last_fired_at TEXT,
  last_checked_at TEXT,
  last_error TEXT
);
"#;

/// Add columns introduced after the first release.
fn migrate(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(runs)")?;
    let cols: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
    for (col, ddl) in [
        ("pr_url", "ALTER TABLE runs ADD COLUMN pr_url TEXT"),
        ("attempt", "ALTER TABLE runs ADD COLUMN attempt INTEGER NOT NULL DEFAULT 1"),
        ("retry_of", "ALTER TABLE runs ADD COLUMN retry_of TEXT"),
        ("retry_at", "ALTER TABLE runs ADD COLUMN retry_at TEXT"),
    ] {
        if !cols.iter().any(|c| c == col) {
            conn.execute(ddl, [])?;
        }
    }
    Ok(())
}

fn ts(t: DateTime<Local>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Local>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|d| d.with_timezone(&Local))
}

fn row_to_run(r: &Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get("id")?,
        automation: r.get("automation")?,
        project: r.get("project")?,
        item_id: r.get("item_id")?,
        item_json: r.get("item_json")?,
        status: RunStatus::parse(&r.get::<_, String>("status")?),
        reason: r.get("reason")?,
        branch: r.get("branch")?,
        worktree: r.get("worktree")?,
        session_id: r.get("session_id")?,
        cost_usd: r.get("cost_usd")?,
        turns: r.get("turns")?,
        changed: r.get::<_, i64>("changed")? != 0,
        pushed: r.get::<_, i64>("pushed")? != 0,
        result: r.get("result")?,
        pr_url: r.get("pr_url")?,
        attempt: r.get::<_, i64>("attempt")?.max(1) as u32,
        retry_of: r.get("retry_of")?,
        retry_at: parse_ts(r.get("retry_at")?),
        created_at: parse_ts(r.get("created_at")?).unwrap_or_else(Local::now),
        started_at: parse_ts(r.get("started_at")?),
        finished_at: parse_ts(r.get("finished_at")?),
    })
}

#[derive(Debug, Default, Clone)]
pub struct RunFilter {
    pub automation: Option<String>,
    pub project: Option<String>,
    pub status: Option<RunStatus>,
    pub limit: Option<usize>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self { conn })
    }

    // ---- dedupe ---------------------------------------------------------

    /// Whether an item is new or changed since a run for it last finished.
    /// Read-only: an item only counts as seen once [`Db::mark_seen`] records it.
    pub fn check_item(&self, automation: &str, item_id: &str, rev: &str) -> Result<Seen> {
        let prev: Option<String> = self
            .conn
            .query_row(
                "SELECT rev FROM seen WHERE automation = ?1 AND item_id = ?2",
                params![automation, item_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match prev {
            // UNROUTED: left by older versions for items no route matched.
            None => Seen::New,
            Some(old) if old == UNROUTED => Seen::New,
            Some(old) if old == rev => Seen::Unchanged,
            Some(_) => Seen::Changed,
        })
    }

    /// Record an item at this revision, so polls stop running it.
    pub fn mark_seen(&self, automation: &str, item_id: &str, rev: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO seen (automation, item_id, rev, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(automation, item_id) DO UPDATE SET rev = excluded.rev, last_seen = excluded.last_seen",
            params![automation, item_id, rev, ts(Local::now())],
        )?;
        Ok(())
    }

    /// Whether a run for this item is queued or running.
    pub fn item_in_flight(&self, automation: &str, item_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE automation = ?1 AND item_id = ?2 AND status IN ('queued', 'running'))",
            params![automation, item_id],
            |r| r.get(0),
        )?)
    }

    /// The connector's cursor from the last poll, if it was for `key` (the
    /// source and query it was fetched with).
    pub fn cursor(&self, automation: &str, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT cursor FROM cursors WHERE automation = ?1 AND key = ?2", params![automation, key], |r| r.get(0))
            .optional()?)
    }

    /// Store (or with `None`, clear) the cursor for the next poll.
    pub fn set_cursor(&self, automation: &str, key: &str, cursor: Option<&str>) -> Result<()> {
        match cursor {
            Some(c) => self.conn.execute(
                "INSERT INTO cursors (automation, key, cursor) VALUES (?1, ?2, ?3)
                 ON CONFLICT(automation) DO UPDATE SET key = excluded.key, cursor = excluded.cursor",
                params![automation, key, c],
            )?,
            None => self.conn.execute("DELETE FROM cursors WHERE automation = ?1", [automation])?,
        };
        Ok(())
    }

    /// The most recent run for an item, if any.
    pub fn latest_run_for_item(&self, automation: &str, item_id: &str) -> Result<Option<Run>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM runs WHERE automation = ?1 AND item_id = ?2 ORDER BY created_at DESC LIMIT 1",
                params![automation, item_id],
                row_to_run,
            )
            .optional()?)
    }

    pub fn seen_count(&self, automation: &str) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM seen WHERE automation = ?1", [automation], |r| r.get(0))?)
    }

    /// Forget an item so it triggers again (used by `kiwi rerun`).
    pub fn forget_item(&self, automation: &str, item_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM seen WHERE automation = ?1 AND item_id = ?2", params![automation, item_id])?;
        Ok(())
    }

    pub fn forget_automation(&self, automation: &str) -> Result<()> {
        self.conn.execute("DELETE FROM cursors WHERE automation = ?1", [automation])?;
        self.conn.execute("DELETE FROM seen WHERE automation = ?1", [automation])?;
        self.conn.execute("DELETE FROM automation_state WHERE automation = ?1", [automation])?;
        Ok(())
    }

    // ---- scheduler state ------------------------------------------------

    pub fn last_fired(&self, automation: &str) -> Result<Option<DateTime<Local>>> {
        let v: Option<Option<String>> = self
            .conn
            .query_row("SELECT last_fired_at FROM automation_state WHERE automation = ?1", [automation], |r| r.get(0))
            .optional()?;
        Ok(parse_ts(v.flatten()))
    }

    pub fn set_last_fired(&self, automation: &str, at: DateTime<Local>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO automation_state (automation, last_fired_at) VALUES (?1, ?2)
             ON CONFLICT(automation) DO UPDATE SET last_fired_at = excluded.last_fired_at",
            params![automation, ts(at)],
        )?;
        Ok(())
    }

    pub fn set_error(&self, automation: &str, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO automation_state (automation, last_error, last_checked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(automation) DO UPDATE SET last_error = excluded.last_error, last_checked_at = excluded.last_checked_at",
            params![automation, error, ts(Local::now())],
        )?;
        Ok(())
    }

    pub fn last_error(&self, automation: &str) -> Result<Option<String>> {
        let v: Option<Option<String>> = self
            .conn
            .query_row("SELECT last_error FROM automation_state WHERE automation = ?1", [automation], |r| r.get(0))
            .optional()?;
        Ok(v.flatten())
    }

    // ---- runs -------------------------------------------------------------

    pub fn insert_run(&self, run: &Run) -> Result<()> {
        self.conn.execute(
            "INSERT INTO runs (id, automation, project, item_id, item_json, status, reason, branch, worktree,
               session_id, cost_usd, turns, changed, pushed, result, created_at, started_at, finished_at, pr_url,
               attempt, retry_of, retry_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                run.id,
                run.automation,
                run.project,
                run.item_id,
                run.item_json,
                run.status.as_str(),
                run.reason,
                run.branch,
                run.worktree,
                run.session_id,
                run.cost_usd,
                run.turns,
                run.changed as i64,
                run.pushed as i64,
                run.result,
                ts(run.created_at),
                run.started_at.map(ts),
                run.finished_at.map(ts),
                run.pr_url,
                run.attempt,
                run.retry_of,
                run.retry_at.map(ts),
            ],
        )?;
        Ok(())
    }

    /// Overwrite every mutable column of a run.
    pub fn update_run(&self, run: &Run) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET status = ?2, reason = ?3, branch = ?4, worktree = ?5, session_id = ?6, cost_usd = ?7,
               turns = ?8, changed = ?9, pushed = ?10, result = ?11, started_at = ?12, finished_at = ?13, pr_url = ?14,
               retry_at = ?15
             WHERE id = ?1",
            params![
                run.id,
                run.status.as_str(),
                run.reason,
                run.branch,
                run.worktree,
                run.session_id,
                run.cost_usd,
                run.turns,
                run.changed as i64,
                run.pushed as i64,
                run.result,
                run.started_at.map(ts),
                run.finished_at.map(ts),
                run.pr_url,
                run.retry_at.map(ts),
            ],
        )?;
        Ok(())
    }

    // ---- retries ----------------------------------------------------------

    /// Failed runs whose retry is due and hasn't been started yet.
    pub fn due_retries(&self, now: DateTime<Local>) -> Result<Vec<Run>> {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM runs r WHERE r.status = 'failed' AND r.retry_at IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM runs c WHERE c.retry_of = r.id)",
        )?;
        // Compare as times, not strings: offsets differ across DST changes.
        let mut rows: Vec<Run> = stmt
            .query_map([], row_to_run)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|r| r.retry_at.is_some_and(|t| t <= now))
            .collect();
        rows.sort_by_key(|r| r.retry_at);
        Ok(rows)
    }

    /// The run that retried `id`, if one was started.
    pub fn retried_by(&self, id: &str) -> Result<Option<Run>> {
        Ok(self.conn.query_row("SELECT * FROM runs WHERE retry_of = ?1 LIMIT 1", [id], row_to_run).optional()?)
    }

    /// Drop a pending retry, noting why on the run.
    pub fn cancel_retry(&self, id: &str, why: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET retry_at = NULL, reason = COALESCE(reason || '; ', '') || ?2
             WHERE id = ?1 AND retry_at IS NOT NULL",
            params![id, why],
        )?;
        Ok(())
    }

    pub fn get_run(&self, id: &str) -> Result<Option<Run>> {
        // Allow unique prefixes, like git.
        let mut stmt = self.conn.prepare("SELECT * FROM runs WHERE id = ?1 OR id LIKE ?2 ORDER BY created_at DESC LIMIT 2")?;
        let rows: Vec<Run> =
            stmt.query_map(params![id, format!("{id}%")], row_to_run)?.collect::<rusqlite::Result<_>>()?;
        if let Some(exact) = rows.iter().find(|r| r.id == id) {
            return Ok(Some(exact.clone()));
        }
        match rows.len() {
            1 => Ok(rows.into_iter().next()),
            0 => Ok(None),
            _ => anyhow::bail!("run id prefix `{id}` is ambiguous"),
        }
    }

    pub fn list_runs(&self, f: &RunFilter) -> Result<Vec<Run>> {
        let mut sql = String::from("SELECT * FROM runs WHERE 1=1");
        let mut args: Vec<String> = vec![];
        if let Some(a) = &f.automation {
            args.push(a.clone());
            sql.push_str(&format!(" AND automation = ?{}", args.len()));
        }
        if let Some(p) = &f.project {
            args.push(p.clone());
            sql.push_str(&format!(" AND project = ?{}", args.len()));
        }
        if let Some(s) = &f.status {
            args.push(s.as_str().to_string());
            sql.push_str(&format!(" AND status = ?{}", args.len()));
        }
        sql.push_str(" ORDER BY created_at DESC");
        sql.push_str(&format!(" LIMIT {}", f.limit.unwrap_or(50)));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), row_to_run)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The most recent finished run for an automation + project that still
    /// has a session (for `session: reuse`).
    pub fn last_session(&self, automation: &str, project: &str) -> Result<Option<Run>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM runs WHERE automation = ?1 AND project = ?2 AND session_id IS NOT NULL
                   AND status IN ('succeeded', 'failed') ORDER BY created_at DESC LIMIT 1",
                params![automation, project],
                row_to_run,
            )
            .optional()?)
    }

    /// Runs left in `running`/`queued` by a crash are marked failed on startup.
    /// Their items were never marked seen, so they run again; the cursors of
    /// their automations are dropped so the next poll fetches them again.
    pub fn fail_interrupted(&self) -> Result<usize> {
        self.conn.execute(
            "DELETE FROM cursors WHERE automation IN
               (SELECT automation FROM runs WHERE status IN ('running', 'queued') AND item_id IS NOT NULL)",
            [],
        )?;
        Ok(self.conn.execute(
            "UPDATE runs SET status = 'failed', reason = 'interrupted (kiwi stopped during the run)', finished_at = ?1
             WHERE status IN ('running', 'queued')",
            [ts(Local::now())],
        )?)
    }

    pub fn delete_runs_for(&self, automation: &str) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM runs WHERE automation = ?1", [automation])?)
    }
}

impl Run {
    pub fn new(id: String, automation: &str, project: &str) -> Self {
        Run {
            id,
            automation: automation.into(),
            project: project.into(),
            item_id: None,
            item_json: None,
            status: RunStatus::Queued,
            reason: None,
            branch: None,
            worktree: None,
            session_id: None,
            cost_usd: None,
            turns: None,
            changed: false,
            pushed: false,
            result: None,
            pr_url: None,
            attempt: 1,
            retry_of: None,
            retry_at: None,
            created_at: Local::now(),
            started_at: None,
            finished_at: None,
        }
    }
}

/// A short, sortable, unique run id: `YYMMDD-HHMMSS-xxxx`.
pub fn new_run_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::OnceLock;
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    static SEED: OnceLock<u32> = OnceLock::new();
    let seed = *SEED.get_or_init(|| Local::now().timestamp_subsec_nanos() ^ (std::process::id() << 7));
    let now = Local::now();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    // Odd multiplier → bijection mod 2^16, so ids within one process never collide.
    let rand = seed.wrapping_add(n.wrapping_mul(2654435761)) & 0xffff;
    format!("{}-{:04x}", now.format("%y%m%d-%H%M%S"), rand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupe() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.check_item("a", "x", "1").unwrap(), Seen::New);
        assert_eq!(db.check_item("a", "x", "1").unwrap(), Seen::New, "checking doesn't record");
        db.mark_seen("a", "x", "1").unwrap();
        assert_eq!(db.check_item("a", "x", "1").unwrap(), Seen::Unchanged);
        assert_eq!(db.check_item("a", "x", "2").unwrap(), Seen::Changed);
        assert_eq!(db.check_item("b", "x", "2").unwrap(), Seen::New);
        db.mark_seen("a", "x", "2").unwrap();
        assert_eq!(db.check_item("a", "x", "2").unwrap(), Seen::Unchanged);
        db.forget_item("a", "x").unwrap();
        assert_eq!(db.check_item("a", "x", "2").unwrap(), Seen::New);
    }

    #[test]
    fn runs_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let mut run = Run::new("260101-000000-abcd".into(), "auto", "proj");
        db.insert_run(&run).unwrap();
        run.status = RunStatus::Succeeded;
        run.session_id = Some("sess".into());
        run.cost_usd = Some(0.12);
        run.changed = true;
        run.pr_url = Some("https://github.com/me/x/pull/1".into());
        db.update_run(&run).unwrap();
        let got = db.get_run("260101-000000").unwrap().unwrap();
        assert_eq!(got.status, RunStatus::Succeeded);
        assert!(got.changed);
        assert_eq!(got.pr_url.as_deref(), Some("https://github.com/me/x/pull/1"));
        assert_eq!(db.last_session("auto", "proj").unwrap().unwrap().session_id.as_deref(), Some("sess"));
        let list = db.list_runs(&RunFilter { status: Some(RunStatus::Succeeded), ..Default::default() }).unwrap();
        assert_eq!(list.len(), 1);
        assert!(db.list_runs(&RunFilter { automation: Some("nope".into()), ..Default::default() }).unwrap().is_empty());
    }

    #[test]
    fn retries() {
        let db = Db::open_in_memory().unwrap();
        let now = Local::now();
        let mut failed = Run::new("r1".into(), "a", "p");
        failed.status = RunStatus::Failed;
        failed.reason = Some("boom".into());
        failed.retry_at = Some(now - chrono::Duration::seconds(5));
        db.insert_run(&failed).unwrap();
        let mut later = Run::new("r2".into(), "a", "p");
        later.status = RunStatus::Failed;
        later.retry_at = Some(now + chrono::Duration::minutes(5));
        db.insert_run(&later).unwrap();

        let due = db.due_retries(now).unwrap();
        assert_eq!(due.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r1"]);

        let mut retry = Run::new("r3".into(), "a", "p");
        retry.attempt = 2;
        retry.retry_of = Some("r1".into());
        db.insert_run(&retry).unwrap();
        assert!(db.due_retries(now).unwrap().is_empty(), "already retried");
        let got = db.retried_by("r1").unwrap().unwrap();
        assert_eq!((got.id.as_str(), got.attempt), ("r3", 2));

        db.cancel_retry("r2", "retry cancelled").unwrap();
        let r2 = db.get_run("r2").unwrap().unwrap();
        assert!(r2.retry_at.is_none());
        assert_eq!(r2.reason.as_deref(), Some("retry cancelled"));
        assert!(db.due_retries(now + chrono::Duration::hours(1)).unwrap().is_empty());
    }

    #[test]
    fn scheduler_state() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.last_fired("a").unwrap().is_none());
        let now = Local::now();
        db.set_last_fired("a", now).unwrap();
        db.set_error("a", Some("boom")).unwrap();
        assert_eq!(db.last_fired("a").unwrap().unwrap().timestamp(), now.timestamp());
        assert_eq!(db.last_error("a").unwrap().as_deref(), Some("boom"));
    }

    #[test]
    fn run_ids_are_unique() {
        let ids: std::collections::HashSet<_> = (0..200).map(|_| new_run_id()).collect();
        assert_eq!(ids.len(), 200);
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn adds_pr_url_to_old_databases() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("old.db");
        {
            let c = Connection::open(&f).unwrap();
            c.execute_batch(&SCHEMA.replace("  result TEXT,\n", "  result TEXT,\n")).unwrap();
            // Simulate the original schema without pr_url.
            c.execute_batch("ALTER TABLE runs DROP COLUMN pr_url;").ok();
        }
        let db = Db::open(&f).unwrap();
        let mut run = Run::new("r".into(), "a", "p");
        run.pr_url = Some("u".into());
        db.insert_run(&run).unwrap();
        assert_eq!(db.get_run("r").unwrap().unwrap().pr_url.as_deref(), Some("u"));
    }
}
