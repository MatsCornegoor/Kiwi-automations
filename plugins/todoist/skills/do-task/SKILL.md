---
name: do-task
description: Carry out a Todoist task in the current repository. Use when a flow automation hands you a Todoist task.
---

# Do a Todoist task

You are running unattended inside an isolated git worktree created by flow.
The prompt contains the task's title, description and labels.

1. Decide whether the task is something you can do in this repository. If it
   is not (e.g. "call the dentist"), make no changes and say so in one line.
2. Do the smallest change that completes the task. Follow the project's
   conventions and run its tests when the allowed tools permit it.
3. Commit with a short message that mentions the task title. Do not push.
4. Finish with a summary of 3 lines or fewer; flow posts it as a comment on
   the task.
