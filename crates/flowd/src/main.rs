//! `flowd` — the flow daemon. Normally started by launchd (`flow install`).

use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("FLOW_LOG").unwrap_or_else(|_| EnvFilter::new("info")))
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();
    let mut args = std::env::args().skip(1);
    let mut config_dir = flow_core::Paths::config_dir_default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config-dir" => config_dir = flow_core::paths::expand(&args.next().unwrap_or_default()),
            "-h" | "--help" => {
                println!("flowd [--config-dir DIR]\n\nThe flow daemon: runs scheduled and polled automations.\nUsually managed by `flow install`.");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("flowd {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(flowd::serve(config_dir))
}
