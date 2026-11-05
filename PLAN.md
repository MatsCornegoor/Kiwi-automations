# kiwi: local Claude Code automation runner

A local automation tool written in Rust. Data from connectors (GitHub, Todoist, timers and more) triggers headless Claude Code sessions. Each run gets its own isolated git worktree, and everything runs on your machine whenever it is on.

## Inspiration

| From | What we take |
|---|---|
| [Orca](https://github.com/stablyai/orca) automations | Schedules (presets, cron, RRULE), `precheck`, a missed-run grace window, fresh or reused sessions, run history with Succeeded/Failed/Skipped, manual `run` and `rerun`, the "create disabled, test, enable" flow |
| [bb](https://github.com/get-bb/bb) connectors | Forkable built-in connectors that use only the public SDK, connectors installed from a local path or git, connector identity that can be renamed when forked, bundled skills, worktree setup scripts |

**What kiwi adds:** automations triggered by data sources rather than only by time, one automation fanned out over many projects, no GUI required, and strict isolation of every run.

## Goals

- Everything runs locally. No cloud service is required.
- Each run gets an isolated worktree.
- A single automation can target multiple projects.
- Data sources are connectors. GitHub, Todoist and the timer ship as built-ins, and every built-in can be forked.
- Runs happen while the computer is on. A launchd agent runs the daemon and catches up on missed runs after wake.
- Automations are short markdown files that reference Claude skills and connectors.
- Claude can only touch the kiwi root folder.

## Concepts

| Concept | Description |
|---|---|
| **Project** | A git repo registered in `kiwi.toml`. kiwi keeps its own bare mirror clone of it under `~/.kiwi/repos/` |
| **Connector** | A directory with a `connector.toml` manifest and an executable that speaks JSON-RPC over stdio. A connector can provide **sources** (fetch items), **actions** (write-backs), **skills** and an **MCP server** |
| **Automation** | A markdown file with frontmatter for the trigger, projects, skill, Claude options and actions. The body is the prompt template |
| **Run** | One item × one project, handled in one worktree by one Claude session, with its result stored in SQLite |

## Architecture

```
 ┌─────────────┐  poll / schedule  ┌───────────────┐   new items   ┌───────────────────┐
 │  connectors    │ ◄──────────────── │  scheduler    │ ────────────► │  runner           │
 │  github     │ ─── items ──────► │  + dedupe DB  │               │  mirror → worktree│
 │  todoist    │                   └───────────────┘               │  setup script     │
 │  timer      │                                                   │  claude -p        │
 │  ext: any   │ ◄── actions (comment, close task) ────────────────┴───────────────────┘
 └─────────────┘
        kiwid (launchd agent)  ◄── unix socket ──►  kiwi CLI
```

### Workspace layout

```
crates/
  kiwi-core/        # config, automation parsing, scheduler, dedupe (SQLite)
  kiwi-runner/      # mirrors, worktrees, setup scripts, claude process, logs, isolation
  kiwi-connector-sdk/  # protocol types + helpers for writing connectors in Rust
  kiwid/            # daemon (tokio), unix socket API
  kiwi-cli/         # `kiwi` binary
connectors/
  github/           # built-in, SDK-only, forkable
  todoist/
  timer/
```

### Files on disk

```
~/.config/kiwi/
  kiwi.toml                      # projects, global limits, connector credentials (keychain refs)
  automations/*.md
  connectors/<id>/                  # installed or forked connectors

~/.kiwi/                         # the ONLY folder Claude can touch
  repos/<project>.git            # bare mirror clones (fetched before each run)
  worktrees/<project>/<run-id>/
  runs/<run-id>/settings.json    # generated Claude settings
  runs/<run-id>/mcp.json         # merged connector MCP config
  logs/<run-id>.jsonl            # claude stream-json output
  logs/<run-id>.md               # readable transcript of the session
  kiwi.db                        # SQLite: seen items, runs, schedules
```

### Crates

`tokio`, `clap`, `serde`, `toml`, `serde_yaml` (frontmatter), `minijinja` (prompt templates), `rusqlite`, `ureq` (connectors' HTTP), `croner` (cron), `rrule`, `humantime`, `tracing`, `wait-timeout`. Secrets resolve through `security` (keychain), env vars or a command, so no keyring crate is needed. Hot-reload works by re-reading config on every scheduler tick, so no file watcher is needed.

## Configuration

### `kiwi.toml`

```toml
root = "~/.kiwi"
max_concurrent_runs = 2

[projects.webshop]
remote = "git@github.com:me/webshop.git"   # or path = "~/code/webshop"
base = "main"
setup = "pnpm install --frozen-lockfile"   # runs in each new worktree

[projects.api]
path = "~/code/api"
base = "main"

[connectors.github]
token = "keychain:kiwi-github"             # fallback: `gh auth token`

[connectors.todoist]
token = "keychain:kiwi-todoist"
```

### Automation file (`automations/fix-labelled-issues.md`)

```markdown
---
name: fix-labelled-issues
trigger:
  source: github.issues             # <connector>.<source>
  query: { label: claude, state: open }
  poll: every 15m                   # or schedule: "weekdays 09:00" | cron | RRULE
retrigger: never                    # never | on-change
projects: [webshop, api]            # or "*" or route: "{{item.repo}}"
precheck: "gh auth status"          # non-zero exit = run is skipped
missed_run_grace: 2h
session: fresh                      # fresh | reuse
uses: [github]                      # connectors whose skills + MCP get attached
skill: github:fix-issue
claude:
  model: sonnet
  max_budget_usd: 5               # `--max-turns` isn't a documented flag; budget + timeout cap runs instead
  timeout: 45m
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Bash(pnpm test:*)", "Bash(git commit:*)"]
isolation: standard                 # standard | strict
on_success:
  - github.comment: "Draft fix on branch {{run.branch}}"
on_failure: []
cleanup: keep-if-changed            # keep | keep-if-changed | delete
enabled: false                      # create disabled, test with `kiwi automations run`, then enable
---
Use the fix-issue skill on this GitHub issue.

# {{item.title}}
{{item.body}}

Link: {{item.url}}
```

A timer-only automation uses `trigger: { schedule: "daily 08:00" }` and needs no data source.

## Connector system

A connector is a directory:

```
connectors/github/
  connector.toml
  bin/kiwi-github            # any executable (Rust via SDK, or bb/python/bash)
  skills/fix-issue/SKILL.md
  mcp.json                   # optional MCP server exposed to Claude during runs
```

```toml
id = "github"                # identity: renamed when forked
version = "0.1.0"
sdk = "1"                    # protocol version floor
command = "bin/kiwi-github"

[provides]
sources = ["issues", "prs", "notifications"]
actions = ["comment", "label", "open_pr"]
skills  = ["fix-issue", "review-pr"]
mcp     = true

[network]
allowed_domains = ["github.com", "api.github.com"]   # merged into the run's sandbox allowlist
```

### Protocol (JSON-RPC over stdio)

```json
→ {"op":"fetch","source":"issues","query":{...},"config":{...}}
← {"items":[{"id":"gh:me/webshop#42","rev":"2026-11-03T10:00:00Z","fields":{...}}]}

→ {"op":"act","action":"comment","item":{...},"run":{...},"args":{...}}
← {"ok":true}
```

- **Dedupe:** SQLite stores `(automation, item.id, item.rev)`. An item fires once. With `retrigger: on-change` it fires again when `rev` changes.
- **Timer** is a source that yields one item per tick.
- **Built-ins are forkable.** They use only `kiwi-connector-sdk`. `kiwi connector fork github my-github` copies the source, renames the identity and builds it.
- **Install:** `kiwi connector add ./path` or `kiwi connector add git+https://…`.
- **Skills and MCP:** for each connector in `uses`, the connector's skills are linked into `<worktree>/.claude/skills`, and its MCP server goes into the run's `mcp.json`. Claude can then act on the source directly, for example by commenting on an issue.

## Runner

1. `git -C repos/<project>.git fetch`, then `worktree add worktrees/<project>/<run> -b kiwi/<automation>/<short-id> origin/<base>`
2. Run `precheck`. A non-zero exit records the run as **Skipped**.
3. Run the project's `setup` script inside the worktree, under the same isolation as Claude.
4. Link connector skills, then write `settings.json` and `mcp.json` for the run.
5. Spawn `claude -p` with `cwd = worktree` and a cleared environment, and stream its output to `logs/<run>.jsonl`.
6. Record the result (status, cost, turns, whether there is a diff or new commits). Then run the `on_success`/`on_failure` actions through the connector's `act`.
7. Apply the cleanup policy with `git worktree remove`.

A tokio semaphore caps parallel runs globally, with a default per-project limit of 1.

Results reach your own checkout through `git push origin kiwi/...`, or by adding the mirror as a remote: `git remote add kiwi ~/.kiwi/repos/webshop.git`.

## Isolation

The rule: **Claude can only touch `~/.kiwi`.** Bare mirrors keep git metadata inside the root as well. A worktree's `.git` file points to `repos/<project>.git/worktrees/...` and never to your real checkout.

### Layer 1: standard (default)

The runner generates `runs/<run>/settings.json` for each run:

```json
{
  "permissions": {
    "defaultMode": "dontAsk",
    "blockReadsOutsideWorkingDirectories": true,
    "allow": [
      "Read", "Glob", "Grep",
      "Edit(//Users/<me>/.kiwi/worktrees/webshop/<run>/**)",
      "Write(//Users/<me>/.kiwi/worktrees/webshop/<run>/**)",
      "Bash(pnpm test:*)", "Bash(git commit:*)"
    ]
  },
  "sandbox": {
    "enabled": true,
    "allowUnsandboxedCommands": false,
    "failIfUnavailable": true,
    "filesystem": {
      "denyRead":  ["~/"],
      "allowRead": ["~/.kiwi", "~/.npm", "~/.cargo"],
      "allowWrite": ["~/.kiwi/repos/webshop.git"]
    },
    "credentials": { "files": [{ "path": "~/.ssh", "mode": "deny" }] },
    "network": {
      "allowedDomains": ["github.com", "registry.npmjs.org"],
      "strictAllowlist": true
    }
  }
}
```

The runner starts Claude like this:

```
claude -p "<rendered prompt>" \
  --output-format stream-json \
  --settings ~/.kiwi/runs/<run>/settings.json \
  --setting-sources project,local \
  --strict-mcp-config --mcp-config ~/.kiwi/runs/<run>/mcp.json \
  --model <model> --max-budget-usd <usd>
```

- `dontAsk` denies anything not explicitly allowed. **`bypassPermissions` is never used**, because it would also auto-approve sandbox escapes.
- Path-scoped `Edit`/`Write` plus `blockReadsOutsideWorkingDirectories` cover the file tools. The sandbox covers only Bash.
- The sandbox runs Bash and the processes it starts under Seatbelt on macOS (bubblewrap on Linux), with network traffic going through an allowlist. The allowlist merges the automation's settings with each used connector's `[network]`.
- `--setting-sources project,local` and `--strict-mcp-config` keep personal user hooks, MCP servers and permission defaults out of automated runs.
- The process starts with `Command::env_clear()`. It receives only `PATH`, `HOME`, `TMPDIR` and `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`).

**Known gap:** hooks, local MCP servers and the Claude process itself run outside Claude Code's sandbox.

### Layer 2: strict (opt-in, `isolation: strict`)

- Wrap the whole `claude` process (plus the MCP servers and the setup script) in a kiwi Seatbelt profile with `sandbox-exec -f kiwi.sb claude …`. The profile denies writes everywhere except `~/.kiwi`, `~/.claude*` and `$TMPDIR`, and denies reads of sensitive folders such as `~/.ssh` and `~/Documents`. Borrow from `@anthropic-ai/sandbox-runtime`.
- macOS may refuse nested Seatbelt sandboxes. If it does, disable Claude Code's inner sandbox in strict mode and enforce the network rules in the outer profile.
- Possible later step: run `kiwid` as a dedicated macOS user that owns `~/.kiwi`, so Unix permissions do the isolation.

### Isolation tests (part of M0)

Each test runs as an automated run and checks that the operation is **refused**:
- reading `~/.ssh/id_*` through the Read tool and through Bash
- writing a file outside `~/.kiwi` through Edit and through Bash
- `curl` to a domain that isn't on the allowlist
- an environment variable such as `GITHUB_TOKEN` being visible inside the session

## Running while the computer is on

- `kiwi install` writes a launchd **LaunchAgent** (`RunAtLoad`, `KeepAlive`), so `kiwid` runs while you're logged in. On Linux it writes a `systemd --user` unit instead.
- `kiwid` stores `last_fired_at` for each automation. On startup or wake, a missed schedule fires **once** if it falls within `missed_run_grace`. Older misses are recorded as Skipped.
- Changes to automations, connectors and projects are picked up on the next scheduler tick (every 20s).

## CLI

```
kiwi install | uninstall | status

kiwi automations list | show <name> | create | edit <name>
kiwi automations enable <name> | disable <name>
kiwi automations run <name> [--project p] [--dry-run]
kiwi automations runs <name>
kiwi automations remove <name>

kiwi runs [--failed]
kiwi logs <run> [-f]
kiwi rerun <run>
kiwi open <run>                  # open worktree in editor, or in Orca via `orca` CLI

kiwi connector list | add <src> | fork <id> <new-id> | remove <id>
kiwi connector test <id> <source> --query '{...}'
```

## Milestones

| | Scope | Done when |
|---|---|---|
| **M0** | Cargo workspace, `kiwi.toml` + automation parsing, bare mirrors, worktree creation, setup script, Layer 1 isolation, `kiwi automations run` spawning `claude -p` with streamed logs, isolation tests | A manual run produces a branch in a worktree, and all isolation tests pass |
| **M1** | SQLite run history, `runs` / `logs` / `rerun`, `precheck`, cleanup policies | Runs are inspectable and repeatable |
| **M2** | `kiwid` daemon, unix socket, schedules (presets, cron, RRULE), launchd install, missed-run grace, enable/disable | A timer automation fires on its own and catches up after sleep |
| **M3** | `kiwi-connector-sdk`, JSON-RPC protocol, `timer` as a connector, `github` connector (sources, actions, skills, MCP), dedupe | A labelled GitHub issue triggers a run and gets a comment back |
| **M4** | `todoist` connector, multi-project fan-out and routing, per-project concurrency, `connector add` / `fork` | One automation runs across several projects; a forked connector works next to its original |
| **M5** | macOS notifications, `kiwi open` with the Orca integration, strict isolation, hot-reload, maybe a small local web UI | — |

## Open questions

1. **UI:** Is the CLI enough, or should there be a local web dashboard later, like bb's surfaces?
2. **Providers:** Claude only, or a `provider` field so Codex and others can run too, as in Orca and bb?
3. **Write-backs:** Should the defaults open PRs automatically, or only push branches and comment?
4. **Strict isolation:** Is a nested Seatbelt profile enough, or is the dedicated macOS user worth the extra setup?

## Implementation notes (2026-11-04)

All milestones M0–M5 are implemented, apart from the optional web UI. Where the implementation differs from the plan:

- **Run limits:** `claude -p` has no documented `--max-turns`, so runs are capped with `claude.max_budget_usd` (`--max-budget-usd`) and `claude.timeout`.
- **Strict isolation:** macOS refuses nested Seatbelt sandboxes (`sandbox_apply: Operation not permitted`). Strict mode therefore:
  - runs the whole process under kiwi's own profile
  - only allows outbound connections to localhost
  - starts a per-run allowlist proxy and sets `HTTPS_PROXY`
  - turns off Claude Code's own Bash sandbox
- **`autocommit`:** defaults to true. It commits whatever Claude left uncommitted so the branch carries the work.
- **Tool hints:** the system prompt lists the allowed tools, so Claude runs commands one at a time instead of chaining a denied command.
- **`kiwi selftest`:** this is how the M0 isolation tests are delivered. It runs real sessions that try to read and write outside the root, reach a domain that isn't allowlisted, and read a secret from kiwi's environment, then confirms that committing inside the worktree still works. It also flags steps the model didn't attempt, since those checks are inconclusive.
- **Socket path:** if the daemon socket path would exceed the unix socket length limit, it falls back to `/tmp/kiwid-<hash>.sock`.

## Desktop app iteration (2026-11-04)

- **Connectors:** "plugins" are now called connectors everywhere. That covers the `connectors/` folder, `connector.toml`, the `[connectors.<id>]` config section, `kiwi connector …`, and `kiwi-connector-sdk`.
- **Built-in timer:** the timer is part of the app, not a connector. Use `trigger.schedule` (presets, cron, RRULE) or `poll: every …`.
- **Desktop app:** the web UI is gone. Kiwi is a native egui/eframe app (`crates/kiwi-app`, bundled as `Kiwi.app`) that runs the engine in-process (`crates/kiwi-engine`, formerly `kiwid`). Closing the window keeps Kiwi running in the menu bar. It can start at login. The CLI talks to the app over the same socket, and `kiwi up` remains for headless machines.
- **Forms, not text fields:** automations are edited in a form and written back as minimal frontmatter (`automation::to_markdown`). Connector settings come from `[[settings]]` in the manifest, and secrets can go to the Keychain. Projects and global settings are edited through `config_edit`, which uses `toml_edit` so comments are kept.
- **Connector authoring:** connectors are built from Claude Code through the MCP server (`kiwi mcp`), following `docs/connector-guide.md`. The copy-paste prompt and `kiwi connector prompt` are gone.
- **MCP:** `kiwi mcp` exposes everything over stdio MCP: automations, runs, projects, settings, the engine and connectors. `kiwi mcp install` (or the app's **Build a connector**) registers it with Claude Code at user scope.
- **Pull requests:** `pull_request: { draft }` replaces the Git options under *After the run*. Auto-commit is always on, and opening a PR pushes the branch. The bundled `kiwi-pr` skill loads automatically (with an override in `~/.config/kiwi/skills/` if you want one). It has Claude write `.kiwi/pr.md` inside the sandbox. Kiwi then pushes and runs `gh pr create` outside the sandbox and stores `pr_url` on the run.
- **Look:** the app follows shadcn/ui: zinc tokens for light and dark, Geist, outline buttons, segmented tabs and outline badges (`crates/kiwi-app/src/widgets.rs`).
