# Flow

A macOS app that runs Claude Code for you. Connectors (GitHub, Todoist, or anything you script) and the built-in timer produce work. Each item starts a headless Claude Code session in its own git worktree. The session is sandboxed so it can only touch Flow's own folder.

```
 connectors / timer ──items──► engine (scheduler + dedupe) ──► runner: mirror → worktree → claude -p → push → actions
```

The design is in [PLAN.md](PLAN.md).

## Install

```sh
make install     # builds Flow.app (release) and copies it to /Applications
```

Open **Flow** from Spotlight or Launchpad. The app contains the engine:
- Closing the window keeps Flow running in the menu bar. From the menu bar icon you can open it, pause scheduling or quit.
- **Settings → Start at login** starts Flow in the menu bar when you log in.
- The `flow` command line tool is inside the bundle: `ln -s /Applications/Flow.app/Contents/MacOS/flow ~/.local/bin/flow`.

Requirements: Claude Code (`claude`) logged in, `git`, and macOS 11 or later. On Linux, build with `cargo build --release` and run `target/release/flow-app`, or run headless with `flow up`. Linux needs `bubblewrap` and `socat` for the sandbox.

## The app

| Page | What you do there |
|---|---|
| **Automations** | Turn automations on and off, run them now, and create or edit them in a form: when (manual, schedule, or connector items), where (projects), Claude settings (connectors, skill, model, budget, isolation, permissions), what happens after the run (pull request, cleanup, actions), and the prompt |
| **Runs** | Filter the history and open a run to watch it live: Claude's messages, tool calls, sandbox denials and the result. Also the prompt and the flow, setup, stderr and network logs. You can rerun a run, or open its worktree in your editor or in Orca |
| **Connectors** | A settings form per connector (secrets go to the macOS Keychain), a status check, "Try it" to fetch sample items, adding a connector from a folder, and **Build a connector**, which fills in Flow's Claude base prompt for building connectors |
| **Projects** | Add a local folder or a git remote, with base branch, GitHub repo, setup script and extra network domains |
| **Settings** | Theme (system, light or dark), pause scheduling, start at login, parallel runs, notifications, Claude login token and network allowlist. Changes apply immediately |

