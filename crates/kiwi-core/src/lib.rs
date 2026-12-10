//! Core of kiwi: configuration, automations, schedules, connectors and state.

pub mod automation;
pub mod builtin;
pub mod config;
pub mod config_edit;
pub mod mcp_setup;
pub mod db;
pub mod paths;
pub mod connector;
pub mod dashboard;
pub mod lookup;
pub mod schedule;
pub mod scripts;
pub mod secret;
pub mod skills;
pub mod template;

pub use automation::Automation;
pub use config::KiwiConfig;
pub use db::Db;
pub use paths::Paths;
