//! Schedules: presets, cron expressions, RRULEs and fixed intervals.
//!
//! | Syntax                        | Meaning                              |
//! |-------------------------------|--------------------------------------|
//! | `hourly`                      | every hour on the hour               |
//! | `daily` / `daily 08:30`       | every day (default 09:00)            |
//! | `weekdays 09:00`              | Monday–Friday                        |
//! | `weekly` / `weekly mon 09:00` | once a week (default Monday 09:00)   |
//! | `0 9 * * 1-5`                 | cron (5 fields, local time)          |
//! | `RRULE:FREQ=WEEKLY;BYDAY=TU`  | iCalendar RRULE (local time)         |
//! | `every 15m`                   | fixed interval                       |

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Datelike, Duration, Local, TimeZone};

#[derive(Debug, Clone)]
pub enum Schedule {
    Every(Duration),
    Cron(Box<croner::Cron>, String),
    Rrule(Box<rrule::RRuleSet>, String),
}

pub fn parse_duration(s: &str) -> Result<Duration> {
    let s = s.trim();
    let s = s.strip_prefix("every").unwrap_or(s).trim();
    let d = humantime::parse_duration(s).with_context(|| format!("invalid duration `{s}`"))?;
    if d.as_secs() < 60 {
        bail!("intervals must be at least 1 minute");
    }
    Ok(Duration::from_std(d)?)
}

fn parse_time(s: Option<&str>) -> Result<(u32, u32)> {
    let Some(s) = s else { return Ok((9, 0)) };
    let (h, m) = s.split_once(':').ok_or_else(|| anyhow!("expected HH:MM, got `{s}`"))?;
    let (h, m): (u32, u32) = (h.parse()?, m.parse()?);
    if h > 23 || m > 59 {
        bail!("invalid time `{s}`");
    }
    Ok((h, m))
}

fn weekday(s: &str) -> Result<u32> {
    let d = match &s.to_ascii_lowercase()[..s.len().min(3)] {
        "sun" => 0,
        "mon" => 1,
        "tue" => 2,
        "wed" => 3,
        "thu" => 4,
        "fri" => 5,
        "sat" => 6,
        _ => bail!("unknown weekday `{s}`"),
    };
    Ok(d)
}

/// Expand presets into a cron expression; `None` if not a preset.
fn preset_to_cron(s: &str) -> Result<Option<String>> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let Some(first) = parts.first() else { bail!("empty schedule") };
    Ok(Some(match *first {
        "hourly" if parts.len() == 1 => "0 * * * *".into(),
        "daily" if parts.len() <= 2 => {
            let (h, m) = parse_time(parts.get(1).copied())?;
            format!("{m} {h} * * *")
        }
        "weekdays" if parts.len() <= 2 => {
            let (h, m) = parse_time(parts.get(1).copied())?;
            format!("{m} {h} * * 1-5")
        }
        "weekly" if parts.len() <= 3 => {
            let (day, time) = match parts.len() {
                1 => (1, None),
                2 if parts[1].contains(':') => (1, Some(parts[1])),
                2 => (weekday(parts[1])?, None),
                _ => (weekday(parts[1])?, Some(parts[2])),
            };
            let (h, m) = parse_time(time)?;
            format!("{m} {h} * * {day}")
        }
        _ => return Ok(None),
    }))
}

impl Schedule {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.starts_with("every ") {
            return Ok(Schedule::Every(parse_duration(s)?));
        }
        if s.starts_with("RRULE:") || s.starts_with("DTSTART") {
            let text = if s.starts_with("DTSTART") {
                s.to_string()
            } else {
                // Anchor at the start of last year, local time.
                let year = Local::now().year() - 1;
                format!("DTSTART:{year}0101T000000\n{s}")
            };
            let set: rrule::RRuleSet = text.parse().map_err(|e| anyhow!("invalid RRULE: {e}"))?;
            return Ok(Schedule::Rrule(Box::new(set), s.to_string()));
        }
        let expr = preset_to_cron(s)?.unwrap_or_else(|| s.to_string());
        let cron = croner::Cron::new(&expr).parse().map_err(|e| anyhow!("invalid schedule `{s}`: {e}"))?;
        Ok(Schedule::Cron(Box::new(cron), expr))
    }

    /// The first occurrence strictly after `after`. For intervals this is
    /// simply `after + interval`.
    pub fn next_after(&self, after: DateTime<Local>) -> Option<DateTime<Local>> {
        match self {
            Schedule::Every(d) => Some(after + *d),
            Schedule::Cron(c, _) => c.find_next_occurrence(&after, false).ok(),
            Schedule::Rrule(set, _) => {
                let after_tz = after.with_timezone(&rrule::Tz::LOCAL) + Duration::seconds(1);
                let res = (**set).clone().after(after_tz).all(1);
                res.dates.first().map(|d| Local.from_utc_datetime(&d.naive_utc()))
            }
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Schedule::Every(d) => format!("every {}", humantime::format_duration(d.to_std().unwrap_or_default())),
            Schedule::Cron(_, e) => format!("cron `{e}`"),
            Schedule::Rrule(_, r) => r.replace('\n', " "),
        }
    }
}

