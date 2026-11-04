//! Core of flow: configuration, automations, schedules, connectors and state.

pub mod automation;
pub mod builtin;
pub mod config;
pub mod config_edit;
pub mod db;
pub mod paths;
pub mod connector;
pub mod schedule;
pub mod secret;
pub mod skills;
pub mod template;

pub use automation::Automation;
pub use config::FlowConfig;
pub use db::Db;
pub use paths::Paths;
