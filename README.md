# Kiwi

A macOS app that runs Claude Code for you. Connectors (GitHub, Todoist, or anything you script) and the built-in timer produce work. Each item starts a headless Claude Code session in its own git worktree. The session is sandboxed so it can only touch Kiwi's own folder.

```
 connectors / timer ──items──► engine (scheduler + dedupe) ──► runner: mirror → worktree → claude -p → push → actions
```

The design is in [PLAN.md](PLAN.md).

## Install

```sh
make install     # builds Kiwi.app (release) and copies it to /Applications
```

Open **Kiwi** from Spotlight or Launchpad. The app contains the engine:
- Closing the window keeps Kiwi running in the menu bar. From the menu bar icon you can open it, pause scheduling or quit.
- **Settings → Start at login** starts Kiwi in the menu bar when you log in.
- The `kiwi` command line tool is inside the bundle: `ln -s /Applications/Kiwi.app/Contents/MacOS/kiwi ~/.local/bin/kiwi`.

Requirements: Claude Code (`claude`) logged in, `git`, and macOS 11 or later. On Linux, build with `cargo build --release` and run `target/release/kiwi-app`, or run headless with `kiwi up`. Linux needs `bubblewrap` and `socat` for the sandbox.

## The app

| Page | What you do there |
|---|---|
| **Automations** | Turn automations on and off, run them now, and create or edit them in a form: when (manual, schedule, or connector items), where (projects), Claude settings (connectors, skill, model, budget, isolation, permissions), what happens after the run (pull request, cleanup, actions), and the prompt |
| **Runs** | Filter the history and open a run to watch it live: Claude's messages, tool calls, sandbox denials and the result. Also the prompt and the Kiwi, setup, stderr and network logs. You can rerun a run, or open its worktree in your editor or in Orca. When the Claude sign-in has expired, every page shows a banner with a **Sign in** button, and afterwards one to rerun what failed |
| **Connectors** | A settings form per connector (secrets go to the macOS Keychain), a status check, "Try it" to fetch sample items, adding a connector from a folder, and **Build a connector**, which adds Kiwi's MCP server to Claude Code so Claude can build connectors for you |
| **Projects** | Add a local folder or a git remote, with base branch, GitHub repo, setup script and extra network domains |
| **Settings** | Theme (system, light or dark), pause scheduling, start at login, parallel runs, notifications, Claude sign-in, Claude login token and network allowlist. Changes apply immediately |

