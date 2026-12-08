---
description: Writes a week's hours to Teamleader; started by the Work overview dashboard's button
projects: none
lookups: [teamleader-links]
claude_ai_connectors:
  Teamleader: [ListTimeEntries, ListAbsences, CreateTimeEntry]
claude:
  model: sonnet
  max_budget_usd: 1
  timeout: 15m
  allowed_tools: [TodoWrite]
enabled: false
---
The user clicked "Write to Teamleader" on the Work overview dashboard for week {{ item.week }} ({{ item.since }} to {{ item.until }}). That click is their confirmation: write the entries below to Teamleader with the claude.ai Teamleader connector, with no further questions.

Entries:

{{ item.entries | tojson }}

The links as they are now (an entry marked `default` may have been linked since the snapshot; use the current link for its repo if there is one):

{{ lookups["teamleader-links"] | tojson }}

Rules:
1. Only weekdays. Never write Saturday or Sunday. Never write an entry whose repo has `"skip": true` in the links.
2. First list the week's existing time entries (`ListTimeEntries`) and absences (`ListAbsences`). Skip an entry when that day already has hours on the same task, and skip every entry on a day with a full-day absence. Say what you skipped.
3. One `CreateTimeEntry` per entry: `taskId`, `date` as `yyyy-MM-dd HH:mm` starting at 09:00, `durationMinutes` = `minutes`, and `description`. Entries on the same day get consecutive start times, so they don't overlap.
4. If Teamleader refuses an entry because its task is over budget, use the repo's `overflow` link if it has one, otherwise the `_fallback` task (Internal projects) with " (over budget on <project> › <task>)" added to the description. List other refusals and don't retry them.
5. End with a table of what was written (day, task, hours, entry id), what was skipped and what failed, and the total.
