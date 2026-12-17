//! The Claude sign-in: a banner on every page when it has expired or is about
//! to, a button that renews it in the browser, and rerunning what failed.

use crate::app::{KiwiApp, Msg, Page};
use crate::widgets::{self, ERR, OK, RUN, WARN};
use chrono::{DateTime, Local};
use eframe::egui::{Color32, RichText, Ui};
use kiwi_core::db::{Run, RunFilter};
use kiwi_runner::signin::{self, Login, Status};
use std::time::{Duration, Instant};

/// Warn this long before the sign-in ends.
const WARN_BEFORE: chrono::Duration = chrono::Duration::days(3);

/// Names in the database's cursor table, for things to remember.
const DISMISSED: &str = "kiwi:sign-in-dismissed";
const WARNED: &str = "kiwi:sign-in-warned";

#[derive(Default)]
pub struct SignInState {
    /// `None` until the first check answers (or when it can't).
    pub status: Option<Status>,
    checked: Option<Instant>,
    pub checking: bool,
    login: Option<Login>,
    error: Option<String>,
    /// Runs to redo after signing in, newest first.
    to_rerun: Vec<Run>,
    /// The newest of them at the last check: a new one means check again.
    checked_failure: Option<String>,
}

enum Action {
    SignIn,
    Cancel,
    Rerun,
    Dismiss,
    Settings,
}

impl SignInState {
    pub fn signed_out(&self) -> bool {
        self.status.as_ref().is_some_and(|s| !s.signed_in)
    }

    fn expires_soon(&self) -> Option<DateTime<Local>> {
        let s = self.status.as_ref().filter(|s| s.signed_in)?;
        s.expires_at.filter(|t| *t - Local::now() < WARN_BEFORE)
    }
}

fn runs(n: usize) -> String {
    if n == 1 { "1 run".into() } else { format!("{n} runs") }
}

fn time_left(t: DateTime<Local>) -> String {
    let h = (t - Local::now()).num_hours();
    match h {
        ..1 => "within the hour".into(),
        1 => "in 1 hour".into(),
        2..48 => format!("in {h} hours"),
        _ => format!("in {} days", h / 24),
    }
}

impl KiwiApp {
    /// Runs use the token from the settings instead of the sign-in.
    fn uses_token(&self) -> bool {
        self.env.as_ref().is_some_and(|e| e.cfg.claude_token.is_some())
    }

    /// Update the runs to redo, and check the sign-in when it's time: at the
    /// start, after a run failed on it, and now and then.
    pub fn refresh_sign_in(&mut self) {
        let Some(env) = self.env.clone() else { return };
        if let Ok(db) = env.db() {
            let dismissed = db.cursor(DISMISSED, "at").ok().flatten().and_then(|s| DateTime::parse_from_rfc3339(&s).ok());
            let all = db.list_runs(&RunFilter { limit: Some(200), ..Default::default() }).unwrap_or_default();
            self.sign_in.to_rerun = signin::to_rerun(&all)
                .into_iter()
                .filter(|r| dismissed.is_none_or(|d| r.created_at > d))
                .filter(|r| self.automations.iter().any(|a| a.name == r.automation))
                .cloned()
                .collect();
        }
        let s = &mut self.sign_in;
        let newest = s.to_rerun.first().map(|r| r.id.clone());
        // While signed out, look often: the user may sign in from a terminal.
        let every = Duration::from_secs(if s.signed_out() { 30 } else { 30 * 60 });
        let due = s.checked.is_none_or(|t| t.elapsed() > every) || (newest.is_some() && newest != s.checked_failure);
        if self.uses_token() || self.sign_in.checking || self.sign_in.login.is_some() || !due {
            return;
        }
        let s = &mut self.sign_in;
        s.checking = true;
        s.checked = Some(Instant::now());
        s.checked_failure = newest;
        self.spawn(move || Msg::SignInStatus(signin::status(&env).map_err(|e| format!("{e:#}"))));
    }

    pub fn on_sign_in_status(&mut self, r: Result<Status, String>) {
        self.sign_in.checking = false;
        match r {
            Ok(s) => self.sign_in.status = Some(s),
            Err(e) => tracing::warn!("checking the Claude sign-in: {e}"),
        }
        // One notification per sign-in that is about to end.
        let (Some(t), Some(env)) = (self.sign_in.expires_soon(), self.env.clone()) else { return };
        let Ok(db) = env.db() else { return };
        let stamp = t.to_rfc3339();
        if env.cfg.notify && db.cursor(WARNED, "expires").ok().flatten().as_deref() != Some(stamp.as_str()) {
            let _ = db.set_cursor(WARNED, "expires", Some(&stamp));
            std::thread::spawn(move || {
                kiwi_runner::notify::send(&format!("Claude sign-in expires {}", time_left(t)), "Open Kiwi to renew it, so your automations keep running.")
            });
        }
    }

    /// Open the browser to sign in, and wait for it in the background.
    pub fn start_sign_in(&mut self) {
        let Some(env) = self.env.clone() else { return };
        if self.sign_in.login.is_some() {
            return;
        }
        self.sign_in.error = None;
        match Login::start(&env) {
            Ok(login) => {
                self.sign_in.login = Some(login.clone());
                self.spawn(move || Msg::SignInDone(login.wait(&env).map_err(|e| format!("{e:#}"))));
            }
            Err(e) => self.sign_in.error = Some(format!("{e:#}")),
        }
    }

    /// Stop a sign-in that waits for the browser.
    pub fn cancel_sign_in(&mut self) {
        if let Some(l) = self.sign_in.login.take() {
            l.cancel();
        }
    }

