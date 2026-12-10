---
name: work-overview
description: Kiwi version of work-overview. Turns a week of collected work data (Claude sessions, git, Orca), the Google Calendar and Teamleader into the Work overview dashboard snapshot, with the hours ready to write to Teamleader. Use in the weekly work-overview automation.
---

# Work overview (Kiwi)

This runs unattended every Monday. The prompt holds the week's data from `script.work-collect`, which ran `collect.py` before the session, and the `teamleader-links` lookup table. **Don't run collect.py yourself:** the sandbox can't read the session logs. Publish the result with the `kiwi-dashboard` skill. Never write anything to Teamleader: the dashboard's button starts `work-overview-write` for that.

## 1. The data

`data.days[]`, one entry per day:
- `date`, `label`, `hours` (active Claude hours), `first`–`last`, `commits`
- `projects[]` `{name, minutes, commits[], prompts[]}`
- `hoursGrid[]` `{hour, entries[{name, minutes, commits, orca}]}`
- `automations` (automated runs, not counted as work)

`(home)` means sessions in the home folder, and `(no repo)` means scratch folders. Neither is a project.

## 2. Calendar

Read the primary calendar for the week with `list_events` (startTime and endTime covering Monday 00:00 to the next Monday 00:00, orderBy startTime, pageSize 250).

- **meeting:** an event with other attendees. **block:** an event without attendees that the user made for their own work.
- **Skip:** declined events, all-day and out-of-office events, days off ("Vrij", or a Teamleader absence: skip that day's other events too), reminders ("Uren aanvullen", "UREN SCHRIJVEN"), working-location and birthday events. Events the user hasn't answered count.
- **Project:** pick a repo when the title, the attendees or that day's Claude projects point to one (tm → the tm-* repo busiest that day, TU → website-tu-delft-science-center, hty app → hty-app, bb → product-brand-book). "WEEKLY" → `team-weekly`. Internal meetings without a client → `internal-meetings`. A client meeting without a repo → a short client key. Anything else → `cal: <title>`, which stays unlinked.
- **Merging, per hour:** meetings count in full. Claude minutes fill the rest of the hour, scaled down if they don't fit. Blocks only fill what is still left.

If the calendar connector fails, continue without it and say so in the summary.

## 3. Teamleader (read only)

Use `ListTimeEntries` for the week (`date` range, Monday to the next Monday) and `ListAbsences` to find hours already logged and days off. Days with a full-day absence get no entries.

## 4. Entries to write

Build one entry per project per **weekday**:
- Skip Saturday and Sunday, `(home)`, `(no repo)`, projects under 5 minutes, and repos whose `teamleader-links` row has `"skip": true`.
- Round `minutes` up to 15.
- Look up the task in `teamleader-links` by repo key. A repo that isn't there gets the `_fallback` row (Internal projects) and `"default": true`. `cal: …` keys are always default.
- Leave out entries that Teamleader already has for the same day and task.
- `description`: one short line from that day's commits and prompts for the project ("Booth Invasion game and leaderboard"), not the messages verbatim.

Shape: `{"date": "2026-12-01", "repo": "hty-app", "minutes": 135, "measured": 128, "task_id": "…", "task": "<project> › <task>", "default": false, "description": "…"}`

## 5. The snapshot

Title `Week <n> · <d Mon> – <d Mon>`. Summary: one line with the total hours, active days and where most time went.

1. **KPI row:** a `grid` of 4 `stat`s: hours, active days, commits, top project.
2. **Week calendar:** a `card` titled "Week" with the library component `week-calendar` (`component_get` shows its props). Use the hours from the first to the last active hour of the week (at least 9–17) as rows, and every weekday plus weekend days with activity as columns, labelled like `Mon 30`. Per hour, the cell names the busiest project (short name, as on the HTML page: product-brand-book → Brand book, tm-* → TM Nene, website-gem-den-haag-wftn → Gem. Den Haag) with its tone, its `minutes`, `more` for the number of other projects, and a `tooltip` that lists every project with its minutes and commits plus that hour's calendar events. Set `tl` to the Teamleader project that project's hours go to, without its number and customer (`Social Safety - Middelen`; `Internal projects` for the `_fallback` row, `not linked` for `cal:` keys), so each cell shows it as a second line. Set `meeting: true` when a meeting is in that hour and `unlinked: true` when the busiest project has no Teamleader link. Add a `text` caption with a legend: orange outline = not linked to Teamleader, blue outline = meeting.
3. **Hours per project:** `bars`, with tones matching the week calendar and the measured and calendar minutes in `detail`.
4. **Write to Teamleader:** a `card` with `title: "Write to Teamleader"` and `subtitle: "<k> entries · <total>h to write · <logged>h already in Teamleader"`, holding:
   - a `table` of the entries with the columns Day (`Mon 30`), Project (the Teamleader project without its number: `The Youth / Algemeen 2026`), Task, Hours (`align: "end"`) and Description. Default rows get `_tone: "warn"` and `_tooltip: "not linked: goes to Internal projects"`.
   - the `action` `{ "label": "Write <total>h", "automation": "work-overview-write", "key": "write-week-<n>", "input": { "since", "until", "week", "entries": [...] } }`, without a `detail`.
   - only when entries were left out because Teamleader already has hours for that day and task: one `text` with `style: "caption"`: `Left out <n> entries that Teamleader already has.`

   Nothing else goes in this card: no reasoning, no "I", no notes about weekends or absences (the rules are fixed). When there is nothing to write, the card holds only a `text` with `style: "muted"`: `Nothing to write: Teamleader already has this week.`
5. **Teamleader projects:** a `card` titled "Teamleader projects" with a `table`, one row per Teamleader project with hours this week: project (`<customer> · <project>`), tasks, logged (hours already in Teamleader, from `ListTimeEntries`), to write (hours in the entries above), total. Sort by total and end with a total row (`_tone: "neutral"`). Projects only reached through the `_fallback` row count under Internal projects.
6. **Details:** a `collapsible` "Days" with the day table (date, hours, time, commits, projects, main work), and a `collapsible` "Automated runs".

**Suggestions** (not in the body): for each repo with no row in `teamleader-links` (except `cal:` keys; a `skip` row counts as handled), pass a `lookup_pick` in `snapshot_publish`'s `suggestions` with `table: "teamleader-links"`, `key: <repo>`, `label: "<repo> (<hours>h)"` and 2–4 options from `ListProjects` / `ListMyTasks` that match it by name, customer or the commits. Each option is `{ "label": "<project> › <task>", "value": { "label": "<project> › <task>", "project_id", "project_name", "task_id", "task_name", "customer" } }`. The user picks them on the automation's Edit page.

Give each project the same tone everywhere: `c1`–`c8` for the 8 projects with the most hours, in that order, and `neutral` for the rest, so no two projects share a color.

## Caveats (put them in the summary or the Days section when they apply)

- Hours are active time in Claude Code plus meetings, so they're an estimate and a lower bound.
- A meeting counts in full, so Claude activity in the same hour drops out.
- Squash-merge commits count separately.
