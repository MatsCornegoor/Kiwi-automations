//! `flow` — local Claude Code automations.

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
#[command(name = "flow", version, about = "Local Claude Code automations: connectors trigger isolated, sandboxed Claude sessions in git worktrees")]
struct Cli {
    /// Config folder (default ~/.config/flow, or $FLOW_CONFIG_DIR).
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create flow.toml, install built-in connectors and an example automation.
    Init {
        /// Overwrite built-in connector files with the bundled versions.
        #[arg(long)]
        force: bool,
    },
    /// Run the engine headless in the foreground (servers; the Flow app runs it otherwise).
    Up {
        /// Skip `flow doctor` checks.
        #[arg(long)]
        no_check: bool,
    },
    /// Start flow at login (the Flow app if installed, otherwise headless `flow up`).
    Install,
    /// Stop starting flow at login.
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
    /// Manage Flow's bundled Claude skills (e.g. flow-pr).
    #[command(subcommand)]
    Skill(SkillCmd),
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
    // `flow up` runs the daemon in the foreground: show its log.
    let default_level = if matches!(cli.cmd, Cmd::Up { .. }) { "info" } else { "warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("FLOW_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level)),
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
        .map(|p| flow_core::paths::expand(&p.to_string_lossy()))
        .unwrap_or_else(flow_core::Paths::config_dir_default);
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
        Cmd::Skill(c) => skill(&config_dir, c),
        Cmd::Selftest { model, strict, keep } => selftest::run(&config_dir, &model, strict, keep),
    }
}

#[derive(Subcommand)]
enum SkillCmd {
    /// Bundled and installed skills.
    List,
    /// Install (or reset) a bundled skill.
    Install {
        name: String,
        /// Also copy it to ~/.claude/skills for your own Claude Code sessions.
        #[arg(long)]
        claude: bool,
    },
    Remove { name: String },
}

fn skill(config_dir: &std::path::Path, cmd: SkillCmd) -> Result<()> {
    use flow_core::skills::{self, Status};
    let env = flow_runner::Env::load(config_dir.to_path_buf())?;
    let dir = env.paths.skills_dir();
    match cmd {
        SkillCmd::List => {
            for s in skills::BUNDLED {
                let st = match skills::status(s, &dir) {
                    Status::Installed => "installed",
                    Status::Modified => "installed (modified)",
                    Status::NotInstalled => "not installed",
                };
                println!("{:<14} {:<22} {}", s.name, st, s.description);
            }
            for i in skills::list(&dir).into_iter().filter(|i| skills::bundled(&i.name).is_none()) {
                println!("{:<14} {:<22} {}", i.name, "yours", i.description.unwrap_or_default());
            }
        }
        SkillCmd::Install { name, claude } => {
            let s = skills::bundled(&name).ok_or_else(|| anyhow::anyhow!("no bundled skill `{name}` (see `flow skill list`)"))?;
            println!("installed {}", skills::install(s, &dir)?.display());
            if claude {
                println!("installed {}", skills::install(s, &skills::claude_skills_dir())?.display());
            }
        }
        SkillCmd::Remove { name } => {
            skills::remove(&name, &dir)?;
            println!("removed {name}");
        }
    }
    Ok(())
}
