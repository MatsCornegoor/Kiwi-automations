//! `kiwi` — local Claude Code automations.

mod automations;
mod init;
mod connectors;
mod pretty;
mod runs;
mod selftest;
mod service;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kiwi", version, about = "Local Claude Code automations: connectors trigger isolated, sandboxed Claude sessions in git worktrees")]
struct Cli {
    /// Config folder (default ~/.config/kiwi, or $KIWI_CONFIG_DIR).
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create kiwi.toml, install built-in connectors and an example automation.
    Init {
        /// Overwrite built-in connector files with the bundled versions.
        #[arg(long)]
        force: bool,
    },
    /// Run the engine headless in the foreground (servers; the Kiwi app runs it otherwise).
    Up {
        /// Skip `kiwi doctor` checks.
        #[arg(long)]
        no_check: bool,
    },
    /// Start kiwi at login (the Kiwi app if installed, otherwise headless `kiwi up`).
    Install,
    /// Stop starting kiwi at login.
    Uninstall,
    /// Pause scheduling in the running app/engine (manual runs still work).
    Pause,
    /// Resume scheduling.
    Resume,
    /// Daemon state, active runs and next fire times.
    Status,
    /// Check that claude, git, the sandbox, config and connectors work.
    Doctor,
    /// Manage automations.
    #[command(subcommand, alias = "a")]
    Automations(automations::Cmd),
    /// Recent runs.
    Runs(runs::RunsArgs),
    /// Show a run's logs.
    Logs(runs::LogsArgs),
    /// Run a previous run again with the same inputs.
    Rerun {
        run: String,
        /// Run in this process instead of the daemon.
        #[arg(long)]
        here: bool,
    },
    /// Open a run's worktree in your editor (or Orca).
    Open {
        run: String,
        /// Add the worktree to Orca instead.
        #[arg(long)]
        orca: bool,
    },
    /// Manage connectors (data sources and actions).
    #[command(subcommand, alias = "p")]
    Connector(connectors::Cmd),
    /// Run real Claude sessions that try to escape the isolation and check they fail.
    Selftest {
        /// Model for the probe sessions.
        #[arg(long, default_value = "haiku")]
        model: String,
        /// Also test `isolation: strict`.
        #[arg(long)]
        strict: bool,
        /// Keep the temporary project and runs.
        #[arg(long)]
        keep: bool,
    },
}

fn main() {
    // Behave like other CLI tools when piped into `head` etc.
    #[cfg(unix)]
    unsafe {
        extern "C" {
            fn signal(sig: i32, handler: usize) -> usize;
        }
        signal(13 /* SIGPIPE */, 0 /* SIG_DFL */);
    }
    let cli = Cli::parse();
    // `kiwi up` runs the daemon in the foreground: show its log.
    let default_level = if matches!(cli.cmd, Cmd::Up { .. }) { "info" } else { "warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("KIWI_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level)),
        )
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let config_dir = cli
        .config_dir
        .map(|p| kiwi_core::paths::expand(&p.to_string_lossy()))
        .unwrap_or_else(kiwi_core::Paths::config_dir_default);
    match cli.cmd {
        Cmd::Init { force } => init::run(&config_dir, force),
        Cmd::Up { no_check } => service::up(&config_dir, no_check),
        Cmd::Pause => service::pause(&config_dir, true),
        Cmd::Resume => service::pause(&config_dir, false),
        Cmd::Install => service::install(&config_dir),
        Cmd::Uninstall => service::uninstall(),
        Cmd::Status => service::status(&config_dir),
        Cmd::Doctor => service::doctor(&config_dir),
        Cmd::Automations(c) => automations::run(&config_dir, c),
        Cmd::Runs(a) => runs::list(&config_dir, a),
        Cmd::Logs(a) => runs::logs(&config_dir, a),
        Cmd::Rerun { run, here } => runs::rerun(&config_dir, &run, here),
        Cmd::Open { run, orca } => runs::open(&config_dir, &run, orca),
        Cmd::Connector(c) => connectors::run(&config_dir, c),
        Cmd::Selftest { model, strict, keep } => selftest::run(&config_dir, &model, strict, keep),
    }
}
