# flow

Local Claude Code automations, written in Rust. Connectors (GitHub, Todoist, timers, or anything you script) produce items. Each new item starts a headless Claude Code session in its own git worktree. The session is sandboxed so it can only touch flow's own folder.

```
 connectors ──items──► flowd (scheduler + dedupe) ──► runner: mirror → worktree → claude -p → push → actions
```

The design is in [PLAN.md](PLAN.md).

## Install and run

```sh
make install     # flow, flowd and the built-in connectors → ~/.cargo/bin
flow up --open   # one command: init if needed, checks, daemon + web UI (Ctrl-C to stop)
```

`flow up` runs everything in the foreground. To keep flow running whenever you're logged in, use the background service instead:

```sh
flow install     # launchd agent (macOS) / systemd --user unit (Linux)
flow ui          # open the web UI
flow status
```

Useful checks: `flow doctor` covers claude, git, the sandbox, projects, connectors and automations. `flow selftest` starts real Claude sessions that try to escape the isolation; every attempt must fail.

## Web UI

`flowd` serves a dashboard at `http://127.0.0.1:7878` (`ui_port` in flow.toml, `ui = false` turns it off). From the dashboard you can:
- see automations with an on/off switch and a "Run now" button, and edit them with validation on save
- browse run history with filters
- watch a run live: Claude's tool calls, sandbox denials, the result, the prompt, and the setup, stderr and network logs
- rerun a run, open its worktree in your editor or Orca, and see connectors and projects

The server binds to loopback only, rejects non-localhost `Host` headers, and requires a per-process token on every request that changes something.

## Development

```sh
make dev         # debug build + isolated dev instance (.dev/) with a demo project, UI on :7879
make dev-fake    # same, but a fake `claude` streams a scripted session (no API cost)
make dev-watch   # rebuild + restart on Rust changes (cargo install cargo-watch)
make dev-reset   # wipe .dev/
make test lint
```

The dev instance never touches `~/.config/flow` or `~/.flow`, so it can run next to your real one. The UI page is read from `crates/flowd/ui/index.html` on every request, so you can edit the HTML and reload without rebuilding. Options are listed in `scripts/dev.sh --help`.

Requirements: Claude Code (`claude`) logged in, `git`, and macOS (Seatbelt) or Linux with `bubblewrap` and `socat`.

## Quick start

```toml
# ~/.config/flow/flow.toml
[projects.webshop]
remote = "git@github.com:me/webshop.git"   # or: path = "~/code/webshop"
repo = "me/webshop"                        # routes GitHub items to this project
base = "main"
setup = "pnpm install --frozen-lockfile"   # runs in every new worktree

[connectors.github]
token = "cmd:gh auth token"                # or keychain:flow-github / env:GITHUB_TOKEN
```

```sh
flow automations create fix-typos --project webshop --schedule "weekdays 09:00" \
  --prompt "Fix one typo in the docs and commit it."
flow automations run fix-typos --dry-run   # show the rendered prompt
flow automations run fix-typos             # run now, streaming the session
flow automations enable fix-typos          # let flowd schedule it
flow status
```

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
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Bash(pnpm test:*)", "Bash(git commit:*)"]
  denied_tools: []
  allowed_domains: ["registry.npmjs.org"]
  append_system_prompt: "Prefer small diffs."
isolation: standard                  # standard | strict
autocommit: true                     # commit what Claude left uncommitted
push: true                           # push the branch to the project's remote if it has commits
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

Templates can use `item.*` (the connector's fields plus `id` and `rev`), `project.name/base/repo`, `run.id/branch/worktree/status/changed/pushed/result/cost_usd`, `automation.name` and `now`.

## Connectors

A connector is a folder in `~/.config/flow/connectors/<id>/`:

```
connector.toml        id, command, provides.{sources,actions,skills,mcp}, network.allowed_domains
bin/…              the executable (any language)
skills/<name>/SKILL.md
mcp.json           optional; `{{ config.<key> }}` is filled from [connectors.<id>] in flow.toml
```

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
flow up [--open] | ui | init | install | uninstall | status | doctor | selftest [--strict]
flow automations list | show | create | edit | enable | disable | run [--dry-run|--daemon|--all|--item|--project] | runs | remove
flow runs [--failed] [--automation] [--json]     flow logs <run> [-f] [--raw]
flow rerun <run> [--here]                        flow open <run> [--orca]
flow connector list | add | fork | remove | test | act
```

Run ids accept unique prefixes, like git.

## Layout

```
crates/flow-connector-sdk   protocol types + serve()
crates/flow-core         config, automations, schedules, dedupe/state (SQLite), connector host, built-ins
crates/flow-runner       mirrors, worktrees, isolation settings, Seatbelt profile, proxy, claude, actions
crates/flowd             scheduler, run queue (global + per-project limits), unix socket API, web UI (ui/index.html)
crates/flow-cli          `flow`
connectors/{github,todoist}
```

## Known limitations

- Todoist uses the v1 REST API. It has unit tests but hasn't been tested against a live account.
- Strict-mode networking only works for tools that respect `HTTPS_PROXY`. Anything else is blocked by Seatbelt rather than leaking.
- Linux support (systemd unit, bubblewrap sandbox) is implemented but untested. Strict mode is macOS-only.
- `flow open --orca` adds the worktree to Orca as a repo through `orca repo add`.
- `max_concurrent_runs` is read when the daemon starts. Automations, connectors and projects reload on every tick, every 20 seconds.
