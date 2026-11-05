# kiwi automations

An automation is a markdown file in kiwi's automations folder. The YAML frontmatter configures it and the body is the prompt, a [minijinja](https://docs.rs/minijinja) template. Each run starts a headless Claude Code session in a fresh git worktree of a project, sandboxed so it can only touch kiwi's own folder.

Write automations with `automation_write`. The file name (without `.md`) is the automation's name. Create new automations with `enabled: false`, check them with `automation_dry_run`, and enable them with `automation_set_enabled` only once the user agrees. Projects must exist first (`projects_list`, `project_set`), and every connector an automation names must be installed (`connectors_list`).

## Every option

Only `projects` (or `route`) and the prompt are required. Leave out everything else to get the defaults.

```markdown
---
description: Draft fixes for issues labelled claude
trigger:
  source: github.issues              # <connector>.<source>; omit for schedule-only or manual
  query: { label: claude }           # passed to the connector's fetch
  poll: every 15m                    # or schedule: hourly | daily 08:30 | weekdays 09:00 |
                                     #   weekly fri 17:00 | "0 9 * * 1-5" | "RRULE:FREQ=WEEKLY;BYDAY=TU"
  backfill: true                     # first poll also runs existing items
retrigger: never                     # never | on-change (item rev changed)
projects: [webshop, api]             # or "*", or `route: "{{ item.repo }}"` (matches a project's repo or name)
precheck: "gh auth status"           # non-zero exit → run recorded as skipped
missed_run_grace: 2h                 # after sleep: fire the latest missed occurrence once if within grace
session: fresh                       # fresh | reuse (resume the previous session in its worktree)
uses: [github]                       # attach these connectors' skills + MCP servers
skill: github:fix-issue              # <connector>:<skill>, or a skill from the config skills folder
claude:
  model: sonnet
  max_budget_usd: 5
  timeout: 45m
  stall_timeout: 15m                 # stop a session with no output for this long (`off` disables)
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Bash(pnpm test:*)", "Bash(git commit:*)"]
  denied_tools: []
  allowed_domains: ["registry.npmjs.org"]
  append_system_prompt: "Prefer small diffs."
isolation: standard                  # standard | strict (macOS Seatbelt around the whole process)
autocommit: true                     # commit what Claude left uncommitted
push: true                           # push the branch to the project's remote if it has commits
pull_request:                        # push and open a PR with `gh` (the kiwi-pr skill writes the text)
  draft: true
no_changes: succeed                  # succeed | skip | fail — when Claude made no commits
retry:                               # run failed runs again
  max: 2
  delay: 1m                          # doubles per attempt
on_success:
  - github.comment: "Draft fix: {{ run.pr_url }}"
on_failure:
  - github.comment: "Could not fix automatically: {{ run.result }}"
cleanup: keep-if-changed             # keep | keep-if-changed | delete
enabled: false
---
# {{ item.title }}

{{ item.body }}
```

Templates can use `item.*` (the connector's fields plus `id` and `rev`), `project.name/base/repo`, `run.id/branch/worktree/status/changed/pushed/result/cost_usd/attempt/retry_of/pr_url`, `automation.name` and `now`.

Runs never write to protected branches (`protected_branches` in kiwi.toml, plus each project's base branch). Kiwi pushes only the run's own `kiwi/<automation>/<id>` branch, and Claude can't push or merge itself, so `pull_request` is the way to get work onto GitHub.

## Triggers

- No `trigger`: the automation only runs when started by hand (`automation_run`).
- `schedule`: runs at those times, once per matching project.
- `source` with `poll`: checks the connector at that interval and starts one run per new item (per project, or routed with `route`). Each item runs once unless `retrigger: on-change`.

## Running

`automation_run` hands the automation to the running engine (the Kiwi app, or `kiwi up`), which queues one run per item and project. Follow runs with `runs_list`, `run_get` and `run_log`. A run keeps its worktree and branch (`kiwi/<automation>/<id>`) according to `cleanup`.
