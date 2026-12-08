//! The app runs the engine in-process. If another kiwi instance already owns
//! the socket (e.g. headless `kiwi up`), the app becomes a client of it.

use anyhow::Result;
use kiwi_engine::{Engine, Request, Snapshot};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub enum EngineHandle {
    Local(Arc<Engine>),
    Remote(PathBuf),
}

impl EngineHandle {
    pub fn start(config_dir: PathBuf, socket: PathBuf) -> Result<Self> {
        match Engine::start(config_dir) {
            Ok(e) => Ok(EngineHandle::Local(Arc::new(e))),
            Err(e) if kiwi_engine::request(&socket, &Request::Ping).is_ok() => {
                tracing::warn!("{e:#}; connecting to the running engine instead");
                Ok(EngineHandle::Remote(socket))
            }
            Err(e) => Err(e),
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, EngineHandle::Local(_))
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        match self {
            EngineHandle::Local(e) => Some(e.snapshot()),
            EngineHandle::Remote(s) => {
                let v = kiwi_engine::request(s, &Request::Status).ok()?;
                serde_json::from_value(v).ok()
            }
        }
    }

    fn ids(v: serde_json::Value) -> Vec<String> {
        v["runs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    }

    pub fn trigger(&self, automation: &str, all: bool) -> Result<Vec<String>> {
        match self {
            EngineHandle::Local(e) => e.trigger(automation, all),
            EngineHandle::Remote(s) => Ok(Self::ids(kiwi_engine::request(
                s,
                &Request::Trigger { automation: automation.into(), project: None, item: None, all },
            )?)),
        }
    }

    pub fn run_item(&self, automation: &str, item: kiwi_connector_sdk::Item) -> Result<Vec<String>> {
        match self {
            EngineHandle::Local(e) => e.run_item(automation, item),
            EngineHandle::Remote(s) => Ok(Self::ids(kiwi_engine::request(s, &Request::RunItem { automation: automation.into(), item })?)),
        }
    }

    pub fn rerun(&self, run: &str) -> Result<Vec<String>> {
        match self {
            EngineHandle::Local(e) => e.rerun(run),
            EngineHandle::Remote(s) => Ok(Self::ids(kiwi_engine::request(s, &Request::Rerun { run: run.into() })?)),
        }
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        match self {
            EngineHandle::Local(e) => {
                e.set_paused(paused);
                Ok(())
            }
            EngineHandle::Remote(s) => kiwi_engine::request(s, &Request::Pause { paused }).map(|_| ()),
        }
    }

    pub fn refresh(&self) {
        if let EngineHandle::Local(e) = self {
            e.refresh();
        }
    }
}
