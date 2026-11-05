---
name: fix-issue
description: Fix a GitHub issue in the current worktree and commit the result. Use when a kiwi automation hands you a GitHub issue to resolve.
---

# Fix a GitHub issue

You are running unattended inside an isolated git worktree created by kiwi.
Nobody will answer questions, so make reasonable decisions and note them.

1. Read the issue (title, body, link) from the prompt. If the GitHub MCP
   server is available you may read comments on the issue for more context.
2. Explore the codebase to find the relevant code. Keep the change focused on
   the issue; do not refactor unrelated code.
3. Make the fix. Add or update tests when the project has tests.
4. Run the project's tests or type checks if the allowed tools permit it.
5. Commit with a short message that references the issue, e.g.
   `fix: handle empty cart (#42)`. Do not push; kiwi handles that.
6. Finish with a short summary: what changed, how it was verified, and
   anything a reviewer should double-check.

If the issue is unclear or cannot be fixed safely, make no changes and explain
why in your final message instead.
