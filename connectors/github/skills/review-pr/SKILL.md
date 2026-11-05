---
name: review-pr
description: Review a GitHub pull request checked out in the current worktree. Use when a kiwi automation hands you a pull request to review.
---

# Review a pull request

You are running unattended inside an isolated git worktree created by kiwi.
The worktree is based on the PR's base branch; the prompt contains the PR's
title, body, link and head branch.

1. Inspect the change: `git log` and `git diff` against the base, or read the
   PR through the GitHub MCP server when it is available.
2. Look for correctness bugs first, then missing tests, then readability.
   Skip style nits a formatter would catch.
3. Do not modify files.
4. Finish with a review in Markdown: a one-line verdict, then findings ordered
   by severity, each with `file:line` and a concrete suggestion.
