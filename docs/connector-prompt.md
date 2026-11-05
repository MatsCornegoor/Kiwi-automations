You are building a **connector** for *kiwi*, a local tool that runs Claude Code sessions automatically. A connector is a small program that fetches work items from a service and can write results back to it.

## What I want

- **Service:** <SERVICE, e.g. Linear, Jira, Notion, a REST API, a local folder>
- **Items to fetch:** <WHAT, e.g. "issues in team ENG with label `claude`">
- **Actions after a run:** <ACTIONS, e.g. "comment on the issue", "move it to In Review">
- **Language:** <shell | Python | Node | Rust — pick the simplest that works if unsure>

## How a connector works

A connector is a folder:

```
<id>/
  connector.toml        manifest (required)
  bin/<executable>      the program (any language; must be executable)
  skills/<name>/SKILL.md   optional Claude skills for runs that use this connector
  mcp.json              optional MCP servers Claude can use during runs
```

### The protocol

kiwi starts the executable once per call. It writes **one JSON line** to stdin. The program must print **one JSON line** to stdout and exit. Logs go to stderr, never stdout. Calls are killed after `timeout` seconds (default 60).

```json
→ {"op":"ping"}
← {"ok":true,"protocol":1}

→ {"op":"fetch","source":"issues","query":{...from the automation...},"config":{...settings...}}
← {"ok":true,"items":[{"id":"linear:ENG-12","rev":"2026-11-04T10:00:00Z","fields":{"title":"…","body":"…","url":"https://…"}}]}

→ {"op":"act","action":"comment","item":{"id":"…","rev":"…","fields":{…}},
   "run":{"id":"…","automation":"…","project":"…","branch":"kiwi/…","base":"main","status":"succeeded","changed":true,"pushed":false,"repo":"owner/name","result":"Claude's final message"},
   "args":{...from the automation, already templated...},"config":{...settings...}}
← {"ok":true,"result":{...anything...}}

On failure: {"ok":false,"error":"human readable message"}
```

Rules for items:
- `id` must be **stable and unique** within the connector. Prefix it with the connector id, e.g. `linear:ENG-12`. kiwi uses it to run each item only once.
- `rev` must change when the item changes meaningfully, e.g. an `updated_at` timestamp. Automations with `retrigger: on-change` run again when `rev` changes.
- Put everything a prompt might need in `fields`. Use `title`, `body` and `url` where they apply, because templates reference them as `{{ item.title }}`. Include whatever an action needs to find the item again, such as `task_id` or `repo` plus `number`.
- Return at most `query.limit` items (default 50). Paginate if needed.

### The manifest: `connector.toml`

```toml
id = "<id>"                       # lowercase, letters/digits/-/_
version = "0.1.0"
description = "<one line>"
sdk = "1"
command = "bin/<executable>"      # relative to the folder
timeout = 60

[provides]
sources = ["issues"]              # names used as <id>.<source> in automations
actions = ["comment"]             # names used as <id>.<action> in on_success/on_failure
skills = []                       # folder names under skills/
mcp = false                       # true if mcp.json is included

# Each setting becomes a field in the app's connector settings form and is
# passed to every call as `config.<key>`. Secrets are stored in the macOS
# keychain by the app; the program receives the resolved value.
[[settings]]
key = "token"
label = "API token"
kind = "secret"                   # text | secret | url | number | bool
required = true
help = "Where to create it."

[network]
# Domains Claude may reach during runs that `use` this connector (sandbox allowlist).
allowed_domains = ["api.example.com"]
```

`mcp.json` may use `{{ config.<key> }}` placeholders, for example a bearer token. They are filled in from the settings for each run.

## What to deliver

1. The complete connector folder in `./<id>/`, with `connector.toml`, the executable (`chmod +x`), and a README listing the sources, their query keys, the actions and their args.
2. Robust error handling. A missing token or an HTTP error must return `{"ok":false,"error":…}` with a helpful message, never a crash or a stack trace on stdout.
3. A ping that works without any config.
4. An example automation `example.md` that uses the connector:

```markdown
---
description: <what it does>
trigger:
  source: <id>.<source>
  query: { ... }
  poll: every 15m
projects: [<project>]
uses: [<id>]
on_success:
  - <id>.<action>: "Done: {{ run.result }}"
enabled: false
---
<prompt using {{ item.title }}, {{ item.body }}, {{ item.url }}>
```

## How to test it

```sh
echo '{"op":"ping"}' | ./<id>/bin/<executable>
kiwi connector add ./<id>
kiwi connector test <id> <source> --query '{"limit":3}'
kiwi connector act <id> <action> --item '{...fields...}' --args '{...}'
```

Then open the Kiwi app → Connectors → <id> to fill in the settings, and add the example automation.
