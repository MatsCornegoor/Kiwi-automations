# Building a kiwi connector

You are building a **connector** for *kiwi*, a local tool that runs Claude Code sessions automatically. A connector is a small program that fetches work items from a service and can write results back to it. You build, install and test it with kiwi's MCP tools. Everything happens in kiwi's connectors folder, so there is no separate install step.

## Workflow

1. **Ask what's missing.** You need the service, the items to fetch (e.g. "Linear issues in team ENG with label `claude`"), and the actions after a run (e.g. "comment on the issue", "move it to In Review"). Pick the simplest language that works: shell with `curl` and `jq`, Python 3 or Node. Use Rust only when asked; Rust connectors need a `Cargo.toml` and are built with `cargo build --release`.
2. **Create it** with `connector_create`, passing the id and every file (`connector.toml`, the executable, a `README.md`, and optionally skills and `mcp.json`). kiwi validates the manifest, makes the `command` executable, builds Rust connectors and pings the connector.
3. **Configure it** with `connector_configure` for each setting. Ask the user for secrets; never invent them. On macOS, secrets go to the Keychain.
4. **Test it** with `connector_test` (fetch), `connector_act` (each action, against a harmless item when possible) and `connector_choices` (each field with choices, passing `context` for source and action fields). Fix problems with `connector_update` and test again until they all work.
5. **Offer an automation.** Write one with `automation_write` (see `automation_guide`). Create it with `enabled: false`, show the user `automation_dry_run`, and only enable it when they say so.

Use `connector_get` and `connector_read_file` to look at existing connectors. The built-in `github` and `todoist` connectors are good references, and `connector_fork` copies one under a new id.

## Folder layout

```
<id>/
  connector.toml           manifest (required)
  bin/<executable>         the program (any language; made executable by kiwi)
  README.md                sources and their query keys, actions and their args
  skills/<name>/SKILL.md   optional Claude skills for runs that use this connector
  mcp.json                 optional MCP servers Claude can use during runs
```

## The protocol

kiwi starts the executable once per call, with the connector folder as the working directory. It writes **one JSON line** to stdin. The program must print **one JSON line** to stdout and exit. Logs go to stderr, never stdout. Calls are killed after `timeout` seconds (default 60).

```json
→ {"op":"ping"}
← {"ok":true,"protocol":1}

→ {"op":"fetch","source":"issues","query":{...from the automation...},"config":{...settings...},"cursor":"…optional…"}
← {"ok":true,"items":[{"id":"linear:ENG-12","rev":"2026-11-04T10:00:00Z","fields":{"title":"…","body":"…","url":"https://…"}}],"cursor":"…optional…"}

→ {"op":"act","action":"comment","item":{"id":"…","rev":"…","fields":{…}},
   "run":{"id":"…","automation":"…","project":"…","branch":"kiwi/…","base":"main","status":"succeeded","changed":true,"pushed":false,"repo":"owner/name","result":"Claude's final message"},
   "args":{...from the automation, already templated...},"config":{...settings...}}
← {"ok":true,"result":{...anything...}}

→ {"op":"choices","field":"project_id","config":{...settings...}}
← {"ok":true,"choices":[{"value":"6cqCW2H23RGPCVFP","label":"The Youth - APP"}]}
→ {"op":"choices","field":"section_id","context":"source.tasks","values":{"project_id":"…"},"config":{...}}

→ {"op":"enrich","source":"issues","item":{...one fetched item...},"config":{...}}
← {"ok":true,"item":{"id":"…","rev":"…","fields":{"comments_text":"…"}}}

On failure: {"ok":false,"error":"human readable message"}
```

Everything beyond `ping`, `fetch` and `act` is optional:

