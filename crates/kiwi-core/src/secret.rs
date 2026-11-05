//! Resolve secret references used in kiwi.toml.
//!
//! - `keychain:<service>`  → macOS keychain generic password (`security`)
//! - `env:<VAR>`           → environment variable
//! - `cmd:<shell command>` → stdout of a command (e.g. `cmd:gh auth token`)
//! - anything else         → the literal value

use anyhow::{bail, Context, Result};
use std::process::Command;

/// Store a secret in the macOS keychain under `service` and return the
/// reference to put in kiwi.toml (`keychain:<service>`).
pub fn store_keychain(service: &str, value: &str) -> Result<String> {
    let out = Command::new("security")
        .args(["add-generic-password", "-U", "-a", "kiwi", "-s", service, "-w", value])
        .output()
        .context("running `security`")?;
    if !out.status.success() {
        bail!("storing `{service}` in the keychain failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(format!("keychain:{service}"))
}

pub fn is_reference(value: &str) -> bool {
    value.starts_with("keychain:") || value.starts_with("env:") || value.starts_with("cmd:")
}

pub fn resolve(value: &str) -> Result<String> {
    if let Some(service) = value.strip_prefix("keychain:") {
        let out = Command::new("security")
            .args(["find-generic-password", "-s", service, "-w"])
            .output()
            .context("running `security`")?;
        if !out.status.success() {
            bail!(
                "keychain item `{service}` not found (add it with: security add-generic-password -s {service} -a kiwi -w <secret>)"
            );
        }
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    if let Some(var) = value.strip_prefix("env:") {
        return std::env::var(var).with_context(|| format!("environment variable `{var}` not set"));
    }
    if let Some(cmd) = value.strip_prefix("cmd:") {
        let out = Command::new("sh").arg("-c").arg(cmd).output().context("running secret command")?;
        if !out.status.success() {
            bail!("secret command `{cmd}` failed");
        }
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    Ok(value.to_string())
}

/// Resolve every string value in a JSON object that is a secret reference.
pub fn resolve_map(map: &mut serde_json::Map<String, serde_json::Value>) -> Result<()> {
    for (k, v) in map.iter_mut() {
        if let serde_json::Value::String(s) = v {
            if is_reference(s) {
                *s = resolve(s).with_context(|| format!("resolving `{k}`"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_env() {
        assert_eq!(resolve("plain").unwrap(), "plain");
        std::env::set_var("KIWI_TEST_SECRET", "s3cret");
        assert_eq!(resolve("env:KIWI_TEST_SECRET").unwrap(), "s3cret");
        assert_eq!(resolve("cmd:echo hi").unwrap(), "hi");
    }
}
