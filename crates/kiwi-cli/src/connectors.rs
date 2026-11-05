use anyhow::{bail, Context, Result};
use clap::Subcommand;
use kiwi_core::builtin;
use kiwi_core::config::is_valid_name;
use kiwi_core::connector::{Connector, Registry};
use kiwi_runner::Env;
use std::path::Path;
use std::process::Command;

#[derive(Subcommand)]
pub enum Cmd {
    /// Installed connectors and what they provide.
    List,
    /// Install a connector from a local folder or `git+<url>`.
    Add {
        source: String,
        /// Don't run `cargo build --release` for Rust connectors.
        #[arg(long)]
        no_build: bool,
    },
    /// Copy a connector (with source for built-ins) under a new id you can edit.
    Fork {
        id: String,
        new_id: String,
        #[arg(long)]
        no_build: bool,
    },
    Remove { id: String },
    /// Call a source and print the items.
    Test {
        id: String,
        source: String,
        /// Query as JSON.
        #[arg(long, default_value = "{}")]
        query: String,
    },
    /// Call an action directly (args as JSON).
    Act {
        id: String,
        action: String,
        #[arg(long, default_value = "{}")]
        args: String,
        /// Item as JSON (fields), e.g. '{"repo":"me/x","number":1}'.
        #[arg(long)]
        item: Option<String>,
    },
}

pub fn run(config_dir: &Path, cmd: Cmd) -> Result<()> {
    let env = Env::load(config_dir.to_path_buf())?;
    let dir = env.paths.connectors_dir();
    match cmd {
        Cmd::List => {
            let reg = Registry::load(&dir);
            if reg.connectors.is_empty() {
                println!("no connectors in {} (run `kiwi init`)", dir.display());
            }
            for p in &reg.connectors {
                let m = &p.manifest;
                let status = match p.command_path() {
                    Ok(_) => match p.ping() {
                        Ok(_) => "ok".to_string(),
                        Err(e) => format!("✗ {e:#}"),
                    },
                    Err(e) => format!("✗ {e:#}"),
                };
                println!("{} {} — {}", m.id, m.version, m.description.as_deref().unwrap_or(""));
                if !m.provides.sources.is_empty() {
                    println!("    sources: {}", m.provides.sources.join(", "));
                }
                if !m.provides.actions.is_empty() {
                    println!("    actions: {}", m.provides.actions.join(", "));
                }
                if !m.provides.skills.is_empty() {
                    println!("    skills:  {}", m.provides.skills.join(", "));
                }
                if m.provides.mcp {
                    println!("    mcp:     yes");
                }
                println!("    status:  {status}");
            }
            for (p, e) in &reg.errors {
                println!("✗ {}: {e}", p.display());
            }
            Ok(())
        }
        Cmd::Add { source, no_build } => {
            let c = add(&dir, &source, !no_build)?;
            println!("installed {} → {}", c.id(), c.dir.display());
            Ok(())
        }
        Cmd::Fork { id, new_id, no_build } => {
            let c = fork(&dir, &id, &new_id, !no_build)?;
            println!("forked {id} → {}", c.dir.display());
            println!("edit {}/src and rebuild with `cargo build --release` there", c.dir.display());
            println!("use it in automations as `{new_id}.<source>` / `{new_id}.<action>`");
            Ok(())
        }
        Cmd::Remove { id } => {
            let reg = Registry::load(&dir);
            let p = reg.require(&id)?;
            std::fs::remove_dir_all(&p.dir)?;
            println!("removed {id}");
            Ok(())
        }
        Cmd::Test { id, source, query } => {
            let p = env.registry.require(&id)?;
            let q: serde_json::Value = serde_json::from_str(&query).context("--query must be JSON")?;
            let items = p.fetch(&source, &q, env.cfg.connector_config(&id)?)?;
            println!("{}", serde_json::to_string_pretty(&items)?);
            eprintln!("{} item(s)", items.len());
            Ok(())
        }
        Cmd::Act { id, action, args, item } => {
            let p = env.registry.require(&id)?;
            let args: serde_json::Value = serde_json::from_str(&args).context("--args must be JSON")?;
            let item = item
                .map(|s| -> Result<kiwi_connector_sdk::Item> {
                    let fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&s).context("--item must be a JSON object")?;
                    Ok(kiwi_connector_sdk::Item { id: "manual".into(), rev: String::new(), fields })
                })
                .transpose()?;
            let r = p.act(&action, item, Default::default(), args, env.cfg.connector_config(&id)?)?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(())
        }
    }
}

/// Install a connector from a local folder or `git+<url>` into `dir`.
pub fn add(dir: &Path, source: &str, build_it: bool) -> Result<Connector> {
    let tmp = dir.join(".incoming");
    let _ = std::fs::remove_dir_all(&tmp);
    if let Some(url) = source.strip_prefix("git+") {
        let out = Command::new("git").args(["clone", "--depth", "1", url]).arg(&tmp).output()?;
        if !out.status.success() {
            bail!("git clone failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let _ = std::fs::remove_dir_all(tmp.join(".git"));
    } else {
        let src = kiwi_core::paths::expand(source);
        if !src.join("connector.toml").exists() {
            bail!("{} has no connector.toml", src.display());
        }
        copy_dir(&src, &tmp)?;
    }
    let p = Connector::load(&tmp).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&tmp);
    })?;
    let dest = dir.join(p.id());
    if dest.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
        bail!("connector `{}` is already installed (remove it first)", p.id());
    }
    std::fs::rename(&tmp, &dest)?;
    if build_it {
        build(&dest)?;
    }
    Connector::load(&dest)
}

/// Copy a connector (with source for built-ins) under a new id.
pub fn fork(dir: &Path, id: &str, new_id: &str, build_it: bool) -> Result<Connector> {
    if !is_valid_name(new_id) {
        bail!("new id may only contain letters, digits, `-` and `_`");
    }
    let dest = dir.join(new_id);
    if dest.exists() {
        bail!("{} already exists", dest.display());
    }
    if let Some(b) = builtin::get(id) {
        builtin::write_fork(b, &dest, new_id)?;
    } else {
        let reg = Registry::load(dir);
        let p = reg.require(id)?;
        copy_dir(&p.dir, &dest)?;
        let manifest = std::fs::read_to_string(dest.join("connector.toml"))?;
        std::fs::write(dest.join("connector.toml"), builtin::rename_manifest(&manifest, new_id, &p.manifest.command))?;
    }
    if build_it {
        build(&dest)?;
    }
    Connector::load(&dest)
}

/// `cargo build --release` for Rust connectors. Output is captured (never
/// printed, so the MCP server's stdout stays clean). Returns whether it built.
pub fn build(dir: &Path) -> Result<bool> {
    if !dir.join("Cargo.toml").exists() {
        return Ok(false);
    }
    let out = Command::new("cargo").args(["build", "--release", "--quiet"]).current_dir(dir).output().context("running cargo")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(60).collect();
        bail!("cargo build failed in {}:\n{}", dir.display(), tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
    }
    Ok(true)
}

pub fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        let to = dest.join(&name);
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}
