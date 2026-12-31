# Rex integration migration plan

Scope covers the dotfiles clients and their persisted data. Rex and the
separately installed RexDrop app stay outside this migration.

## Order and acceptance criteria

1. Pin the pre-migration behavior. Run `python3 -B tests/rex_reference.py`
   to extract the Git tree at the pinned `BASELINE`, create a temporary home and run its
   five Python suites and two Lua suites. The test command requires that
   commit locally. Keep real session data out of Git.
2. Exercise the Rust registry and worktree helpers against that contract.
   Mix both writers in a temporary registry. Check interprocess locking,
   atomic replacement, duplicate and missing tasks, claims, stable IDs,
   unread decisions and unknown fields. Try a malformed registry.
3. Verify routing and delivery using fake panes, process trees, writer locks,
   rollout files and terminal captures. Reject ambiguous ownership, stale
   targets, pending prompts and unverified drafts. Persist every delivery
   phase before the corresponding action. Check receipts without resending.
4. Exercise Home, dashboard, tag filters and PR interaction through a PTY.
   Keep the index in Rex. Check manual labels, group order, per-device
   navigation, hidden alerts, shared PR ownership, stale snapshots and
   failed GraphQL lookups. Check first paint while the network stalls.
5. Exercise project membership, launches, Overview, review, cleanup and
   recovery with disposable repositories. Reject stale panes and changed
   claims. Test a missing test plan, missing command evidence, cancellation,
   changed head, base or lead and a repeated merge attempt. Run the old
   and new readers on identical private copies of real project state.
6. Switch launchers only after those checks. Compare the actual close
   binding against the old one, including time to the first useful choice.
   Measure clean and incremental builds, development launches, updates and
   rollback. Verify a new Stow install with an empty home.

Review changes in dependency order. Keep the production launchers on the
existing implementation until the final change. The separate tool installer
can be reviewed and installed independently.

## Entry point inventory

Paths below are relative to `.config/rex` unless qualified. The right column
describes the destination in the `rex-tools` executable or the host adapter.

| Caller or previous source | Destination and boundary |
| --- | --- |
| `init.lua`, `.shell/aliases.bash`, `.shell/functions.bash`, `scripts/rex-worktree-install` | Lua owns keybindings and window creation. Shell owns `gwt`, `_rexwt_start`, `_rexwt_key`, `_rexwt_finish`, prompts, working directory and Codex startup. Rust supplies `slug`, `arrange` and `project _close`. The standalone Bash distribution keeps its self-contained path. |
| `scripts/cleanwt`, `scripts/clean-worktrees`, `scripts/git-cow-worktree.rs` | Keep generic worktree commands and lifecycle hooks. Rex has a separate guarded finish operation that preserves local branches. |
| `scripts/rex-project`, `projects.py`, `project_cli.py` | `project` handles promotion, plans, task launches, dependencies, claims, updates, membership, lead changes, restore and handoffs. |
| `project_board.py`, `project_close.py`, `project-cleanup.lua` | `project board` and `project _close` render Overview and close confirmation. Revalidate before `_finish`. Lua verifies live Rex references. |
| `project_lead.py`, `project_reviews.py`, `reviewer_chat.py`, `handoff.py` | `notify` and `supervisor`, role checks, public-only handoffs, independent review, exact revision chat, single-use authorizations and evidence. |
| `home.py`, `attention.py`, `review.py` | `home`, `home --attention`, `attention` and `review` handle repositories, tags, search, cached PRs, GitHub, previews, follow-ups and diffs. |
| `scripts/rex-agent`, `agents.py`, `delivery.py` and composer checks from `review.py` | `agent` resolves live CLI writers, verifies the foreground and visible prompt, submits once and records receipt evidence. The independent RexDrop installer keeps its Python import surface. |
| `.codex/hooks.json`, `session-start.sh`, `projects.py` flags, `attention.py --post-tool` | `hook` and `attention --post-tool` handle session startup, role notices, rename protection and PR tracking. Keep locally added hooks when upgrading. |
| `Library/LaunchAgents/local.rex-session-index.plist`, `session-index.lua`, `codex-status.lua`, `attention.lua`, `status-icons.txt` | Keep events, status collection, history, unread markers, numbering, sidebar and tab badges in native Lua. Share the glyph policy with Rust. |

## Safety and reversibility

Keep `~/.local/state/rex-projects`, `rex-attention` and `rex-inbox` in
place. Project and task IDs, routes, tags, review jobs, merge grants and
delivery receipts must remain readable in both directions. Keep the same
locks and file names. Never import a test copy back into the active state.

