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
projects: [webshop, api]             # or "*", or a `route` (see "Routing items to projects")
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
on_start:                            # when the run starts (after the precheck)
  - github.label: { labels: [in-progress] }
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

Templates can use:
- `item.*`: the connector's fields plus `id` and `rev`, including fields added by `enrich`, such as `item.comments_text` for GitHub and Todoist.
- `project.name`, `project.base` and `project.repo`.
- `run.id`, `branch`, `worktree`, `status`, `changed`, `pushed`, `result`, `cost_usd`, `attempt`, `retry_of` and `pr_url`.
- After the run: `run.commits`, `run.changed_files` and `run.diff_stat`.
- `actions.<connector>.<action>.*`: results of actions that already ran. The prompt sees `on_start` results; `on_success` and `on_failure` see everything before them.
- `automation.name` and `now`.

The `query` and action args are checked against the fields the connector declares (`connector_get` shows them under `sources` and `actions`). Use `connector_choices` with `context: "source.<name>"` or `"action.<name>"` to fill select fields by name, for example Todoist labels or GitHub repos.

Runs never write to protected branches (`protected_branches` in kiwi.toml, plus each project's base branch). Kiwi pushes only the run's own `kiwi/<automation>/<id>` branch, and Claude can't push or merge itself, so `pull_request` is the way to get work onto GitHub.

The Kiwi app's editor shows only the basics: name, description, enabled, the trigger, the trigger connector's main filters (the fields it marks `primary`) with how often to check, the model, the budget and the prompt. Everything else (projects and routing, pull requests, actions, connector tools, skills, script actions, other filters, timeouts, retries, isolation, session, tool lists, network domains, system prompt, precheck, no_changes, cleanup) is set here, in the file; the app keeps those values when it saves. When the user asks to change one of these, use these tools.

## Skills

`skill: <name>` tells Claude to use a skill for the task. Skills come from connectors (`github:fix-issue`) or from kiwi's skills folder (`release-notes`). See them with `skills_list` and `skill_get`.

Write your own with `skill_write`: a `SKILL.md` with frontmatter (`name`, and a `description` saying when to use it) and the instructions, plus any helper files. Executable files (anything under `scripts/` or starting with `#!`) may be run by Claude during the run, even with a custom `allowed_tools`, so a skill can bundle a check or a generator, e.g. `scripts/changelog.sh` that the instructions tell Claude to run.

`kiwi-pr` is bundled and writes the pull request title and description. To change how PRs are written, `skill_write` with `name: kiwi-pr`; your version replaces the bundled one until you `skill_remove` it.

## Script actions

For a step that no connector offers, write a script with `script_write` and use it as `script.<name>` in `on_start`, `on_success` or `on_failure`:

```yaml
on_success:
  - script.notify-slack: { channel: "#dev", text: "PR ready: {{ run.pr_url }}" }
```

The script receives JSON on stdin: `args` (the step's arguments, templates rendered), `item`, `project`, `run` (status, pr_url, result, changed_files, diff_stat, …), `actions` (earlier results), `automation` and `now`. Whatever it prints is the result (JSON if it parses, otherwise text), available to later steps as `{{ actions.script.<name> }}`. A non-zero exit fails the step. Scripts run in the run's worktree (in the scripts folder for `on_start`, before the worktree exists) for up to 120 seconds, with your normal permissions (not sandboxed). `.sh`, `.py`, `.js`/`.mjs`, `.rb` run with their interpreter; other files need a `#!` line. Check one with `script_test` before using it. Secrets belong in the macOS keychain or the environment, not in the script.

## Routing items to projects

With a source, each item can go to its own project. Use `route` instead of `projects`:

- **A mapping** from one item field to projects. Use this when the item doesn't name a repo itself, like Todoist tasks. `label` is only for display. Matching is on `value`, ignoring case. Items whose value has no rule go to `otherwise`, or are skipped when it's left out. A skipped item shows up once in the run history and runs as soon as a rule covers it.

  ```yaml
  route:
    field: project_id
    map:
      - { value: 6cqCW2H23RGPCVFP, label: The Youth - APP, project: app-heartheyouth }
      - { value: 6hvfqgvrpJ6vf28m, label: Brandbook, project: product-brand-book }
    otherwise: website                 # optional
  ```

  Get the values with `connector_choices` (e.g. `id: todoist, field: project_id` lists the Todoist projects with their names). Fields that support it are listed under `item_fields` in `connectors_list`. Always map by name with the user; never guess IDs.
- **A template** that renders to a project name or to a project's `repo`: `route: "{{ item.repo }}"`. This is how GitHub items find their project.

## Triggers

- No `trigger`: the automation only runs when started by hand (`automation_run`).
- `schedule`: runs at those times, once per matching project.
- `source` with `poll`: checks the connector at that interval and starts one run per new item (per project, or routed with `route`). Each item runs once unless `retrigger: on-change`. An item counts as done once a run for it succeeds or fails; if kiwi stops mid-run or the precheck fails, the next poll runs it again.

## Running

`automation_run` hands the automation to the running engine (the Kiwi app, or `kiwi up`), which queues one run per item and project. Follow runs with `runs_list`, `run_get` and `run_log`. A run keeps its worktree and branch (`kiwi/<automation>/<id>`) according to `cleanup`.
