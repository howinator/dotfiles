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

- Rex records the main conversation automatically. For an authorized handoff, run `rex-project agent TASK` and use the verified thread with the rex-agents skill. Never use a saved address from `show` as proof of liveness. If verification fails, resume the same conversation in its task tab or use Overview B for recovery. Do not silently promote another pane.

- Publish meaningful progress, blockers or interface details with `rex-project update "message"`. Record agreed project-wide decisions with `rex-project decide "decision"`. Keep secrets out of shared notes.
- Use `rex-project ready` only when dependent tasks can start. Include any required commit or branch in your update. Readiness does not merge work or launch another agent.
- Check `rex-project status` for claims before starting overlapping work. When authorized to cover an existing plan in this task, run `rex-project claim PLAN`. Inspect `rex-project show PLAN` for scope and repository. Return a plan to planning with `rex-project release PLAN` when agreed. Detaching releases unfinished claims.
- For authorized planning, use `rex-project plan NAME "task" --after TASK`. Add `--base @TASK` to base a same-repository task on that branch's committed tip. The dependency alone does not set the base. Launch agents or contact other threads only when authorized.

## Overview PR reviews

Run `rex-project review-request ID` first from the lead tab. Stop if rejected. Both **v** and confirmed **M** authorize the independent reviewer to test the selected PR and contact its implementing agents. Send findings and explicitly direct them to fix actionable issues, test, push to the existing PR and report the new head and test results for fresh review. Use the rex-agents skill for verified delivery, including the separate action after a long feedback file.

**v** never merges. **M** authorizes only the confirmed head and base. After any change require fresh review and fresh user confirmation. Merge only with passing tests and checks and no blockers. Recheck the base and use the supplied `--match-head-commit` guard without admin or auto-merge.

## Before reporting completion

1. Run `rex-project status` and check every outstanding claim owned by your task. Inspect `rex-project show PLAN` and compare the scope with delivered work and test results. Never infer completion from PR history.
2. Run `rex-project complete PLAN` for each fulfilled plan. Leave partial or uncertain claims open and explain what remains.
3. Recheck `rex-project status`. Report completed and remaining claims by name in your project update and final response. Say when either list is empty.

## Project leadership

Check `rex-project status` for the current ♛ Lead task and `rex-project brief` for shared context after a role change. The current assignment supersedes earlier handoffs. If your task is lead, keep your existing work and coordinate dependencies, propose plans, and surface blockers. Wait for explicit approval before launching agents or contacting other threads. When leadership moves away, stop coordinating and continue your task.