    pub fn on_sign_in_done(&mut self, r: Result<Status, String>) {
        let cancelled = self.sign_in.login.take().is_none();
        match r {
            Ok(s) => {
                self.sign_in.status = Some(s);
                self.sign_in.checked = Some(Instant::now());
                self.toast("Signed in to Claude", false);
            }
            Err(_) if cancelled => {}
            Err(e) => self.sign_in.error = Some(e),
        }
    }

    fn rerun_signed_out(&mut self) {
        let Some(engine) = self.engine.clone() else {
            self.toast("The engine is not running", true);
            return;
        };
        // Oldest first, like they ran the first time.
        let ids: Vec<String> = std::mem::take(&mut self.sign_in.to_rerun).into_iter().rev().map(|r| r.id).collect();
        self.page = Page::Runs;
        self.spawn(move || {
            let errors: Vec<String> = ids.iter().filter_map(|id| engine.rerun(id).err()).map(|e| format!("{e:#}")).collect();
            let started = ids.len() - errors.len();
            match errors.first() {
                None => Msg::Toast(format!("{} started", runs(started)), false),
                Some(e) => Msg::Toast(format!("{} started, {} failed to start: {e}", runs(started), errors.len()), true),
            }
        });
    }

    /// The "Sign in" button belongs on this run's page.
    pub fn offers_sign_in(&self, run: &Run) -> bool {
        signin::failed_signed_out(run)
            && !self.uses_token()
            && self.sign_in.login.is_none()
            && (self.sign_in.signed_out() || self.sign_in.status.is_none())
    }

    /// One line for the settings page: the state of the sign-in.
    pub fn sign_in_summary(&self) -> String {
        if self.uses_token() {
            return "Not used: runs use the login token below.".into();
        }
        match &self.sign_in.status {
            None => "Checking…".into(),
            Some(s) if !s.signed_in => "Signed out. Runs fail until you sign in.".into(),
            Some(Status { expires_at: Some(t), .. }) => format!("Signed in until {}.", t.format("%-d %B %Y")),
            Some(_) => "Signed in.".into(),
        }
    }

    pub fn signing_in(&self) -> bool {
        self.sign_in.login.is_some()
    }

    /// The banner at the top of every page; nothing when all is well.
    pub fn sign_in_banner(&mut self, ui: &mut Ui) {
        let s = &self.sign_in;
        let n = s.to_rerun.len();
        let mut buttons: Vec<(String, Action)> = vec![];
        let (color, title, mut text): (Color32, String, String);
        if s.login.is_some() {
            (color, title) = (RUN, "Finish signing in in your browser".into());
            text = "Kiwi continues when you have approved it there.".into();
            buttons.push(("Cancel".into(), Action::Cancel));
        } else if self.uses_token() {
            if n == 0 {
                return;
            }
            (color, title) = (ERR, "Claude didn't accept the login token".into());
            text = format!("{} failed. Replace or remove the token in Settings, then rerun.", runs(n));
            buttons.push(("Open Settings".into(), Action::Settings));
            buttons.push((format!("Rerun {}", runs(n)), Action::Rerun));
            buttons.push(("Dismiss".into(), Action::Dismiss));
        } else if s.signed_out() {
            (color, title) = (ERR, "Claude sign-in expired".into());
            text = match n {
                0 => "Automations can't run until you sign in again.".into(),
                _ => format!("{} failed. Sign in again, then you can rerun {}.", runs(n), if n == 1 { "it" } else { "them" }),
            };
            buttons.push(("Sign in".into(), Action::SignIn));
        } else if let (Some(st), true) = (&s.status, n > 0) {
            debug_assert!(st.signed_in);
            (color, title) = (OK, "You're signed in to Claude".into());
            text = format!("{} failed on an expired sign-in.", runs(n));
            buttons.push((format!("Rerun {}", runs(n)), Action::Rerun));
            // The status can say "signed in" for a login Claude refuses.
            buttons.push(("Sign in again".into(), Action::SignIn));
            buttons.push(("Dismiss".into(), Action::Dismiss));
        } else if let Some(t) = s.expires_soon() {
            (color, title) = (WARN, format!("Claude sign-in expires {}", time_left(t)));
            text = "Renew it now, so your automations keep running.".into();
            buttons.push(("Renew".into(), Action::SignIn));
        } else {
            return;
        }
        if let Some(e) = &s.error {
            text = format!("{e}. Try again.");
        }

        let mut action = None;
        widgets::banner(ui, color, &title, &text, |ui| {
            // Right to left: the first button is the main one.
            for (i, (label, a)) in buttons.into_iter().enumerate() {
                let primary = i == 0 && !matches!(a, Action::Cancel);
                let r = if primary { widgets::primary_button(ui, &label) } else { ui.button(RichText::new(&label)) };
                if r.clicked() {
                    action = Some(a);
                }
            }
        });
        ui.add_space(16.0);
        match action {
            Some(Action::SignIn) => self.start_sign_in(),
            Some(Action::Cancel) => self.cancel_sign_in(),
            Some(Action::Rerun) => self.rerun_signed_out(),
            Some(Action::Settings) => self.page = Page::Settings,
            Some(Action::Dismiss) => {
                if let Some(db) = self.env.as_ref().and_then(|e| e.db().ok()) {
                    let _ = db.set_cursor(DISMISSED, "at", Some(&Local::now().to_rfc3339()));
                }
                self.sign_in.to_rerun.clear();
            }
            None => {}
        }
        if self.signing_in() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }
}