- **`cursor`:** return one from `fetch` to make polls incremental. Kiwi stores it and sends it back on the next scheduled poll of the same source and query. With a cursor, return only items that changed since then (e.g. `updated_since`, a sync token, the newest `updated_at`). Without one, return everything. Manual runs, tests and the first poll never send a cursor. Returning an item twice is fine; Kiwi deduplicates.
- **`enrich`:** set `enrich = true` on a source to have Kiwi call it for each item that is about to run, never for the rest. Return the item with extra fields (comment threads, full descriptions, attachments) so `fetch` stays cheap. Kiwi keeps the item's `id` and `rev` and merges your fields on top.
- **`choices`:** It lists the possible values of an item field, so people can map items to projects by name in the app (for example Todoist projects, Linear teams or Jira boards). Answer it for every field declared with `choices = true`: an `[[item_fields]]` entry (no `context`) or a source/action field (`context` is `source.<name>` or `action.<name>`, and `values` holds the other fields already filled in, for `depends_on`). Return an error for anything else. Labels should be unique: add the parent ("Clients / HKU") or part of the id when names repeat.

What actions get in `run`: the status, branch, PR link and Claude's final message, plus `commits` (`[{sha, subject}]`), `changed_files`, `diff_stat` and `diff` (cut at 200 KB) for everything the branch changes. Return useful data from an action (for example `{"url": …}`): later actions and the prompt can use it as `{{ actions.<id>.<action>.url }}`.

Rules for items:
- `id` must be **stable and unique** within the connector. Prefix it with the connector id, e.g. `linear:ENG-12`. kiwi uses it to run each item only once.
- `rev` must change when the item changes meaningfully, e.g. an `updated_at` timestamp. Automations with `retrigger: on-change` run again when `rev` changes.
- Put everything a prompt might need in `fields`. Use `title`, `body` and `url` where they apply, because templates reference them as `{{ item.title }}`. Include whatever an action needs to find the item again, such as `task_id` or `repo` plus `number`.
- Return at most `query.limit` items (default 50). Paginate if needed.
- Declare every query key and action arg under `[sources.<name>]` / `[actions.<name>]`, with labels, kinds, defaults and help text, so people get a proper form instead of guessing keys.
- Support `cursor` when the service can list changes since a point in time, and `enrich` when per-item details are expensive.
- If items belong to something that decides which repo they're for (a team, a board, a project), put its id in a field and declare it under `[[item_fields]]` with `choices = true`, so automations can map it to projects.

Requirements:
- A missing token or an HTTP error must return `{"ok":false,"error":…}` with a helpful message. Never crash, and never print a stack trace on stdout.
- `ping` must work without any config.

## The manifest: `connector.toml`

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
# keychain; the program receives the resolved value.
[[settings]]
key = "token"
label = "API token"
kind = "secret"                   # text | secret | url | number | bool
required = true
help = "Where to create it."

# Describe each source's query and each action's args. The app turns them
# into forms (dropdowns, toggles, lists) and automations are checked against
# them when saved. Undeclared keys are still passed through.
[sources.issues]
label = "Issues"
enrich = true                     # kiwi calls `enrich` for items about to run
[[sources.issues.fields]]
key = "team_id"
label = "Team"
kind = "select"                   # text | textarea | number | bool | select | multi
choices = true                    # options from `choices` (context "source.issues")
required = true
primary = true                    # shown in the app's automation editor; keep it to the
                                  # 2-3 fields people change, the rest are set via the MCP
[[sources.issues.fields]]
key = "state"
label = "State"
kind = "select"
default = "open"
options = [{ value = "open", label = "Open" }, { value = "done", label = "Done" }]
[[sources.issues.fields]]
key = "limit"
kind = "number"
default = 50

[actions.comment]
label = "Comment"
text_arg = "body"                 # `<id>.comment: "text"` means { body: "text" }
[[actions.comment.fields]]
key = "body"
label = "Comment"
kind = "textarea"
required = true

# Item fields automations can map to projects (route: { field, map }).
# With choices = true the program answers `choices` for the field.
[[item_fields]]
key = "team_id"
label = "Linear team"
choices = true

# Ready-made actions the app offers as switches in an automation that uses this
# connector as its trigger. when: start | success | failure.
[[presets]]
label = "Comment the pull request link"
when = "success"
action = "comment"
args = { body = "Opened a pull request: {{ run.pr_url }}" }

[network]
# Domains Claude may reach during runs that `use` this connector (sandbox allowlist).
allowed_domains = ["api.example.com"]
```

`mcp.json` may use `{{ config.<key> }}` placeholders, for example a bearer token. They are filled in from the settings for each run.

## Example automation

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