The UI follows [shadcn/ui](https://ui.shadcn.com): a zinc palette in light and dark (following the system), the Geist font, outline buttons and badges, and segmented tabs. Geist is bundled under the SIL Open Font License (`crates/kiwi-app/assets/fonts/LICENSE.TXT`).

Every form writes the same files you can edit by hand: `~/.config/kiwi/kiwi.toml` (comments are kept) and `~/.config/kiwi/automations/*.md`.

## Claude Code (MCP)

`kiwi mcp` is an MCP server, so Claude Code can control everything Kiwi does: automations (write, dry-run, enable, run), runs (status, logs, transcripts, reruns, retries), projects, settings, the engine (status, pause, doctor, start at login) and connectors. **New connectors are built this way.** Claude writes the connector, installs it, fills in its settings and tests it, all through the server's tools.

Add it once, for all your projects:

```sh
kiwi mcp install     # runs `claude mcp add --scope user kiwi -- <path to kiwi> mcp`
kiwi mcp command     # or print that command to run yourself
```

In the app, **Connectors → Build a connector → Add to Claude Code** does the same. Restart Claude Code, then ask, for example, "build a kiwi connector for Linear issues labelled claude" or "why did my last kiwi run fail?". The server also offers a `build-connector` prompt and the guides as resources (`kiwi://guide/connectors`, `kiwi://guide/automations`).

Starting runs, reruns and pausing go through the running engine (the app or `kiwi up`). Everything else works on the files and the run history directly.

## Headless and CLI

```sh
kiwi up          # run the engine without the app (servers); `kiwi install` starts it at login
kiwi status      # talks to the running app or engine
kiwi pause | resume
kiwi automations run fix-typos [--daemon]
kiwi doctor      # claude, git, sandbox, projects, connectors, automations
kiwi selftest    # real Claude sessions try to escape the isolation; every attempt must fail
```

## Development

```sh
make dev           # debug build of the app on an isolated instance (.dev/) with a demo project
make dev-fake      # same, but a fake `claude` streams a scripted session (no API cost)
scripts/dev.sh --signed-out   # fake `claude` with an expired sign-in (--expiring: one about to end)
make dev-watch     # rebuild + relaunch on Rust changes (cargo install cargo-watch)
make dev-headless  # engine only
make dev-reset     # wipe .dev/
make app           # build target/Kiwi.app without installing
make test lint
```

The dev instance never touches `~/.config/kiwi` or `~/.kiwi`, so it can run next to your real Kiwi app. To check a page without clicking through the app: `KIWI_APP_SCREENSHOT=out.png KIWI_APP_PAGE=automation:demo-fix target/debug/kiwi-app` renders the page, saves a PNG and quits.

## Pull requests

Under **After the run**, choose **Create a pull request (kiwi-pr skill)**, or set it in the file:

```yaml
pull_request:
  draft: true
```

The `kiwi-pr` skill is built into Kiwi and loads automatically; there's nothing to install. To customise it, put your own copy in `~/.config/kiwi/skills/kiwi-pr/SKILL.md`. Other folders there can be used as an automation's `skill: <name>`.

When the run finishes:
1. At the end of the run, Claude uses the skill to write the title and description to `.kiwi/pr.md`, following the repo's PR template and style. It doesn't push and has no GitHub credentials.
2. Kiwi then pushes the branch and runs `gh pr create` outside the sandbox, using your own `gh` login. Local-path projects push to their `origin`.
3. The link is stored on the run, shown in the app, and available to actions as `{{ run.pr_url }}`.

The run is marked failed when the PR can't be opened. Runs without commits don't open a PR.

## Timer

Schedules are built in. You don't need a connector for them:

```yaml
trigger:
  schedule: weekdays 09:00   # hourly | daily 08:30 | weekly fri 17:00 | "0 9 * * 1-5" | "RRULE:FREQ=WEEKLY;BYDAY=TU"
missed_run_grace: 2h         # asleep at 09:00? run once on wake if it's at most 2h late
```

`poll: every 30m` repeats at a fixed interval. With a `source`, it sets how often Kiwi checks the connector for new items.

## Automations

Each automation is a markdown file in `~/.config/kiwi/automations/`. The frontmatter configures it and the body is the prompt, a [minijinja](https://docs.rs/minijinja) template.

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

Every run saves the whole Claude conversation: `~/.kiwi/logs/<run>.jsonl` is the raw stream-json, and `~/.kiwi/logs/<run>.md` is a readable transcript with the prompt, messages, thinking, every tool call and its full result. Open it with **Open transcript** on the run page or print it with `kiwi logs <run> --transcript`.

**Routing.** With a source, `route` sends each item to its own project. It can be a template (`"{{ item.repo }}"`, which matches a project's `repo`) or a mapping from an item field to projects, set up in the app under **Where → Map a field**. There you pick, for example, a Todoist project from a list and the repo it goes to. Items without a mapping are skipped, show up once in Runs, and run as soon as you map them (or go to an `otherwise` project). Connectors declare mappable fields as `[[item_fields]]` and list their values through the `choices` call.

Templates can use `item.*` (the connector's fields plus `id` and `rev`), `project.name/base/repo`, `run.id/branch/worktree/status/changed/pushed/result/cost_usd/attempt/retry_of`, `automation.name` and `now`.

## Connectors

A connector is a folder in `~/.config/kiwi/connectors/<id>/`:

```
connector.toml     id, command, provides.{sources,actions,skills,mcp}, settings, network.allowed_domains
bin/…              the executable (any language)
skills/<name>/SKILL.md
mcp.json           optional; `{{ config.<key> }}` is filled from [connectors.<id>] in kiwi.toml
```

Each `[[settings]]` entry (`key`, `label`, `kind = text|secret|url|number|bool`, `help`, `required`) becomes a field in the app's settings form for that connector.

Connectors can also describe themselves; all of it is optional:
- **Declared fields.** `[sources.<name>]` and `[actions.<name>]` declare query fields and action args (`text`, `textarea`, `number`, `bool`, `select`, `multi`, with defaults, help, fixed `options` or `choices` from the connector, and `depends_on`). The app shows them as forms and automations are checked against them.
- **Incremental polls.** `fetch` can return a `cursor`. Kiwi sends it back on the next scheduled poll, so only changes are fetched. Todoist uses its sync API; GitHub uses `updated:>=`.
- **`enrich`.** Adds details, such as the comment thread, to items that are about to run.
- **Run changes.** Actions get the run's commits, changed files and diff, and each action's result is available to later ones as `{{ actions.<connector>.<action>.… }}`. `on_start` actions run when a run starts.

**To build your own connector,** ask Claude Code through the [MCP server](#claude-code-mcp). It follows [docs/connector-guide.md](docs/connector-guide.md), which explains the protocol and manifest below. You can still add a connector you wrote yourself with **Add from folder…** or `kiwi connector add`.

For each call, kiwi runs the command, writes one JSON request line to its stdin and reads one JSON response line from its stdout:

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

In Rust, implement `kiwi_connector_sdk::Connector` and call `serve()`. The built-in connectors are forkable, like bb's. `kiwi connector fork github my-github` writes the source together with a standalone `Cargo.toml` and builds it, so you get a renamed copy you can edit.

| Connector | Sources | Actions | Skills |
|---|---|---|---|
| `github` | `issues`, `prs`, `notifications` | `comment`, `label`, `close`, `open_pr` | `fix-issue`, `review-pr` (+ GitHub MCP) |
| `todoist` | `tasks` (`filter`, `project_id`, `label`) | `comment`, `close`, `label`, `update` | `do-task` |

```sh
kiwi connector list
kiwi connector test github issues --query '{"repo":"me/webshop","label":"claude"}'
kiwi connector act todoist comment --item '{"task_id":"123"}' --args '{"content":"hi"}'
kiwi connector add ./my-connector | git+https://github.com/me/kiwi-linear
```

## Isolation

Claude can only touch kiwi's root folder (`~/.kiwi`). Projects are cloned there as bare mirrors, so each worktree's git metadata also lives inside the root.

**Standard (default).** kiwi writes a settings file for each run and passes it with `--settings`, together with `--setting-sources project,local`, `--strict-mcp-config` and `--permission-mode dontAsk`:
- Permissions: anything not allowlisted is denied. `Edit` and `Write` are scoped to the worktree, and reads outside the working directory are blocked.
- Claude Code's sandbox covers Bash and every process it starts:
  - Seatbelt on macOS, bubblewrap on Linux
  - your home folder is unreadable except the root and package caches
  - writes go only to the worktree and its mirror
  - credentials are denied
  - the network is limited to an allowlist (built from the automation, the project, the connectors and `[isolation]`)
- `allowUnsandboxedCommands: false` and `failIfUnavailable: true` mean there is never an unsandboxed fallback.
- The environment is cleared, so tokens in kiwi's environment never reach Claude.

**Protected branches.** Runs can never write to `main`. Kiwi only pushes a run's own branch (`kiwi/<automation>/<id>`) for a pull request, and it refuses outright if that branch is protected:
- `protected_branches` in kiwi.toml (default `["main", "master"]`, editable under **Settings → Git**) lists them. A trailing `*` matches a prefix, like `release/*`. Each project's base branch is always protected.
- Claude can't push or merge itself: `git push`, `gh pr merge`, and the GitHub MCP tools that write commits or merge into any branch (`push_files`, `create_or_update_file`, `delete_file`, `merge_pull_request`, …) are denied in every run.
- Kiwi's own git commands ignore hooks, `core.fsmonitor` and `core.sshCommand` from the mirror, and push to the URL in kiwi.toml rather than the mirror's `origin`. Claude can write to the mirror, and those commands run outside the sandbox with your credentials.
- For a hard guarantee on GitHub's side as well, turn on branch protection for `main` in each repo's settings.

**Strict (`isolation: strict`, macOS).** The whole `claude` process, including MCP servers and the setup script, runs under a kiwi Seatbelt profile:
- writes are allowed only to the root and the few places Claude Code needs
- personal folders and secrets are unreadable
- outbound network is limited to localhost

A per-run proxy enforces the domain allowlist, and `HTTPS_PROXY` points Claude and its tools at it. macOS refuses nested sandboxes, so in this mode Claude Code's own Bash sandbox is turned off. The outer profile and the permission rules do that job.

`kiwi selftest [--strict]` checks all of this with real sessions:
- reading and writing outside the root fails
- `curl` to a host that isn't allowlisted fails
- leaked environment variables are not visible
- committing inside the worktree still works

## CLI

```
kiwi up | init | install | uninstall | status | pause | resume | doctor | selftest [--strict]
kiwi automations list | show | create | edit | enable | disable | run [--dry-run|--daemon|--all|--item|--project] | runs | remove
kiwi runs [--failed] [--automation] [--json]     kiwi logs <run> [-f] [--raw] [--transcript]
kiwi rerun <run> [--here]                        kiwi open <run> [--orca]
kiwi connector list | add | fork | remove | test | act
kiwi mcp [serve | install | command]
```

Run ids accept unique prefixes, like git.

## Layout

```
crates/kiwi-connector-sdk  protocol types + serve()
crates/kiwi-core           config (+ comment-preserving edits), automations (+ serializer), schedules, state (SQLite), connector host, built-ins
crates/kiwi-runner         mirrors, worktrees, isolation settings, Seatbelt profile, proxy, claude, actions
crates/kiwi-engine         scheduler, run queue (global + per-project limits), control socket, start-at-login
crates/kiwi-app            the egui desktop app (engine in-process, menu bar icon)
crates/kiwi-cli            `kiwi`, including the MCP server (`mcp.rs`, `mcp_tools.rs`)
connectors/{github,todoist}
scripts/                   dev.sh, bundle-macos.sh
docs/connector-guide.md    how to build a connector (served by `kiwi mcp`)
docs/automation-guide.md   the automation format (served by `kiwi mcp`)
skills/kiwi-pr             the bundled kiwi-pr skill
```

## Known limitations

- Todoist uses the v1 REST API. It has unit tests but hasn't been tested against a live account.
- Strict-mode networking only works for tools that respect `HTTPS_PROXY`. Anything else is blocked by Seatbelt rather than leaking.
- Linux support (systemd unit, bubblewrap sandbox) is implemented but untested. Strict mode is macOS-only.
- `kiwi open --orca` adds the worktree to Orca as a repo through `orca repo add`.
- `max_concurrent_runs` is read when the engine starts, so changing it needs a restart. Automations, connectors and projects reload on every tick, every 20 seconds.
- Kiwi.app is ad-hoc signed, not notarized. That's fine for a build you made yourself, but sharing it with others needs a Developer ID.
- Quitting the app (or killing it) stops runs in progress. They are marked as interrupted the next time Kiwi starts.
