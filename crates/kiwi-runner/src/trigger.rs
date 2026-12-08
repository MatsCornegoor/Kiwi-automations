//! Turning automations into run requests: fetch from the source connector,
//! dedupe, fan out over projects.

use crate::run::{Env, RunRequest};
use anyhow::{Context, Result};
use kiwi_core::automation::Retrigger;
use kiwi_core::db::Seen;
use kiwi_core::{Automation, Db};
use kiwi_connector_sdk::Item;
use serde_json::json;

#[derive(Debug, Default, Clone)]
pub struct CollectOpts {
    /// Run every fetched item, even ones already seen.
    pub ignore_dedupe: bool,
    /// Only this item id.
    pub item: Option<String>,
    /// Only this project.
    pub project: Option<String>,
    /// `manual`, `schedule` or `poll`.
    pub trigger: String,
}

/// Fetch all items for a source-driven automation (no cursor).
pub fn fetch(env: &Env, a: &Automation) -> Result<Vec<Item>> {
    Ok(fetch_page(env, a, None)?.items)
}

fn fetch_page(env: &Env, a: &Automation, cursor: Option<String>) -> Result<kiwi_connector_sdk::Page> {
    let Some((connector_id, source)) = a.source() else { return Ok(Default::default()) };
    let connector = env.registry.require(connector_id)?;
    let config = env.cfg.connector_config(connector_id)?;
    connector.fetch_page(source, &a.meta.trigger.query, config, cursor).with_context(|| format!("fetching {connector_id}.{source}"))
}

/// What a cursor is valid for: the source and its query. Editing the
/// query invalidates the stored cursor, so the next poll fetches everything.
fn cursor_key(a: &Automation) -> String {
    format!("{}\n{}", a.meta.trigger.source.as_deref().unwrap_or(""), serde_json::to_string(&a.meta.trigger.query).unwrap_or_default())
}

/// Add details to an item about to run (`enrich`), when its source supports
/// it. Failing to enrich isn't fatal: the run gets the item as fetched.
pub fn enrich(env: &Env, a: &Automation, item: Item) -> Item {
    let Some((connector_id, source)) = a.source() else { return item };
    let Ok(connector) = env.registry.require(connector_id) else { return item };
    let res = env.cfg.connector_config(connector_id).and_then(|config| connector.enrich(source, item.clone(), config));
    match res {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(automation = %a.name, item = %item.id, "enrich failed: {e:#}");
            item
        }
    }
}

/// Decide which items are new, then build one request per item × project.
pub fn collect(env: &Env, db: &Db, a: &Automation, opts: &CollectOpts) -> Result<Vec<RunRequest>> {
    let items: Vec<Option<Item>> = if a.source().is_some() {
        // Scheduled polls fetch incrementally when the connector returns a
        // cursor; manual runs, item runs and `all` always fetch everything.
        let incremental = matches!(opts.trigger.as_str(), "poll" | "schedule") && opts.item.is_none() && !opts.ignore_dedupe;
        let key = cursor_key(a);
        let cursor = if incremental { db.cursor(&a.name, &key)? } else { None };
        let page = fetch_page(env, a, cursor)?;
        if incremental {
            db.set_cursor(&a.name, &key, page.cursor.as_deref())?;
        }
        let fetched = page.items;
        let first_poll = db.seen_count(&a.name)? == 0;
        // Without backfill, the first fetch sets the baseline: everything
        // that exists now counts as seen. That holds for a manual run of one
        // item too, or the next poll would treat all the others as new.
        let baseline = first_poll && !a.meta.trigger.backfill;
        let mut out = vec![];
        for item in fetched {
            let wanted = opts.item.as_deref().is_none_or(|id| id == item.id);
            if !wanted && !baseline {
                continue;
            }
            if baseline {
                db.mark_seen(&a.name, &item.id, &item.rev)?;
            }
            if !wanted {
                continue;
            }
            // Items are marked seen when their run finishes (see
            // `run::execute`), so one that is still queued or running isn't.
            let fire = opts.ignore_dedupe
                || opts.item.is_some()
                || (!baseline
                    && !db.item_in_flight(&a.name, &item.id)?
                    && match db.check_item(&a.name, &item.id, &item.rev)? {
                        Seen::New => true,
                        Seen::Changed => a.meta.retrigger == Retrigger::OnChange,
                        Seen::Unchanged => false,
                    });
            if fire {
                out.push(Some(enrich(env, a, item)));
            }
        }
        out
    } else {
        vec![None]
    };

    let mut requests = vec![];
    for item in items {
        let ctx = json!({ "item": item.as_ref().map(|i| {
            let mut m = i.fields.clone();
            m.insert("id".into(), i.id.clone().into());
            m
        }) });
        let projects = a.target_projects(&env.cfg, &ctx)?;
        if projects.is_empty() {
            tracing::warn!(automation = %a.name, item = ?item.as_ref().map(|i| &i.id), "no project matched; skipping item");
            if let Some(i) = &item {
                record_unrouted(db, a, i, &ctx)?;
            }
        }
        for project in projects {
            if opts.project.as_deref().is_some_and(|p| p != project) {
                continue;
            }
            if project != kiwi_core::automation::NO_PROJECT && !env.cfg.projects.contains_key(&project) {
                tracing::warn!(automation = %a.name, %project, "unknown project in automation; skipping");
                continue;
            }
            requests.push(RunRequest {
                automation: a.clone(),
                project,
                item: item.clone(),
                trigger: opts.trigger.clone(),
            });
        }
    }
    Ok(requests)
}

