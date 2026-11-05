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

/// Fetch items for a source-driven automation.
pub fn fetch(env: &Env, a: &Automation) -> Result<Vec<Item>> {
    let Some((connector_id, source)) = a.source() else { return Ok(vec![]) };
    let connector = env.registry.require(connector_id)?;
    let config = env.cfg.connector_config(connector_id)?;
    connector.fetch(source, &a.meta.trigger.query, config).with_context(|| format!("fetching {connector_id}.{source}"))
}

/// Decide which items are new, then build one request per item × project.
pub fn collect(env: &Env, db: &Db, a: &Automation, opts: &CollectOpts) -> Result<Vec<RunRequest>> {
    let items: Vec<Option<Item>> = if a.source().is_some() {
        let fetched = fetch(env, a)?;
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
            let seen = db.offer_item(&a.name, &item.id, &item.rev)?;
            if !wanted {
                continue;
            }
            let fire = opts.ignore_dedupe
                || opts.item.is_some()
                || match seen {
                    Seen::New => !first_poll || a.meta.trigger.backfill,
                    Seen::Changed => a.meta.retrigger == Retrigger::OnChange,
                    Seen::Unchanged => false,
                };
            if fire {
                out.push(Some(item));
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
        }
        for project in projects {
            if opts.project.as_deref().is_some_and(|p| p != project) {
                continue;
            }
            if !env.cfg.projects.contains_key(&project) {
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
        std::fs::write(conn.join("connector.toml"), "id = \"fake\"\ncommand = \"run.sh\"\n[provides]\nsources = [\"things\"]\n").unwrap();
        std::fs::write(
            conn.join("run.sh"),
            "#!/bin/sh\nread line\ncase \"$line\" in\n  *fetch*) printf '{\"ok\":true,\"items\":%s}\\n' \"$(cat items.json)\" ;;\n  *) echo '{\"ok\":true,\"protocol\":1}' ;;\nesac\n",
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
    fn with_backfill_a_manual_run_leaves_the_rest_for_the_poll() {
        let (_d, env, a) = setup(true);
        let db = env.db().unwrap();
        let manual = CollectOpts { item: Some("b".into()), trigger: "manual".into(), ..Default::default() };
        assert_eq!(ids(&collect(&env, &db, &a, &manual).unwrap()), ["b"]);
        let poll = CollectOpts { trigger: "poll".into(), ..Default::default() };
        assert_eq!(ids(&collect(&env, &db, &a, &poll).unwrap()), ["a", "c"]);
    }
}
