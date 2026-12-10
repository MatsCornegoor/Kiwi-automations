---
description: Last week's work as a dashboard, with the hours ready to write to Teamleader
trigger:
  schedule: weekly mon 08:00
missed_run_grace: 3d
projects: none
skill: work-overview
dashboard:
  title: Work overview
lookups: [teamleader-links]
claude_ai_connectors:
  Google Calendar: [list_events]
  Teamleader: [ListTimeEntries, ListAbsences, ListProjects, ListMyTasks]
on_start:
  - script.work-collect: {}
claude:
  model: sonnet
  max_budget_usd: 3
  timeout: 30m
  allowed_tools: [Read, Skill, TodoWrite]
enabled: false
---
Build the Work overview snapshot for week {{ actions.script["work-collect"].week }} ({{ actions.script["work-collect"].since }} to {{ actions.script["work-collect"].until }}).

If the data below is missing or empty, don't publish a snapshot: explain what went wrong (the collect step failed).

## teamleader-links (repo → Teamleader task)

{{ lookups["teamleader-links"] | tojson }}

## Collected work data

{{ actions.script["work-collect"].data | tojson }}
