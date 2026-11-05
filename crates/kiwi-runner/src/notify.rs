//! Desktop notifications (best effort).

use std::process::{Command, Stdio};

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn send(title: &str, body: &str) {
    let _ = if cfg!(target_os = "macos") {
        Command::new("osascript")
            .arg("-e")
            .arg(format!("display notification \"{}\" with title \"{}\"", esc(body), esc(title)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    } else {
        Command::new("notify-send").arg(title).arg(body).stdout(Stdio::null()).stderr(Stdio::null()).status()
    };
}