/// What the scheduler should do for an automation at time `now`.
#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    /// Nothing to do until the given time.
    NotYet(DateTime<Local>),
    /// Fire now (the occurrence that is due).
    Fire(DateTime<Local>),
    /// The occurrence was missed by more than the grace window: record it as
    /// skipped and move on.
    Missed(DateTime<Local>),
}

/// Decide whether a schedule is due. `last` is when it last fired (or was
/// created). Missed occurrences collapse into one: only the most recent one
/// counts, so a laptop waking up after a week fires once, not seven times.
pub fn due(schedule: &Schedule, last: DateTime<Local>, now: DateTime<Local>, grace: Option<Duration>) -> Due {
    let Some(mut next) = schedule.next_after(last) else {
        return Due::NotYet(now + Duration::days(3650));
    };
    if next > now {
        return Due::NotYet(next);
    }
    // Collapse to the latest occurrence that is <= now.
    let mut guard = 0;
    while let Some(n) = schedule.next_after(next) {
        if n > now || guard > 100_000 {
            break;
        }
        next = n;
        guard += 1;
    }
    let grace = grace.unwrap_or_else(|| match schedule {
        // Interval schedules always fire after a gap.
        Schedule::Every(_) => Duration::days(36500),
        _ => Duration::hours(1),
    });
    if now - next <= grace {
        Due::Fire(next)
    } else {
        Due::Missed(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn presets() {
        assert_eq!(preset_to_cron("hourly").unwrap().unwrap(), "0 * * * *");
        assert_eq!(preset_to_cron("daily").unwrap().unwrap(), "0 9 * * *");
        assert_eq!(preset_to_cron("daily 08:30").unwrap().unwrap(), "30 8 * * *");
        assert_eq!(preset_to_cron("weekdays 07:05").unwrap().unwrap(), "5 7 * * 1-5");
        assert_eq!(preset_to_cron("weekly fri 17:00").unwrap().unwrap(), "0 17 * * 5");
        assert_eq!(preset_to_cron("weekly").unwrap().unwrap(), "0 9 * * 1");
        assert!(preset_to_cron("0 9 * * *").unwrap().is_none());
    }

    #[test]
    fn cron_next() {
        let s = Schedule::parse("weekdays 09:00").unwrap();
        // 2026-11-06 is a Friday.
        let next = s.next_after(at(2026, 11, 6, 10, 0)).unwrap();
        assert_eq!(next, at(2026, 11, 9, 9, 0));
    }

    #[test]
    fn rrule_next() {
        let s = Schedule::parse("RRULE:FREQ=WEEKLY;BYDAY=TU,TH;BYHOUR=9;BYMINUTE=0;BYSECOND=0").unwrap();
        // 2026-11-04 is a Wednesday → Thursday 09:00.
        let next = s.next_after(at(2026, 11, 4, 12, 0)).unwrap();
        assert_eq!(next, at(2026, 11, 5, 9, 0));
    }

    #[test]
    fn every() {
        let s = Schedule::parse("every 15m").unwrap();
        assert_eq!(s.next_after(at(2026, 1, 1, 0, 0)).unwrap(), at(2026, 1, 1, 0, 15));
        assert!(Schedule::parse("every 5s").is_err());
    }

    #[test]
    fn due_collapses_and_respects_grace() {
        let s = Schedule::parse("daily 09:00").unwrap();
        let last = at(2026, 11, 1, 9, 0);
        // Not yet.
        assert_eq!(due(&s, last, at(2026, 11, 1, 12, 0), None), Due::NotYet(at(2026, 11, 2, 9, 0)));
        // Woke up 30 minutes after 09:00 three days later: fire once for the latest.
        assert_eq!(due(&s, last, at(2026, 11, 4, 9, 30), None), Due::Fire(at(2026, 11, 4, 9, 0)));
        // Woke up at 15:00: outside the 1h default grace.
        assert_eq!(due(&s, last, at(2026, 11, 4, 15, 0), None), Due::Missed(at(2026, 11, 4, 9, 0)));
        // ... but within a 12h grace.
        assert_eq!(
            due(&s, last, at(2026, 11, 4, 15, 0), Some(Duration::hours(12))),
            Due::Fire(at(2026, 11, 4, 9, 0))
        );
    }
}
