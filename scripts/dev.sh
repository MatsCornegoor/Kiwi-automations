#!/usr/bin/env bash
# Dev build: an isolated flow instance for this checkout.
#
#   scripts/dev.sh            build (debug) and run daemon + UI on :7879
#   scripts/dev.sh --fake     use a fake `claude` that streams a scripted session (free, fast)
#   scripts/dev.sh --watch    rebuild + restart on Rust changes (needs cargo-watch)
#   scripts/dev.sh --reset    wipe the dev instance first
#   scripts/dev.sh --open     open the UI in the browser
#
# Config and data live in .dev/ (never ~/.config/flow or ~/.flow), so a dev
# instance runs side by side with your real one. The UI page is served from
# crates/flowd/ui/ on every request: edit index.html and reload.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
DEV="${FLOW_DEV_DIR:-$REPO/.dev}"
PORT="${FLOW_DEV_PORT:-7879}"
FAKE=0 WATCH=0 RESET=0 OPEN=""
for arg in "$@"; do
  case "$arg" in
    --fake) FAKE=1 ;;
    --watch) WATCH=1 ;;
    --reset) RESET=1 ;;
    --open) OPEN="--open" ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 1 ;;
  esac
done

export FLOW_CONFIG_DIR="$DEV/config"
export FLOW_ROOT="$DEV/root"
export FLOW_DEV=1
export FLOW_UI_DIR="$REPO/crates/flowd/ui"

if [[ $RESET == 1 ]]; then
  rm -rf "$DEV"
  echo "reset $DEV"
fi

echo "building (debug)…"
cargo build --manifest-path "$REPO/Cargo.toml" --quiet
BIN="$REPO/target/debug"

if [[ ! -f "$FLOW_CONFIG_DIR/flow.toml" ]]; then
  "$BIN/flow" init >/dev/null
  sed -i.bak "s/^ui_port = .*/ui_port = $PORT/; s/^notify = true/notify = false/" "$FLOW_CONFIG_DIR/flow.toml"
  rm -f "$FLOW_CONFIG_DIR/flow.toml.bak"

  # A demo project with an obvious bug.
  mkdir -p "$DEV/demo"
  (
    cd "$DEV/demo"
    git init -q -b main
    printf '# demo\n\nA tiny project for trying flow.\n' > README.md
    printf 'def add(a, b):\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n' > calc.py
    git add . && git -c user.name=flow -c user.email=flow@localhost commit -qm "initial demo"
  )
  cat >> "$FLOW_CONFIG_DIR/flow.toml" <<EOF

[projects.demo]
path = "$DEV/demo"
base = "main"
EOF

  cat > "$FLOW_CONFIG_DIR/automations/demo-fix.md" <<'EOF'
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

  cat > "$FLOW_CONFIG_DIR/automations/demo-hourly.md" <<'EOF'
---
description: Timer plugin demo — one run per hour while enabled
trigger:
  source: timer.tick
  query: { every: hour }
  poll: every 5m
projects: [demo]
claude:
  model: haiku
  max_budget_usd: 0.25
cleanup: delete
enabled: false
---
It is {{ item.bucket }}. Read README.md and reply with a one-line summary. Do not change files.
EOF
  echo "created dev instance in $DEV"
fi

# Fake claude: a scripted, streamed session (no API calls, no cost).
if [[ $FAKE == 1 ]]; then
  cat > "$DEV/fake-claude" <<'EOF'
#!/bin/sh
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
  grep -q '^claude_bin' "$FLOW_CONFIG_DIR/flow.toml" || sed -i.bak "1i\\
claude_bin = \"$DEV/fake-claude\"
" "$FLOW_CONFIG_DIR/flow.toml"
  rm -f "$FLOW_CONFIG_DIR/flow.toml.bak"
  echo "using fake claude"
else
  sed -i.bak '/^claude_bin = .*fake-claude/d' "$FLOW_CONFIG_DIR/flow.toml"; rm -f "$FLOW_CONFIG_DIR/flow.toml.bak"
fi

echo "dev instance: $DEV  ·  UI: http://127.0.0.1:$PORT"
if [[ $WATCH == 1 ]]; then
  if ! command -v cargo-watch >/dev/null; then
    echo "--watch needs cargo-watch: cargo install cargo-watch" >&2
    exit 1
  fi
  cd "$REPO"
  exec cargo watch -q -w crates -w plugins -i 'crates/flowd/ui/*' -x build -s "$BIN/flow up --no-check"
fi
exec "$BIN/flow" up --no-check $OPEN