/// Requests for one given item (a dashboard action's input), fanned out
/// over the automation's projects like a fetched item.
pub fn requests_for_item(env: &Env, a: &Automation, item: Item, trigger: &str) -> Result<Vec<RunRequest>> {
    let mut fields = item.fields.clone();
    fields.insert("id".into(), item.id.clone().into());
    let ctx = json!({ "item": fields });
    let projects = a.target_projects(&env.cfg, &ctx)?;
    anyhow::ensure!(!projects.is_empty(), "no project matched this item for `{}`", a.name);
    Ok(projects
        .into_iter()
        .map(|project| RunRequest { automation: a.clone(), project, item: Some(item.clone()), trigger: trigger.into() })
        .collect())
}

/// An item no route matched: it isn't marked seen, so it runs once a route
/// covers it. Record one skipped run, so it shows up in the run history.
fn record_unrouted(db: &Db, a: &Automation, item: &Item, ctx: &serde_json::Value) -> Result<()> {
    use kiwi_core::automation::Route;
    use kiwi_core::db::{new_run_id, Run, RunStatus};
    if db.latest_run_for_item(&a.name, &item.id)?.is_some_and(|r| r.status == RunStatus::Skipped && r.project == "-") {
        return Ok(()); // already recorded
    }
    let reason = match &a.meta.route {
        Some(Route::Map(m)) => match m.value_of(ctx) {
            Some(v) => format!("no project mapped for {} `{v}`; add it to the automation's mapping and it runs", m.field),
            None => format!("the item has no `{}`, so no project is mapped", m.field),
        },
        _ => "no project matched this item".into(),
    };
    let mut run = Run::new(new_run_id(), &a.name, "-");
    run.item_id = Some(item.id.clone());
    run.item_json = serde_json::to_string(item).ok();
    run.status = RunStatus::Skipped;
    run.reason = Some(reason);
    run.finished_at = Some(chrono::Local::now());
    db.insert_run(&run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A config with one project and a shell connector whose items come from
    /// `items.json` in its folder.
    fn setup(backfill: bool) -> (tempfile::TempDir, Env, Automation) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config");
        let conn = cfg.join("connectors/fake");
        std::fs::create_dir_all(&conn).unwrap();
        std::fs::write(
            cfg.join("kiwi.toml"),
            format!("root = \"{}\"\nnotify = false\n[projects.demo]\npath = \"/tmp\"\n", dir.path().join("root").display()),
        )
        .unwrap();
        std::fs::write(conn.join("connector.toml"), "id = \"fake\"\ncommand = \"run.sh\"\n[provides]\nsources = [\"things\"]\n[sources.things]\nenrich = true\n").unwrap();
        std::fs::write(
            conn.join("run.sh"),
            "#!/bin/sh\nread line\necho \"$line\" >> calls.log\ncase \"$line\" in\n  *'\"op\":\"fetch\"'*) printf '{\"ok\":true,\"items\":%s,\"cursor\":\"c-%s\"}\\n' \"$(cat items.json)\" \"$(wc -l < calls.log | tr -d ' ')\" ;;\n  *'\"op\":\"enrich\"'*) echo '{\"ok\":true,\"item\":{\"id\":\"x\",\"rev\":\"1\",\"fields\":{\"extra\":\"more\"}}}' ;;\n  *) echo '{\"ok\":true,\"protocol\":1}' ;;\nesac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(conn.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        set_items(&conn, &["a", "b", "c"]);
        let env = Env::load(cfg).unwrap();
        let text = format!("---\ntrigger:\n  source: fake.things\n  poll: every 15m\n  backfill: {backfill}\nprojects: [demo]\n---\nDo {{{{ item.id }}}}\n");
        let a = Automation::parse(Path::new("t.md"), &text).unwrap();
        (dir, env, a)
    }

    fn set_items(conn: &Path, ids: &[&str]) {
        let items: Vec<_> = ids.iter().map(|id| json!({ "id": id, "rev": "1", "fields": {} })).collect();
        std::fs::write(conn.join("items.json"), serde_json::to_string(&items).unwrap()).unwrap();
    }

    fn ids(reqs: &[RunRequest]) -> Vec<String> {
        reqs.iter().map(|r| r.item.as_ref().unwrap().id.clone()).collect()
    }

    /// What a finished (succeeded or failed) run records for its item.
    fn finish(db: &Db, reqs: &[RunRequest]) {
        for r in reqs {
            let i = r.item.as_ref().unwrap();
            db.mark_seen(&r.automation.name, &i.id, &i.rev).unwrap();
        }
    }

    #[test]
    fn manual_run_before_the_first_poll_keeps_existing_items_out() {
        let (_d, env, a) = setup(false);
        let db = env.db().unwrap();
        let manual = CollectOpts { item: Some("b".into()), trigger: "manual".into(), ..Default::default() };
        assert_eq!(ids(&collect(&env, &db, &a, &manual).unwrap()), ["b"]);
        // The poll after it must not treat `a` and `c` as new.
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        assert!(collect(&env, &db, &a, &poll).unwrap().is_empty());
        // Items that appear later do run.
        set_items(&env.paths.connectors_dir().join("fake"), &["a", "b", "c", "d"]);
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["d"]);
    }

    #[test]
    fn unmatched_items_are_recorded_once_and_run_when_mapped() {
        let (_d, env, _) = setup(true);
        let db = env.db().unwrap();
        let routed = |rules: &str| {
            let text = format!("---\ntrigger:\n  source: fake.things\n  poll: every 15m\nroute:\n  field: id\n  map: [{rules}]\n---\nDo it\n");
            Automation::parse(Path::new("t.md"), &text).unwrap()
        };
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        let a = routed("{ value: a, project: demo }");
        let reqs = collect(&env, &db, &a, &poll).unwrap();
        assert_eq!(ids(&reqs), ["a"]);
        finish(&db, &reqs);
        let skipped = db.list_runs(&Default::default()).unwrap();
        assert_eq!(skipped.len(), 2, "b and c recorded as skipped");
        assert!(skipped[0].reason.as_deref().unwrap().contains("no project mapped for id"), "{:?}", skipped[0].reason);
        // Polling again doesn't record them again.
        assert!(collect(&env, &db, &a, &poll).unwrap().is_empty());
        assert_eq!(db.list_runs(&Default::default()).unwrap().len(), 2);
        // Once mapped, b runs; c is still waiting.
        let a = routed("{ value: a, project: demo }, { value: b, project: demo }");
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["b"]);
    }

    #[test]
    fn polls_send_the_cursor_back_and_items_are_enriched() {
        let (_d, env, a) = setup(true);
        let db = env.db().unwrap();
        let conn = env.paths.connectors_dir().join("fake");
        let calls = || std::fs::read_to_string(conn.join("calls.log")).unwrap_or_default();
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        let reqs = collect(&env, &db, &a, &poll).unwrap();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].item.as_ref().unwrap().fields["extra"], "more", "enriched before running");
        let first_fetch = calls().lines().next().unwrap().to_string();
        assert!(!first_fetch.contains("cursor"), "the first poll has no cursor: {first_fetch}");
        collect(&env, &db, &a, &poll).unwrap();
        let second_fetch = calls().lines().filter(|l| l.contains("\"op\":\"fetch\"")).nth(1).unwrap().to_string();
        assert!(second_fetch.contains("\"cursor\":\"c-"), "the next poll sends it back: {second_fetch}");
        // Manual runs fetch everything.
        let manual = CollectOpts { trigger: "manual".into(), ..Default::default() };
        collect(&env, &db, &a, &manual).unwrap();
        assert!(!calls().lines().filter(|l| l.contains("\"op\":\"fetch\"")).last().unwrap().contains("cursor"));
        // A different query drops the cursor.
        let mut b = a.clone();
        b.meta.trigger.query = json!({ "label": "x" });
        collect(&env, &db, &b, &poll).unwrap();
        assert!(!calls().lines().filter(|l| l.contains("\"op\":\"fetch\"")).last().unwrap().contains("cursor"));
    }

    #[test]
    fn with_backfill_a_manual_run_leaves_the_rest_for_the_poll() {
        let (_d, env, a) = setup(true);
        let db = env.db().unwrap();
        let manual = CollectOpts { item: Some("b".into()), trigger: "manual".into(), ..Default::default() };
        let reqs = collect(&env, &db, &a, &manual).unwrap();
        assert_eq!(ids(&reqs), ["b"]);
        finish(&db, &reqs);
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["a", "c"]);
    }

    #[test]
    fn items_run_again_until_their_run_finishes() {
        let (_d, env, a) = setup(true);
        let db = env.db().unwrap();
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        let reqs = collect(&env, &db, &a, &poll).unwrap();
        assert_eq!(ids(&reqs), ["a", "b", "c"]);
        // `a` is still queued, `b` finished, `c` never started (e.g. kiwi stopped).
        crate::run::prepare(&env, &reqs[0]).unwrap();
        finish(&db, &reqs[1..2]);
        // The cursor would hide the items; a crash drops it (fail_interrupted).
        db.set_cursor(&a.name, "", None).unwrap();
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["c"], "queued `a` isn't started twice");
        // Once kiwi restarts, the interrupted `a` runs again too.
        assert_eq!(db.fail_interrupted().unwrap(), 1);
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["a", "c"]);
    }
}
