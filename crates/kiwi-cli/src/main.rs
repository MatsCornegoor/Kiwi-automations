//! `kiwi` — local Claude Code automations.

mod automations;
mod init;
mod connectors;
mod mcp;
mod mcp_dashboard;
mod mcp_tools;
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
    /// MCP server for Claude Code: control kiwi and build connectors from Claude.
    Mcp {
        #[command(subcommand)]
        action: Option<McpCmd>,
    },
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

#[derive(Subcommand)]
enum McpCmd {
    /// Serve MCP over stdio (what Claude Code runs; the default).
    Serve,
    /// Add the server to Claude Code for all your projects (`claude mcp add --scope user`).
    Install,
    /// Print the `claude mcp add` command instead of running it.
    Command,
    /// The server a run gets to publish its dashboard snapshot (started by kiwi).
    #[command(hide = true)]
    Dashboard {
        #[arg(long)]
        automation: String,
        #[arg(long)]
        run: String,
        /// The kiwi root (runs don't inherit kiwi's environment).
        #[arg(long)]
        root: PathBuf,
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
        // stderr, so `kiwi mcp` keeps stdout for the protocol.
        .with_writer(std::io::stderr)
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
        Cmd::Mcp { action } => match action.unwrap_or(McpCmd::Serve) {
            McpCmd::Serve => mcp::serve(&config_dir),
            McpCmd::Install => mcp_install(&config_dir),
            McpCmd::Command => {
                println!("{}", kiwi_core::mcp_setup::shell_command(&std::env::current_exe()?, &config_dir));
                Ok(())
            }
            McpCmd::Dashboard { automation, run, root } => mcp_dashboard::serve(mcp_dashboard::Ctx {
                paths: kiwi_core::Paths::new(config_dir, root),
                automation,
                run_id: run,
            }),
        },
        Cmd::Selftest { model, strict, keep } => selftest::run(&config_dir, &model, strict, keep),
    }
}

fn mcp_install(config_dir: &std::path::Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    let claude_bin = kiwi_core::KiwiConfig::load(config_dir).ok().and_then(|c| c.claude_bin);
    let claude = kiwi_runner::claude::find_claude(claude_bin.as_deref())?;
    kiwi_core::mcp_setup::register(&claude, &exe, config_dir)?;
    println!("added the kiwi MCP server to Claude Code (user scope)");
    println!("  {}", kiwi_core::mcp_setup::shell_command(&exe, config_dir));
    println!("restart Claude Code, then ask it to build a connector or manage your automations");
    Ok(())
}
