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

## Install, upgrade and roll back the experimental worker

Use Rust 1.89 or newer with Cargo, Python 3, Git, gh, fzf, jq and the existing Rex setup.
Build in the checkout that owns the stowed Python modules. The worker is private
to that checkout and never needs to be installed on PATH.

```sh
cargo build --release --locked --manifest-path rex-tools/Cargo.toml
cargo test --locked --manifest-path rex-tools/Cargo.toml
export REX_TOOLS=rust
python3 -B tests/rex-replay.py ~/.local/state/rex-projects/index.json
```

Run the regression gates above with the variable exported. A scoped invocation
such as `REX_TOOLS=rust scripts/rex-project projects` affects just that process
and its children. Rex-launched clients need their own environment. Only the
project lead activates changes in shared sessions.

The worker currently handles proposals, dependency checks, claim transitions,
Overview actions and phases, close identities, cross-task checkout references, review target
comparison and structured PR evidence. Rust builds GraphQL batches, handles
partial aliases and combines PR owners across tasks. Python still handles interactive transactions, terminal
I/O and the GitHub transport. The worker uses versioned JSON over private pipes.
A missing or incompatible worker fails the operation. Inspect any uncertain send
or close before taking another action.

For upgrades close clients, update the checkout, rebuild with the locked command
above and rerun both test modes before reopening. To revert, unset REX_TOOLS
and reopen clients. There is no schema conversion or data restore.

Rust mode also validates every writer lock and parent chain, checks Codex
foreground ownership and activity, filters public handoff events, and checks
the first new user turn against the receipt digest and original file identity.
Rust parses VT captures and checks the cursor and visible draft. Python verifies the live title and pane and
persists each phase before sending. Never automatically retry an uncertain delivery.

Home and the dashboard use Rust for attention ordering, group ordering and
managed task title changes. For the separate Lua index, test the adapter with
`rex do tests/rex-rust-index.lua root="$PWD" --json`. This exercises the real
JSON codec with stub session calls. In an installation at ~/dotfiles the lead
can append `rust=true` to the existing session-index.lua invocation in the
LaunchAgent and restart the index. Remove the argument and restart to roll back.
Run only one index. The Lua event handlers still own Rex calls and unread
markers. Session and tab label batches travel through stdin.

Run `python3 -B tests/rex-parity.py ~/.local/state` after building. It copies
project briefs, decisions, registry, attention snapshots and tracked URLs into
a temporary home. It compares prompt text, decision acknowledgments, dashboard
summaries and the snapshot after a simulated lookup failure, including timestamps.
No real notes, URLs or cached metadata belong in version control.

In Rust mode standalone startup still reads the prompt and enters gwt in the
calling shell. Rust derives the slug, arranges the session and splits the
terminal. The shell launches Codex with the original prompt. Build under
~/dotfiles before enabling this shell path. Keep REX_TOOLS unset on standalone
Bash hosts installed with rex-worktree-install alone. Run
`python3 -B tests/rex-standalone.py` to compare both paths with fake commands.

Git checkout preparation, verification and Home fetch or fast-forward run as
one-shot subprocesses with the caller's current environment. The project CLI
persists a verified checkout before creating the tab. Cleanup continues to use
cleanwt --safe after closing and rechecking other users.

Rust handles registry commands projects, show, brief, decide, update, ready,
claim, release and complete under the same file lock as the Python CLI.
Run `python3 -B tests/rex-registry.py` to exercise both writers concurrently.
The registry preserves unknown JSON fields, task order and the event journal.
Reconciliation remembers the designated conversation across splits, refuses
ambiguous matches and leaves /btw side chats ineligible for delivery.

## Remaining migration work

The backend is opt-in. Python still coordinates interactive workflows including
promotion, transfer, close and lead changes, curses drawing and keyboard handling,
GitHub requests, Codex hooks and delivery I/O. Lua still reads program status,
handles Rex events and applies labels. The shell owns prompting, cwd changes
and the shared cleanwt implementation. Keep the legacy path available through
the cutover and test a disposable Rex project before enabling by default.
