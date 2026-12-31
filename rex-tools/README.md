# Rex integration migration

Scope is the dotfiles clients. Rex itself and RexDrop are separate.

## Order of work

1. Freeze observable behavior. Run the baseline suites below and replay a private copy of the current registry. Never publish a fixture derived from a real session.
2. Move project decisions and view models into a Rust core. Keep the registry lock, stable IDs, unknown JSON fields, atomic writes and side effects in one owner per operation. Compare outcomes before enabling each path.
3. Move writer validation, receipt checks and public handoff filtering. Fail closed on ambiguous evidence. Never retry paste, Enter, merge or cleanup after a backend failure.
4. Move remaining command orchestration and terminal rendering by surface. Retain Rex event callbacks and shell environment changes at their native boundaries. Test promotion, import, detach, cleanup, independent review and recovery on disposable checkouts before retiring the old implementation.

Review each stage separately against main. Until cutover, use the existing implementation by default. Roll back by disabling the new backend and reopening clients. Do not restore an old registry over newer work.

## Entry points and contracts

| Caller | Implementation under .config/rex unless qualified | Behavior to preserve |
| --- | --- | --- |
| init.lua, .shell/aliases.bash rexwt | .shell/functions.bash gwt, _rexwt_start, _rexwt_key, _rexwt_finish, scripts/cleanwt, clean-worktrees, rex-worktree-install | shell cwd, hooks, standalone fallback, linked checkout and branch protection |
| scripts/rex-project, prefix N/O/X | project_cli.py, projects.py, project_board.py, project_close.py, project-cleanup.lua | plans vs launches, claims, Overview selection, ownership, cleanup checks |
| Overview and review-request | project_lead.py, handoff.py | public messages only, confirmed single-use merge permission bound to original lead, base and head |
| prefix h/a/Tab/d, picker and PR actions | home.py, attention.py, attention.lua, review.py | standalone and project navigation, groups, pins, diff, cached and stale PRs, verified follow-ups |
| Library/LaunchAgents/local.rex-session-index.plist | session-index.lua, codex-status.lua, status-icons.txt | event ordering, numbered slots, manual names, unread state and badges |
| .codex/hooks.json | session-start.sh, projects.py --notice/--joined/--guard-rename, attention.py --post-tool | shared naming, role notices and PR capture |
| scripts/rex-agent and interactive senders | agents.py, review.py, delivery.py | local CLI ancestry, foreground and prompt verification, pane locks, durable delivery phases, seven-day expiry |

Keep ~/.local/state/{rex-projects,rex-attention,rex-inbox} compatible with older clients.
The control reference is cheat/cheatsheets/personal/rex.

## Regression gates

From the checkout root run

```sh
for suite in projects attention home review agents; do python3 -B tests/rex-$suite.py || exit 1; done
luajit tests/rex-status.lua
python3 -B tests/rex-replay.py ~/.local/state/rex-projects/index.json
```

Replay reads only the supplied file, overrides HOME before importing clients and reports counts only.
