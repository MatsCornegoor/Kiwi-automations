//! Start at login: a launchd agent on macOS, a systemd --user unit on Linux.
//!
//! The agent launches the Kiwi app in the background (menu bar only), or
//! `kiwi up` when no app is installed (headless machines).

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const LABEL: &str = "dev.kiwi.app";

pub fn plist_path() -> PathBuf {
    kiwi_core::paths::home().join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

fn systemd_path() -> PathBuf {
    kiwi_core::paths::home().join(".config/systemd/user/kiwi.service")
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// launchd plist running `program args…`.
pub fn plist(program: &Path, args: &[String], log: &Path, path_env: &str) -> String {
    let mut argv = format!("    <string>{}</string>\n", xml(&program.to_string_lossy()));
    for a in args {
        argv.push_str(&format!("    <string>{}</string>\n", xml(a)));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{argv}  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>30</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>{path}</string>
  </dict>
</dict>
</plist>
"#,
        log = xml(&log.to_string_lossy()),
        path = xml(path_env)
    )
}

fn uid() -> Result<String> {
    let out = Command::new("id").arg("-u").output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn is_installed() -> bool {
    if cfg!(target_os = "macos") {
        plist_path().exists()
    } else {
        systemd_path().exists()
    }
}

/// Register `program args…` to start at login. With `start_now`, also start
/// it immediately (the app passes false: it is already running).
pub fn install(program: &Path, args: &[String], log: &Path, start_now: bool) -> Result<PathBuf> {
    let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    if cfg!(target_os = "macos") {
        let p = plist_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, plist(program, args, log, &path_env))?;
        if start_now {
            let domain = format!("gui/{}", uid()?);
            let _ = Command::new("launchctl").args(["bootout", &format!("{domain}/{LABEL}")]).output();
            let out = Command::new("launchctl").args(["bootstrap", &domain]).arg(&p).output()?;
            if !out.status.success() {
                bail!("launchctl bootstrap failed: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
        }
        Ok(p)
    } else {
        let p = systemd_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        let exec = std::iter::once(program.to_string_lossy().into_owned()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
        std::fs::write(
            &p,
            format!("[Unit]\nDescription=kiwi\n\n[Service]\nExecStart={exec}\nRestart=on-failure\nRestartSec=30\nEnvironment=PATH={path_env}\n\n[Install]\nWantedBy=default.target\n"),
        )?;
        let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
        let enable: &[&str] = if start_now { &["--user", "enable", "--now", "kiwi.service"] } else { &["--user", "enable", "kiwi.service"] };
        let ok = Command::new("systemctl").args(enable).status()?;
        if !ok.success() {
            bail!("systemctl enable failed");
        }
        Ok(p)
    }
}

/// Remove the login item. With `stop`, also stop a running agent.
pub fn uninstall(stop: bool) -> Result<()> {
    if cfg!(target_os = "macos") {
        if stop {
            let _ = Command::new("launchctl").args(["bootout", &format!("gui/{}/{LABEL}", uid()?)]).output();
        }
        let p = plist_path();
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
    } else {
        let args: &[&str] = if stop { &["--user", "disable", "--now", "kiwi.service"] } else { &["--user", "disable", "kiwi.service"] };
        let _ = Command::new("systemctl").args(args).status();
        let p = systemd_path();
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
    }
    Ok(())
}

/// The Kiwi app executable, if installed: next to this binary (inside the
/// bundle) or in /Applications.
pub fn find_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let sibling = exe.parent()?.join("kiwi-app");
    if sibling.is_file() {
        return Some(sibling);
    }
    for dir in ["/Applications", "~/Applications"] {
        let p = kiwi_core::paths::expand(dir).join("Kiwi.app/Contents/MacOS/kiwi-app");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_is_valid() {
        let text = plist(Path::new("/Applications/Kiwi.app/Contents/MacOS/kiwi-app"), &["--background".into()], Path::new("/tmp/f.log"), "/usr/bin:/bin&x");
        assert!(text.contains("<string>--background</string>"));
        assert!(text.contains("/usr/bin:/bin&amp;x"));
        if cfg!(target_os = "macos") {
            let dir = std::env::temp_dir().join(format!("kiwi-plist-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("t.plist");
            std::fs::write(&f, &text).unwrap();
            let ok = Command::new("plutil").arg("-lint").arg(&f).output().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(ok.status.success());
        }
    }
}