Use the existing executables until the launcher switch. Record the prior
checkout revision before activation. For a binary-only upgrade, retain a
previous executable for rollback. For the first switch, roll back the
checkout and adapters together. Wait for workers to finish before either
switch. Never replay an uncertain delivery, approval, merge or cleanup.
In a shared Rex project the lead owns activation.

## Checking the migration

Run `tests/rex-suite --parity` from the root with Git history and tmux
available. For personal state, also run
`python3 -B tests/rex-parity.py "$HOME/.local/state"`. The latter reads
existing files and exercises both versions in a disposable copy. It never
uses those files as input to a live screen.

### Python accounting

`tests/rex-inventory.py` compares the pinned tree and the current tracked
files, checks extensionless Python shebangs, scans the Rex callers for
Python references, and evaluates both Lua configurations with fake action
and binding registries. Every Python file in the original Rex config falls
into one of three groups.

- Removed after the port — `delivery.py`, `handoff.py`, `project_board.py`,
  `project_cli.py`, `project_close.py`, `reviewer_chat.py`.
- Old command paths kept for callers during upgrades — `attention.py`,
  `home.py`, `projects.py`, `project_lead.py`, `project_reviews.py`,
  `review.py`. When executed, each delegates once to the native launcher.
  The adapter suite checks the arguments. Old callers explicitly invoking
  Python still need an interpreter.
- Separate RexDrop distribution — `rexdrop.py` and `agents.py`. Its import
  API also uses the import branch of `review.py`. Run
  `python3 -B tests/rexdrop.py` to check this boundary.

The two Python shebangs in `scripts/rex-project` and `scripts/rex-agent`
became links to the shell launcher. The unrelated `scripts/stow-unfold`
is still Python. The built-in dotfiles PR review plan deliberately runs
`python3 -B tests/rex-projects.py` in the reviewed checkout. This keeps the
existing authorization and evidence contract for automated reviews.

### Behavioral evidence

`tests/rex_reference.py` runs the original test suites against the archived
tree. `tests/rex-contracts.py` runs shared command and PTY assertions against
that same tree. The ordinary native suite runs all of those assertions
against the Rust binary. Test doubles replace external actions, including
Rex client navigation, Codex input, GitHub review and merge. Local Git
operations use throwaway repositories.

| Surface | Checks and boundaries |
| --- | --- |
| Standalone sessions and launchers | `rex-standalone.py` compares the pinned Bash, native and portable launch sequences. `rex-adapters.py` checks Stow, pre-Stow rename protection, hook arguments, upgrades and rollback. |
| Project membership and lifecycle | `rex-native-project.py` covers `init`, `overview`, `rename`, `restore`, `bring`, `detach`, `new`, `lead`, `plan`, `revise`, `launch`, `prompt`, `edit`, `handoff`, `agent`, `tasks` and manual titles. |
| Registry and claims | `rex-registry.py` and project tests cover `projects`, `status`, `show`, `brief`, `update`, `decide`, `ready`, `claim`, `release`, `complete`, mixed writers and damaged input. |
| Finish and cleanup | `rex-native-close.py` covers `_close` and its `_finish` worker, claims, busy panes, changed branches, detached heads, other users, ignored files, cancellation and failed closes. |
| Overview and reviews | `rex-native-board.py`, `rex-native-reviews.py` and `rex-native-chat.py` cover `board`, `reviews`, `cancel-review`, the supervisor, verified chat routing, stale revisions, execution evidence and single-use merge requests. |
| Home, dashboard, changes and PRs | `rex-home.py`, `rex-review.py` and `rex-attention.py` check filtering, tags, previews, jumps, repository operations, follow-ups, diff selection, cached opening, tracking, batching, alerts and retries. |
| Delivery and hooks | `rex-agents.py` checks `list`, `inspect`, `send`, `status`, identity, prompt guards, uncertainty and receipt verification. `rex-native-hooks.py` exercises role notification, session start, shared sessions and rename authorization. |
| Rex callbacks | `rex-status.lua` and `rex-navigation.lua` exercise index events, seen markers, badges, ownership and per-client action routing against simulated Rex APIs. |

The explicitly listed native-only assertions in `rex-contracts.py` include
Rust-specific safeguards and checks of raw terminal output. Curses often
repaints only part of a word. `tests/rex-frames.py` instead compares the
complete text grids after input and resize on a private tmux socket. It
covers Home, the dashboard, filtering, follow-ups, presets, Overview,
tags, details, PR history, the merge prompt, close and outstanding claims.
It requires matching stable frames and a screen-specific marker.
It does not compare font rendering, every style attribute or real external
programs. The known Rust-specific differences include a success notice for
reviewer chat, stricter review checkout isolation, and treating an ambiguous
Escape-prefixed confirmation as cancellation.