The UI follows [shadcn/ui](https://ui.shadcn.com): a zinc palette in light and dark (following the system), the Geist font, outline buttons and badges, and segmented tabs. Geist is bundled under the SIL Open Font License (`crates/flow-app/assets/fonts/LICENSE.TXT`).

Every form writes the same files you can edit by hand: `~/.config/flow/flow.toml` (comments are kept) and `~/.config/flow/automations/*.md`.

## Headless and CLI

```sh
flow up          # run the engine without the app (servers); `flow install` starts it at login
flow status      # talks to the running app or engine
flow pause | resume
flow automations run fix-typos [--daemon]
flow doctor      # claude, git, sandbox, projects, connectors, automations
flow selftest    # real Claude sessions try to escape the isolation; every attempt must fail
```

## Development

```sh
make dev           # debug build of the app on an isolated instance (.dev/) with a demo project
make dev-fake      # same, but a fake `claude` streams a scripted session (no API cost)
make dev-watch     # rebuild + relaunch on Rust changes (cargo install cargo-watch)
make dev-headless  # engine only
make dev-reset     # wipe .dev/
make app           # build target/Flow.app without installing
make test lint
```

The dev instance never touches `~/.config/flow` or `~/.flow`, so it can run next to your real Flow app. To check a page without clicking through the app: `FLOW_APP_SCREENSHOT=out.png FLOW_APP_PAGE=automation:demo-fix target/debug/flow-app` renders the page, saves a PNG and quits.

## Pull requests

Under **After the run**, choose **Create a pull request (flow-pr skill)**, or set it in the file:

```yaml
pull_request:
  draft: true
```

The `flow-pr` skill is built into Flow and loads automatically; there's nothing to install. To customise it, put your own copy in `~/.config/flow/skills/flow-pr/SKILL.md`. Other folders there can be used as an automation's `skill: <name>`.

When the run finishes:
1. At the end of the run, Claude uses the skill to write the title and description to `.flow/pr.md`, following the repo's PR template and style. It doesn't push and has no GitHub credentials.
2. Flow then pushes the branch and runs `gh pr create` outside the sandbox, using your own `gh` login. Local-path projects push to their `origin`.
3. The link is stored on the run, shown in the app, and available to actions as `{{ run.pr_url }}`.

The run is marked failed when the PR can't be opened. Runs without commits don't open a PR.

## Timer

Schedules are built in. You don't need a connector for them:

```yaml
trigger:
  schedule: weekdays 09:00   # hourly | daily 08:30 | weekly fri 17:00 | "0 9 * * 1-5" | "RRULE:FREQ=WEEKLY;BYDAY=TU"
missed_run_grace: 2h         # asleep at 09:00? run once on wake if it's at most 2h late
```

`poll: every 30m` repeats at a fixed interval. With a `source`, it sets how often Flow checks the connector for new items.

## Automations

Each automation is a markdown file in `~/.config/flow/automations/`. The frontmatter configures it and the body is the prompt, a [minijinja](https://docs.rs/minijinja) template.

```markdown
---
trigger:
  source: github.issues              # <connector>.<source>; omit for schedule-only
  query: { label: claude }
  poll: every 15m                    # or schedule: hourly | daily 08:30 | weekdays 09:00 |
                                     #   weekly fri 17:00 | "0 9 * * 1-5" | "RRULE:FREQ=WEEKLY;BYDAY=TU"
  backfill: true                     # first poll also runs existing items
retrigger: never                     # never | on-change (item rev changed)
projects: [webshop, api]             # or "*", or `route: "{{ item.repo }}"`
precheck: "gh auth status"           # non-zero exit → run recorded as skipped
missed_run_grace: 2h                 # after sleep: fire the latest missed occurrence once if within grace
session: fresh                       # fresh | reuse (resume the previous session in its worktree)
uses: [github]                       # attach these connectors' skills + MCP servers
skill: github:fix-issue
claude:
  model: sonnet
  max_budget_usd: 5
  timeout: 45m
  stall_timeout: 15m                 # stop a session with no output for this long (default 15m, `off` disables)
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Bash(pnpm test:*)", "Bash(git commit:*)"]
  denied_tools: []
  allowed_domains: ["registry.npmjs.org"]
  append_system_prompt: "Prefer small diffs."
isolation: standard                  # standard | strict
autocommit: true                     # commit what Claude left uncommitted
push: true                           # push the branch to the project's remote if it has commits
no_changes: succeed                  # succeed | skip | fail — when Claude made no commits in this run
retry:                               # run failed runs again (not budget stops or pull request errors)
  max: 2                             # extra attempts after the first
  delay: 1m                          # doubles per attempt (±10% jitter, capped at 6h)
on_success:
  - github.open_pr: { draft: true }
  - github.comment: "Draft fix on `{{ run.branch }}`"
on_failure:
  - github.comment: "Could not fix automatically: {{ run.result }}"
cleanup: keep-if-changed             # keep | keep-if-changed | delete
enabled: false
---
# {{ item.title }}

{{ item.body }}
```

A run that will be retried keeps its `on_failure` actions and its notification for the last attempt. Pending retries are stored in the run history, so they survive a restart; they wait while scheduling is paused, are cancelled when the automation is disabled, and can be cancelled from the run page. Rerunning a run by hand replaces its pending retry.

Every run saves the whole Claude conversation: `~/.flow/logs/<run>.jsonl` is the raw stream-json, and `~/.flow/logs/<run>.md` is a readable transcript with the prompt, messages, thinking, every tool call and its full result. Open it with **Open transcript** on the run page or print it with `flow logs <run> --transcript`.

Templates can use `item.*` (the connector's fields plus `id` and `rev`), `project.name/base/repo`, `run.id/branch/worktree/status/changed/pushed/result/cost_usd/attempt/retry_of`, `automation.name` and `now`.

## Connectors

A connector is a folder in `~/.config/flow/connectors/<id>/`:

```
connector.toml     id, command, provides.{sources,actions,skills,mcp}, settings, network.allowed_domains
bin/…              the executable (any language)
skills/<name>/SKILL.md
mcp.json           optional; `{{ config.<key> }}` is filled from [connectors.<id>] in flow.toml
```

Each `[[settings]]` entry (`key`, `label`, `kind = text|secret|url|number|bool`, `help`, `required`) becomes a field in the app's settings form for that connector.

**To build your own connector,** use the ready-made Claude Code prompt in [docs/connector-prompt.md](docs/connector-prompt.md). You can also get it with `flow connector prompt` or **Connectors → Build a connector** in the app. Fill in the service, the items and the actions, paste it into Claude Code, then add the result with **Add from folder…**.

For each call, flow runs the command, writes one JSON request line to its stdin and reads one JSON response line from its stdout:

```json
→ {"op":"fetch","source":"tasks","query":{...},"config":{...}}
← {"ok":true,"items":[{"id":"x:1","rev":"2026-11-04T10:00:00Z","fields":{"title":"…"}}]}
→ {"op":"act","action":"comment","item":{...},"run":{...},"args":{...},"config":{...}}
← {"ok":true,"result":{...}}
→ {"op":"ping"}
← {"ok":true,"protocol":1}
```

A connector written in shell:

```sh
#!/bin/sh
read req
echo '{"ok":true,"items":[{"id":"hello:1","rev":"1","fields":{"title":"Hello"}}]}'
```

In Rust, implement `flow_connector_sdk::Connector` and call `serve()`. The built-in connectors are forkable, like bb's. `flow connector fork github my-github` writes the source together with a standalone `Cargo.toml` and builds it, so you get a renamed copy you can edit.

| Connector | Sources | Actions | Skills |
|---|---|---|---|
| `github` | `issues`, `prs`, `notifications` | `comment`, `label`, `close`, `open_pr` | `fix-issue`, `review-pr` (+ GitHub MCP) |
| `todoist` | `tasks` (`filter`, `project_id`, `label`) | `comment`, `close`, `label`, `update` | `do-task` |

```sh
flow connector list
flow connector test github issues --query '{"repo":"me/webshop","label":"claude"}'
flow connector act todoist comment --item '{"task_id":"123"}' --args '{"content":"hi"}'
flow connector add ./my-connector | git+https://github.com/me/flow-linear
```

## Isolation

Claude can only touch flow's root folder (`~/.flow`). Projects are cloned there as bare mirrors, so each worktree's git metadata also lives inside the root.

**Standard (default).** flow writes a settings file for each run and passes it with `--settings`, together with `--setting-sources project,local`, `--strict-mcp-config` and `--permission-mode dontAsk`:
- Permissions: anything not allowlisted is denied. `Edit` and `Write` are scoped to the worktree, and reads outside the working directory are blocked.
- Claude Code's sandbox covers Bash and every process it starts:
  - Seatbelt on macOS, bubblewrap on Linux
  - your home folder is unreadable except the root and package caches
  - writes go only to the worktree and its mirror
  - credentials are denied
  - the network is limited to an allowlist (built from the automation, the project, the connectors and `[isolation]`)
- `allowUnsandboxedCommands: false` and `failIfUnavailable: true` mean there is never an unsandboxed fallback.
- The environment is cleared, so tokens in flow's environment never reach Claude.

**Strict (`isolation: strict`, macOS).** The whole `claude` process, including MCP servers and the setup script, runs under a flow Seatbelt profile:
- writes are allowed only to the root and the few places Claude Code needs
- personal folders and secrets are unreadable
- outbound network is limited to localhost

A per-run proxy enforces the domain allowlist, and `HTTPS_PROXY` points Claude and its tools at it. macOS refuses nested sandboxes, so in this mode Claude Code's own Bash sandbox is turned off. The outer profile and the permission rules do that job.

`flow selftest [--strict]` checks all of this with real sessions:
- reading and writing outside the root fails
- `curl` to a host that isn't allowlisted fails
- leaked environment variables are not visible
- committing inside the worktree still works

## CLI

```
flow up | init | install | uninstall | status | pause | resume | doctor | selftest [--strict]
flow automations list | show | create | edit | enable | disable | run [--dry-run|--daemon|--all|--item|--project] | runs | remove
flow runs [--failed] [--automation] [--json]     flow logs <run> [-f] [--raw] [--transcript]
flow rerun <run> [--here]                        flow open <run> [--orca]
flow connector list | prompt | add | fork | remove | test | act
```

Run ids accept unique prefixes, like git.

## Layout

```
crates/flow-connector-sdk  protocol types + serve()
crates/flow-core           config (+ comment-preserving edits), automations (+ serializer), schedules, state (SQLite), connector host, built-ins
crates/flow-runner         mirrors, worktrees, isolation settings, Seatbelt profile, proxy, claude, actions
crates/flow-engine         scheduler, run queue (global + per-project limits), control socket, start-at-login
crates/flow-app            the egui desktop app (engine in-process, menu bar icon)
crates/flow-cli            `flow`
connectors/{github,todoist}
scripts/                   dev.sh, bundle-macos.sh
docs/connector-prompt.md   prompt for building connectors with Claude Code
skills/flow-pr             the bundled flow-pr skill
```

## Known limitations

- Todoist uses the v1 REST API. It has unit tests but hasn't been tested against a live account.
- Strict-mode networking only works for tools that respect `HTTPS_PROXY`. Anything else is blocked by Seatbelt rather than leaking.
- Linux support (systemd unit, bubblewrap sandbox) is implemented but untested. Strict mode is macOS-only.
- `flow open --orca` adds the worktree to Orca as a repo through `orca repo add`.
- `max_concurrent_runs` is read when the engine starts, so changing it needs a restart. Automations, connectors and projects reload on every tick, every 20 seconds.
- Flow.app is ad-hoc signed, not notarized. That's fine for a build you made yourself, but sharing it with others needs a Developer ID.
- Quitting the app (or killing it) stops runs in progress. They are marked as interrupted the next time Flow starts.
