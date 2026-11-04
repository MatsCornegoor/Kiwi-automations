//! Turning automations into run requests: fetch from the source connector,
//! dedupe, fan out over projects.

use crate::run::{Env, RunRequest};
use anyhow::{Context, Result};
use flow_core::automation::Retrigger;
use flow_core::db::Seen;
use flow_core::{Automation, Db};
use flow_connector_sdk::Item;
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
        let mut out = vec![];
        for item in fetched {
            if opts.item.as_deref().is_some_and(|id| id != item.id) {
                continue;
            }
            let seen = db.offer_item(&a.name, &item.id, &item.rev)?;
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
