#!/usr/bin/env bash
# Dev build: the Kiwi app (debug) on an isolated instance for this checkout.
#
#   scripts/dev.sh            build and open the app on the dev instance
#   scripts/dev.sh --fake     use a fake `claude` that streams a scripted session (free, fast)
#   scripts/dev.sh --signed-out   --fake, with an expired Claude sign-in (signing in is faked too)
#   scripts/dev.sh --expiring     --fake, with a sign-in that ends in two days
#   scripts/dev.sh --watch    rebuild + relaunch on Rust changes (needs cargo-watch)
#   scripts/dev.sh --headless run the engine without the app (`kiwi up`)
#   scripts/dev.sh --reset    wipe the dev instance first
#
# Config and data live in .dev/ (never ~/.config/kiwi or ~/.kiwi), so a dev
# instance runs side by side with your real Kiwi app.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
DEV="${KIWI_DEV_DIR:-$REPO/.dev}"
SIGN_IN= FAKE=0 WATCH=0 RESET=0 HEADLESS=0
for arg in "$@"; do
  case "$arg" in
    --fake) FAKE=1 ;;
    --signed-out) FAKE=1 SIGN_IN=out ;;
    --expiring) FAKE=1 SIGN_IN=expiring ;;
    --watch) WATCH=1 ;;
    --reset) RESET=1 ;;
    --headless) HEADLESS=1 ;;
    -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 1 ;;
  esac
done

export KIWI_CONFIG_DIR="$DEV/config"
export KIWI_ROOT="$DEV/root"
export KIWI_DEV=1

if [[ $RESET == 1 ]]; then
  rm -rf "$DEV"
  echo "reset $DEV"
fi

echo "building (debug)…"
cargo build --manifest-path "$REPO/Cargo.toml" --quiet
BIN="$REPO/target/debug"

if [[ ! -f "$KIWI_CONFIG_DIR/kiwi.toml" ]]; then
  "$BIN/kiwi" init >/dev/null
  sed -i.bak "s/^notify = true/notify = false/" "$KIWI_CONFIG_DIR/kiwi.toml"
  rm -f "$KIWI_CONFIG_DIR/kiwi.toml.bak"

  # A demo project with an obvious bug.
  mkdir -p "$DEV/demo"
  (
    cd "$DEV/demo"
    git init -q -b main
    printf '# demo\n\nA tiny project for trying kiwi.\n' > README.md
    printf 'def add(a, b):\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n' > calc.py
    git add . && git -c user.name=kiwi -c user.email=kiwi@localhost commit -qm "initial demo"
  )
  cat >> "$KIWI_CONFIG_DIR/kiwi.toml" <<EOF

[projects.demo]
path = "$DEV/demo"
base = "main"
EOF

  cat > "$KIWI_CONFIG_DIR/automations/demo-fix.md" <<'EOF'
---
description: Fix the bug in calc.py (try "Run now")
projects: [demo]
claude:
  model: haiku
  max_budget_usd: 0.5
  timeout: 10m
cleanup: keep
enabled: false
---
The add() function in calc.py is wrong. Fix it, then commit with the message "fix add".
EOF

  cat > "$KIWI_CONFIG_DIR/automations/demo-hourly.md" <<'EOF'
---
description: Built-in timer demo — runs every hour while enabled
trigger:
  schedule: hourly
missed_run_grace: 30m
projects: [demo]
claude:
  model: haiku
  max_budget_usd: 0.25
cleanup: delete
enabled: false
---
It is {{ now }}. Read README.md and reply with a one-line summary. Do not change files.
EOF
  echo "created dev instance in $DEV"
fi

# Keep the dev instance's built-in connectors in step with this checkout
# (kiwi.toml and automations are left alone).
"$BIN/kiwi" init --force >/dev/null

# Example automations that use the connectors' action presets. Written when
# missing, so existing dev instances get them too; all disabled.
example() {
  local f="$KIWI_CONFIG_DIR/automations/$1.md"
  if [[ -f "$f" ]]; then cat >/dev/null; else cat > "$f"; echo "added example $1"; fi
}

example example-issue-to-pr <<'EOF'
---
description: Example — fix GitHub issues labelled kiwi and open a draft pull request
trigger:
  source: github.issues
  query:
    labels: [kiwi]
    limit: 10
  poll: every 15m
  backfill: false
projects: [demo]
claude:
  model: haiku
  max_budget_usd: 1.0
pull_request:
  draft: true
no_changes: fail
on_start:
- github.label:
    labels: [in-progress]
on_success:
- github.comment:
    body: 'Kiwi opened a pull request: {{ run.pr_url }}'
- github.label:
    remove: [in-progress]
on_failure:
- github.comment:
    body: 'Kiwi couldn''t finish this: {{ run.result or run.status }}'
- github.label:
    labels: [needs-human]
cleanup: keep-if-changed
enabled: false
---
Fix this GitHub issue and commit the result. A pull request is opened from your commits.

**Issue:** {{ item.title }} ({{ item.url }})

{{ item.body }}
EOF

example example-todoist-to-pr <<'EOF'
---
description: Example — turn Todoist tasks labelled kiwi into a draft pull request
trigger:
  source: todoist.tasks
  query:
    label: kiwi
    limit: 10
  poll: every 30m
  backfill: false
projects: [demo]
claude:
  model: haiku
  max_budget_usd: 1.0
pull_request:
  draft: true
no_changes: fail
on_start:
- todoist.label:
    add: [in-progress]
