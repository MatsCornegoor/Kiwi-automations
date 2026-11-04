# flow: local Claude Code automation runner

A local automation tool written in Rust. Data from plugins (GitHub, Todoist, timers and more) triggers headless Claude Code sessions. Each run gets its own isolated git worktree, and everything runs on your machine whenever it is on.

## Inspiration

| From | What we take |
|---|---|
| [Orca](https://github.com/stablyai/orca) automations | Schedules (presets, cron, RRULE), `precheck`, a missed-run grace window, fresh or reused sessions, run history with Succeeded/Failed/Skipped, manual `run` and `rerun`, the "create disabled, test, enable" flow |
| [bb](https://github.com/get-bb/bb) plugins | Forkable built-in plugins that use only the public SDK, plugins installed from a local path or git, plugin identity that can be renamed when forked, bundled skills, worktree setup scripts |

**What flow adds:** automations triggered by data sources rather than only by time, one automation fanned out over many projects, no GUI required, and strict isolation of every run.

## Goals

- Everything runs locally. No cloud service is required.
- Each run gets an isolated worktree.
- A single automation can target multiple projects.
- Data sources are plugins. GitHub, Todoist and the timer ship as built-ins, and every built-in can be forked.
- Runs happen while the computer is on. A launchd agent runs the daemon and catches up on missed runs after wake.
- Automations are short markdown files that reference Claude skills and plugins.
- Claude can only touch the flow root folder.

## Concepts

| Concept | Description |
|---|---|
| **Project** | A git repo registered in `flow.toml`. flow keeps its own bare mirror clone of it under `~/.flow/repos/` |
| **Plugin** | A directory with a `plugin.toml` manifest and an executable that speaks JSON-RPC over stdio. A plugin can provide **sources** (fetch items), **actions** (write-backs), **skills** and an **MCP server** |
| **Automation** | A markdown file with frontmatter for the trigger, projects, skill, Claude options and actions. The body is the prompt template |
| **Run** | One item × one project, handled in one worktree by one Claude session, with its result stored in SQLite |

## Architecture

```
 ┌─────────────┐  poll / schedule  ┌───────────────┐   new items   ┌───────────────────┐
 │  plugins    │ ◄──────────────── │  scheduler    │ ────────────► │  runner           │
 │  github     │ ─── items ──────► │  + dedupe DB  │               │  mirror → worktree│
 │  todoist    │                   └───────────────┘               │  setup script     │
 │  timer      │                                                   │  claude -p        │
 │  ext: any   │ ◄── actions (comment, close task) ────────────────┴───────────────────┘
 └─────────────┘
        flowd (launchd agent)  ◄── unix socket ──►  flow CLI
```

### Workspace layout

```
crates/
  flow-core/        # config, automation parsing, scheduler, dedupe (SQLite)
  flow-runner/      # mirrors, worktrees, setup scripts, claude process, logs, isolation
  flow-plugin-sdk/  # protocol types + helpers for writing plugins in Rust
  flowd/            # daemon (tokio), unix socket API
  flow-cli/         # `flow` binary
plugins/
  github/           # built-in, SDK-only, forkable
  todoist/
  timer/
```

### Files on disk

```
~/.config/flow/
  flow.toml                      # projects, global limits, plugin credentials (keychain refs)
  automations/*.md
  plugins/<id>/                  # installed or forked plugins

~/.flow/                         # the ONLY folder Claude can touch
  repos/<project>.git            # bare mirror clones (fetched before each run)
  worktrees/<project>/<run-id>/
  runs/<run-id>/settings.json    # generated Claude settings
  runs/<run-id>/mcp.json         # merged plugin MCP config
  logs/<run-id>.jsonl            # claude stream-json output
  flow.db                        # SQLite: seen items, runs, schedules
```

### Crates

`tokio`, `clap`, `serde`, `toml`, `serde_yaml` (frontmatter), `minijinja` (prompt templates), `rusqlite`, `reqwest`, `croner` (cron), `rrule`, `humantime`, `tracing`, `keyring`, `notify` (hot-reload).

## Configuration

### `flow.toml`

```toml
root = "~/.flow"
max_concurrent_runs = 2

[projects.webshop]
remote = "git@github.com:me/webshop.git"   # or path = "~/code/webshop"
base = "main"
setup = "pnpm install --frozen-lockfile"   # runs in each new worktree

[projects.api]
path = "~/code/api"
base = "main"

[plugins.github]
token = "keychain:flow-github"             # fallback: `gh auth token`

[plugins.todoist]
token = "keychain:flow-todoist"
```

### Automation file (`automations/fix-labelled-issues.md`)

```markdown
---
name: fix-labelled-issues
trigger:
  source: github.issues             # <plugin>.<source>
  query: { label: claude, state: open }
  poll: every 15m                   # or schedule: "weekdays 09:00" | cron | RRULE
retrigger: never                    # never | on-change
projects: [webshop, api]            # or "*" or route: "{{item.repo}}"
precheck: "gh auth status"          # non-zero exit = run is skipped
missed_run_grace: 2h
session: fresh                      # fresh | reuse
uses: [github]                      # plugins whose skills + MCP get attached
skill: github:fix-issue
claude:
  model: sonnet
  max_turns: 40
  allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write", "Bash(pnpm test:*)", "Bash(git commit:*)"]
isolation: standard                 # standard | strict
on_success:
  - github.comment: "Draft fix on branch {{run.branch}}"
on_failure: []
cleanup: keep-if-changed            # keep | keep-if-changed | delete
enabled: false                      # create disabled, test with `flow automations run`, then enable
---
Use the fix-issue skill on this GitHub issue.

# {{item.title}}
{{item.body}}

Link: {{item.url}}
```

A timer-only automation uses `trigger: { schedule: "daily 08:00" }` and needs no data source.

## Plugin system

A plugin is a directory:

```
plugins/github/
  plugin.toml
  bin/flow-github            # any executable (Rust via SDK, or bb/python/bash)
  skills/fix-issue/SKILL.md
  mcp.json                   # optional MCP server exposed to Claude during runs
```

```toml
id = "github"                # identity: renamed when forked
version = "0.1.0"
sdk = "1"                    # protocol version floor
command = "bin/flow-github"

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
- **Built-ins are forkable.** They use only `flow-plugin-sdk`. `flow plugin fork github my-github` copies the source, renames the identity and builds it.
- **Install:** `flow plugin add ./path` or `flow plugin add git+https://…`.
- **Skills and MCP:** for each plugin in `uses`, the plugin's skills are linked into `<worktree>/.claude/skills`, and its MCP server goes into the run's `mcp.json`. Claude can then act on the source directly, for example by commenting on an issue.

## Runner

1. `git -C repos/<project>.git fetch`, then `worktree add worktrees/<project>/<run> -b flow/<automation>/<short-id> origin/<base>`
2. Run `precheck`. A non-zero exit records the run as **Skipped**.
3. Run the project's `setup` script inside the worktree, under the same isolation as Claude.
4. Link plugin skills, then write `settings.json` and `mcp.json` for the run.
5. Spawn `claude -p` with `cwd = worktree` and a cleared environment, and stream its output to `logs/<run>.jsonl`.
6. Record the result (status, cost, turns, whether there is a diff or new commits). Then run the `on_success`/`on_failure` actions through the plugin's `act`.
7. Apply the cleanup policy with `git worktree remove`.

A tokio semaphore caps parallel runs globally, with a default per-project limit of 1.

Results reach your own checkout through `git push origin flow/...`, or by adding the mirror as a remote: `git remote add flow ~/.flow/repos/webshop.git`.

## Isolation

The rule: **Claude can only touch `~/.flow`.** Bare mirrors keep git metadata inside the root as well. A worktree's `.git` file points to `repos/<project>.git/worktrees/...` and never to your real checkout.

### Layer 1: standard (default)

The runner generates `runs/<run>/settings.json` for each run:

```json
{
  "permissions": {
    "defaultMode": "dontAsk",
    "blockReadsOutsideWorkingDirectories": true,
    "allow": [
      "Read", "Glob", "Grep",
      "Edit(//Users/<me>/.flow/worktrees/webshop/<run>/**)",
      "Write(//Users/<me>/.flow/worktrees/webshop/<run>/**)",
      "Bash(pnpm test:*)", "Bash(git commit:*)"
    ]
  },
  "sandbox": {
    "enabled": true,
    "allowUnsandboxedCommands": false,
    "failIfUnavailable": true,
    "filesystem": {
      "denyRead":  ["~/"],
      "allowRead": ["~/.flow", "~/.npm", "~/.cargo"],
      "allowWrite": ["~/.flow/repos/webshop.git"]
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
  --settings ~/.flow/runs/<run>/settings.json \
  --setting-sources project,local \
  --strict-mcp-config --mcp-config ~/.flow/runs/<run>/mcp.json \
  --model <model> --max-turns <n>
```

- `dontAsk` denies anything not explicitly allowed. **`bypassPermissions` is never used**, because it would also auto-approve sandbox escapes.
- Path-scoped `Edit`/`Write` plus `blockReadsOutsideWorkingDirectories` cover the file tools. The sandbox covers only Bash.
- The sandbox runs Bash and the processes it starts under Seatbelt on macOS (bubblewrap on Linux), with network traffic going through an allowlist. The allowlist merges the automation's settings with each used plugin's `[network]`.
- `--setting-sources project,local` and `--strict-mcp-config` keep personal user hooks, MCP servers and permission defaults out of automated runs.
- The process starts with `Command::env_clear()`. It receives only `PATH`, `HOME`, `TMPDIR` and `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`).

**Known gap:** hooks, local MCP servers and the Claude process itself run outside Claude Code's sandbox.

### Layer 2: strict (opt-in, `isolation: strict`)

- Wrap the whole `claude` process (plus the MCP servers and the setup script) in a flow Seatbelt profile with `sandbox-exec -f flow.sb claude …`. The profile denies writes everywhere except `~/.flow`, `~/.claude*` and `$TMPDIR`, and denies reads of sensitive folders such as `~/.ssh` and `~/Documents`. Borrow from `@anthropic-ai/sandbox-runtime`.
- macOS may refuse nested Seatbelt sandboxes. If it does, disable Claude Code's inner sandbox in strict mode and enforce the network rules in the outer profile.
- Possible later step: run `flowd` as a dedicated macOS user that owns `~/.flow`, so Unix permissions do the isolation.

### Isolation tests (part of M0)

Each test runs as an automated run and checks that the operation is **refused**:
- reading `~/.ssh/id_*` through the Read tool and through Bash
- writing a file outside `~/.flow` through Edit and through Bash
- `curl` to a domain that isn't on the allowlist
- an environment variable such as `GITHUB_TOKEN` being visible inside the session

## Running while the computer is on

- `flow install` writes a launchd **LaunchAgent** (`RunAtLoad`, `KeepAlive`), so `flowd` runs while you're logged in. On Linux it writes a `systemd --user` unit instead.
- `flowd` stores `last_fired_at` for each automation. On startup or wake, a missed schedule fires **once** if it falls within `missed_run_grace`. Older misses are recorded as Skipped.
- Changes to the automation files hot-reload through `notify`.

## CLI

```
flow install | uninstall | status

flow automations list | show <name> | create | edit <name>
flow automations enable <name> | disable <name>
flow automations run <name> [--project p] [--dry-run]
flow automations runs <name>
flow automations remove <name>

flow runs [--failed]
flow logs <run> [-f]
flow rerun <run>
flow open <run>                  # open worktree in editor, or in Orca via `orca` CLI

flow plugin list | add <src> | fork <id> <new-id> | remove <id>
flow plugin test <id> <source> --query '{...}'
```

## Milestones

| | Scope | Done when |
|---|---|---|
| **M0** | Cargo workspace, `flow.toml` + automation parsing, bare mirrors, worktree creation, setup script, Layer 1 isolation, `flow automations run` spawning `claude -p` with streamed logs, isolation tests | A manual run produces a branch in a worktree, and all isolation tests pass |
| **M1** | SQLite run history, `runs` / `logs` / `rerun`, `precheck`, cleanup policies | Runs are inspectable and repeatable |
| **M2** | `flowd` daemon, unix socket, schedules (presets, cron, RRULE), launchd install, missed-run grace, enable/disable | A timer automation fires on its own and catches up after sleep |
| **M3** | `flow-plugin-sdk`, JSON-RPC protocol, `timer` as a plugin, `github` plugin (sources, actions, skills, MCP), dedupe | A labelled GitHub issue triggers a run and gets a comment back |
| **M4** | `todoist` plugin, multi-project fan-out and routing, per-project concurrency, `plugin add` / `fork` | One automation runs across several projects; a forked plugin works next to its original |
| **M5** | macOS notifications, `flow open` with the Orca integration, strict isolation, hot-reload, maybe a small local web UI | — |

## Open questions

1. **UI:** Is the CLI enough, or should there be a local web dashboard later, like bb's surfaces?
2. **Providers:** Claude only, or a `provider` field so Codex and others can run too, as in Orca and bb?
3. **Write-backs:** Should the defaults open PRs automatically, or only push branches and comment?
4. **Strict isolation:** Is a nested Seatbelt profile enough, or is the dedicated macOS user worth the extra setup?
