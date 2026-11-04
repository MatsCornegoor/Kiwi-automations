//! Core of flow: configuration, automations, schedules, plugins and state.

pub mod automation;
pub mod builtin;
pub mod config;
pub mod db;
pub mod paths;
pub mod plugin;
pub mod schedule;
pub mod secret;
pub mod template;

pub use automation::Automation;
pub use config::FlowConfig;
pub use db::Db;
pub use paths::Paths;