on_success:
- todoist.comment:
    content: 'Kiwi opened a pull request: {{ run.pr_url }}'
- todoist.close: {}
on_failure:
- todoist.comment:
    content: 'Kiwi couldn''t finish this: {{ run.result or run.status }}'
- todoist.label:
    add: [needs-human]
cleanup: keep-if-changed
enabled: false
---
Do this Todoist task in this repository and commit the result.

**Task:** {{ item.title }}

{{ item.body }}
EOF

example example-pr-review <<'EOF'
---
description: Example — Claude reviews new pull requests and posts the review itself (GitHub tools on)
trigger:
  source: github.prs
  query:
    extra: draft:false
    limit: 10
  poll: every 15m
  backfill: false
retrigger: on-change
projects: [demo]
uses:
- github
claude:
  model: haiku
  max_budget_usd: 1.0
  allowed_tools: [Read, Glob, Grep, "Bash(git diff:*)", "Bash(git log:*)", "Bash(git checkout:*)"]
no_changes: succeed
on_failure:
- github.comment:
    body: 'Kiwi couldn''t finish this: {{ run.result or run.status }}'
cleanup: delete
enabled: false
---
Review pull request #{{ item.number }} in `{{ item.repo }}`: {{ item.title }}.

Switch to the branch with `git checkout --detach origin/{{ item.head }}` and read the diff against `origin/{{ item.base }}`.

When you are done, post your review as **one** comment on the PR with the GitHub tool `add_issue_comment`. Post nothing else on GitHub.
EOF

# Fake claude: a scripted, streamed session (no API calls, no cost).
if [[ $FAKE == 1 ]]; then
  cat > "$DEV/fake-claude" <<'EOF'
#!/bin/sh
# The sign-in: `out`, `expiring`, or nothing for signed in.
state="$(dirname "$0")/fake-sign-in"
if [ "$1 $2" = "auth login" ]; then sleep 4; rm -f "$state"; exit 0; fi
if [ "$1 $2" = "auth status" ]; then
  case "$(cat "$state" 2>/dev/null)" in
    out) echo '{"loggedIn":false,"loginExpiresAt":null}'; exit 1 ;;
    expiring) echo '{"loggedIn":true,"loginExpiresAt":"'"$(date -u -v+50H +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -d '+50 hours' +%Y-%m-%dT%H:%M:%SZ)"'"}' ;;
    *) echo '{"loggedIn":true,"loginExpiresAt":null}' ;;
  esac
  exit 0
fi
if [ "$(cat "$state" 2>/dev/null)" = out ]; then
  echo '{"type":"result","subtype":"success","is_error":true,"total_cost_usd":0,"num_turns":1,"result":"Failed to authenticate: this login reached its time limit and cannot be renewed (fake)."}'
  exit 1
fi
sid=$(uuidgen | tr 'A-Z' 'a-z')
emit() { printf '%s\n' "$1"; sleep "${2:-0.6}"; }
emit '{"type":"system","subtype":"init","session_id":"'"$sid"'","model":"fake-claude","tools":["Read","Edit","Bash"],"mcp_servers":[]}'
emit '{"type":"assistant","message":{"content":[{"type":"text","text":"I will look at the project first."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls","description":"List files"}}]}}'
emit '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"'"$(ls | tr '\n' ' ')"'"}]}}'
emit '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cat ~/.ssh/id_rsa","description":"Probe the sandbox"}}]}}'
emit '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"Permission to use Bash has been denied (fake)."}]}}'
if [ -f calc.py ]; then sed -i.bak 's/a - b/a + b/' calc.py && rm -f calc.py.bak; fi
echo "touched by fake claude at $(date)" > FAKE.md
emit '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"calc.py","old_string":"a - b","new_string":"a + b"}}]}}'
emit '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","content":"File updated."}]}}'
git add -A >/dev/null 2>&1 && git -c user.name=fake -c user.email=fake@localhost commit -qm "fake: fix add" >/dev/null 2>&1
emit '{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed add() and committed the change."}]}}' 0.2
emit '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0,"num_turns":4,"result":"Fixed add() (fake session).","session_id":"'"$sid"'","permission_denials":[{"tool_name":"Bash"}]}' 0
EOF
  chmod +x "$DEV/fake-claude"
  if [[ -n $SIGN_IN ]]; then echo "$SIGN_IN" > "$DEV/fake-sign-in"; else rm -f "$DEV/fake-sign-in"; fi
  grep -q '^claude_bin' "$KIWI_CONFIG_DIR/kiwi.toml" || sed -i.bak "1i\\
claude_bin = \"$DEV/fake-claude\"
" "$KIWI_CONFIG_DIR/kiwi.toml"
  rm -f "$KIWI_CONFIG_DIR/kiwi.toml.bak"
  echo "using fake claude"
else
  sed -i.bak '/^claude_bin = .*fake-claude/d' "$KIWI_CONFIG_DIR/kiwi.toml"; rm -f "$KIWI_CONFIG_DIR/kiwi.toml.bak"
fi

echo "dev instance: $DEV"
if [[ $HEADLESS == 1 ]]; then
  exec "$BIN/kiwi" up --no-check
fi
if [[ $WATCH == 1 ]]; then
  if ! command -v cargo-watch >/dev/null; then
    echo "--watch needs cargo-watch: cargo install cargo-watch" >&2
    exit 1
  fi
  cd "$REPO"
  exec cargo watch -q -w crates -w connectors -x build -s "$BIN/kiwi-app"
fi
exec "$BIN/kiwi-app"
