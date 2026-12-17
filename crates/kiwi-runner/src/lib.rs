//! Executes kiwi runs: bare mirrors, worktrees, isolation, Claude sessions,
//! actions and cleanup.

pub mod claude;
pub mod git;
pub mod isolation;
pub mod notify;
pub mod pr;
pub mod proxy;
pub mod run;
pub mod signin;
pub mod transcript;
pub mod trigger;

pub use run::{execute, prepare, Env, RunRequest};
