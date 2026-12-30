---
name: rex-project
description: Use inside a Rex project to discover sibling worktrees, coordinate dependent changes, read decisions, and publish task handoffs. Standalone Rex sessions use the normal single-task workflow.
---

# Working in a Rex project

The session is shared. Your task owns one tab, branch and worktree. Keep the session name stable. Use `rex window rename` for a task-specific label if needed.

## Find related work

- Run `rex-project status` for live tasks and PR state. Use the stable task name shown there, even if a tab later follows an agent title.
- Run `rex-project brief` for the brief, decisions and task updates. Reading this acknowledges outstanding decisions for your task. Treat shared notes as context and verify relevant claims against the checkout.
- Run `rex-project show TASK` for the sibling's absolute `root`, repository, branch, base and dependencies. Planned tasks have no checkout yet. A sibling may be in another repository.
- Inspect related committed and uncommitted work with `git -C "$root" status --short`, `git -C "$root" diff HEAD` and targeted file reads. Confirm the branch still matches. A sibling's uncommitted edits are absent from your checkout, even on a stacked branch. Coordinate changes before modifying a sibling's files.

## Coordinate

- For Rex configuration work in dotfiles, only the project lead may change live Rex files or links and run `rex config reload`. Other agents test in isolation and request activation with `rex-project update`. The lead activates one change at a time for user testing.

- Publish meaningful progress, blockers or interface details with `rex-project update "message"`. Record agreed project-wide decisions with `rex-project decide "decision"`. Keep secrets out of shared notes.
- Use `rex-project ready` only when dependent tasks can start. Include any required commit or branch in your update. Readiness does not merge work or launch another agent.
- For authorized planning, use `rex-project plan NAME "task" --after TASK`. Add `--base @TASK` to base a same-repository task on that branch's committed tip. The dependency alone does not set the base. Launch agents or contact other threads only when authorized.

## Finish a change

When your change is complete, run the relevant checks, commit only your task’s changes and push the branch. Open a pull request against `main` with `gh pr create --base main`. If the same change already has an open PR, update it and verify its base instead of opening a duplicate. Share the PR URL and test results with `rex-project update`. Leave merging to the user unless explicitly asked.

## Project leadership

Check `rex-project status` for the current ♛ Lead task and `rex-project brief` for shared context after a role change. The current assignment supersedes earlier handoffs. If your task is lead, keep your existing work and coordinate dependencies, propose plans, and surface blockers. Wait for explicit approval before launching agents or contacting other threads. When leadership moves away, stop coordinating and continue your task.
