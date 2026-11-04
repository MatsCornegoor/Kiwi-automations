---
name: flow-pr
description: Write the pull request title and description for the work in this worktree, for flow to open unattended. Use at the end of a flow run when the prompt asks for a pull request.
---

# flow-pr

You are running unattended inside a flow worktree. Nobody will answer
questions or approve anything. **Do not push and do not run `gh`.** flow
pushes the branch and opens the PR after you finish. Your job is to make
sure the work is committed and to write the PR text.

The prompt tells you the base branch (usually `main`) and, when there is one,
the item this work is for (an issue or task link).

## 1. Make sure the work is committed

- `git status --short`. If anything you changed is uncommitted, commit it
  with a short message that says what changed.
- Never commit `.flow/`. It is already ignored.
- If you made no changes at all, write nothing and say so in your final
  message. flow will not open a PR.

## 2. Run the cheap checks you are allowed to run

Typecheck, lint, unit tests or build, if the project has them and your tool
allowlist permits them. A check you can't run is not a failure, so note it.
If a check fails because of your change, fix it and commit before writing
the PR.

## 3. Gather what changed

```bash
git log --oneline origin/<base>..HEAD
git diff --stat origin/<base>...HEAD
git diff origin/<base>...HEAD
```

Look at the repo's own conventions: commit message style in `git log`, a
`CONTRIBUTING.md` or a `.github/pull_request_template.md`. If there is a PR
template, follow it instead of the format below.

## 4. Write `.flow/pr.md`

Create the folder if needed. The first line is the title as a level-1
heading. Everything after it is the body.

```md
# <short, imperative title in the repo's style>

## Summary
What changed and why, in 1–3 sentences.

## Changes
- …

## How to test
1. …

## Related
- <issue / task link from the prompt>        (omit the section if none)
```

Rules:
- Describe what the diff actually does. Don't invent tests you didn't run.
  Say which checks you ran and which you couldn't run.
- Keep it short. Reviewers skim.
- If the item has a GitHub issue number in the same repo, add `Closes #<n>`
  under Related.
- **No attribution.** No "Generated with Claude Code" line, no AI or Claude
  mentions, no co-author trailers.

## 5. Finish

End with a two-line final message: the PR title, and one line on what you
verified.
