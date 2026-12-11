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
projects: [webshop, api]             # or "*", `none` (see "Automations without a project"), or a `route`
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
claude_ai_connectors:                # claude.ai connectors of the user's account, tool by tool
  Google Calendar: [list_events]
dashboard:                           # every run publishes a snapshot to this dashboard
  title: Weekly report
lookups: [teamleader-links]          # lookup tables, read when the run starts, as lookups.<name>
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
- `lookups.<name>`: the rows of each table in `lookups:` (`lookups["teamleader-links"]` for names with `-`).
- `automation.name` and `now`.
- The `tojson` filter turns a value into JSON, e.g. `{{ item.entries | tojson }}`.

The `query` and action args are checked against the fields the connector declares (`connector_get` shows them under `sources` and `actions`). Use `connector_choices` with `context: "source.<name>"` or `"action.<name>"` to fill select fields by name, for example Todoist labels or GitHub repos.

Runs never write to protected branches (`protected_branches` in kiwi.toml, plus each project's base branch). Kiwi pushes only the run's own `kiwi/<automation>/<id>` branch, and Claude can't push or merge itself, so `pull_request` is the way to get work onto GitHub.

The Kiwi app's editor shows only the basics: name, description, enabled, the trigger, the trigger connector's main filters (the fields it marks `primary`) with how often to check, the model, the budget and the prompt. Everything else (projects and routing, pull requests, actions, connector tools, skills, script actions, other filters, timeouts, retries, isolation, session, tool lists, network domains, system prompt, precheck, no_changes, cleanup) is set here, in the file; the app keeps those values when it saves. When the user asks to change one of these, use these tools.

## Automations without a project

`projects: none` runs in an empty folder: no repo, mirror, worktree, setup script, branch or pull request. Use it for reports, digests and anything that reads other systems instead of changing code. `pull_request`, `push`, `route`, `no_changes` and `session: reuse` aren't allowed. The folder is removed after the run (unless `cleanup: keep`), so results belong in the run's result, its actions or a dashboard snapshot. Runs are listed with project `none`.

Data a sandboxed run can't read itself, such as files in your home folder, comes in through a `script.<name>` step in `on_start`: scripts run with your permissions, and their output is in the prompt as `{{ actions.script["<name>"] }}`.

## Claude.ai connectors

`claude_ai_connectors` lets a run use connectors of the signed-in claude.ai account, such as Google Calendar, Gmail or Teamleader. List every tool the run may call. All other tools of those connectors, and every other connector, stay denied:

```yaml
claude_ai_connectors:
  Google Calendar: [list_events]
  Teamleader: [ListTimeEntries, CreateTimeEntry]
```

Names are as `claude mcp list` shows them, without `claude.ai `. The connectors need to be signed in on claude.ai. For a weekly job, use a long-lived sign-in (`claude setup-token`, then `claude_token` in the settings), because a normal sign-in expires after a few weeks.

## Dashboards

An automation with `dashboard:` gets a page in the Kiwi app, listed on the Dashboards page in the sidebar. Every successful run adds a **snapshot**: the run publishes it with the `snapshot_publish` tool of the in-run `kiwi_dashboard` MCP server, following the bundled `kiwi-dashboard` skill. A run that publishes no snapshot fails, and a failed run's snapshot is dropped. Snapshots are frozen: Kiwi stores the data and every component used.

```yaml
dashboard:
  title: Work overview   # name in the app (default: the automation's name)
  pinned: true           # first on the Dashboards page, and its own entry in the sidebar
  order: 1               # sort position (lower first; then by title)
  keep: 26               # keep only the newest 26 snapshots (default: all)
```

- **Primitives** (`primitives_list`): layout, card, text, markdown, link, stat (with an optional `trend` sparkline), badge, meter, cell, table (cells can be links or sparklines), bars, chart (bar, line, stacked, pie, donut, fixed `min`/`max`), spark, tabs, collapsible, and `action` and `lookup_pick` for user input. Links take `https://`, `http://` or `mailto:` only. Style is tokens only: tones, sizes and text styles.
- **Tone colors** are Kiwi's own unless you set them: `settings_set` with `dashboard_tones.<tone>` = `"#rrggbb"` (or `"#light/#dark"`), or `dashboard_tones` = an object of them. Snapshots store tone names, so a change recolors every dashboard, old snapshots included.
- **Managing snapshots**: `snapshot_get` reads one, `snapshot_rerender` expands one again with today's component library (the data isn't recomputed; rerun the automation for that), and `snapshot_remove` deletes one (ask the user first). The app has the same buttons under each snapshot.
- **Components** are Rhai scripts with `fn render(props)` that return nodes. A run can define local ones. The **component library** (`components_list`, `component_write`, `component_test`, `component_promote`) changes only when the user asks, never from a run.
- An **action** node is a button that starts another automation with the node's `input` as its item (`{{ item.* }}`). Clicking it is the user's confirmation, so the snapshot should show exactly what it will do. The button shows the run's status and is disabled after a successful run.
- A **lookup_pick** node lets the user set a row of a **lookup table** (`lookups_list`, `lookup_get`, `lookup_set`). They go in the snapshot's `suggestions`, not its body, and show on the automation's Edit page. The pick changes the table, not the snapshot. Actions read tables as they are when clicked.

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
