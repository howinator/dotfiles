# Rex tools

`rex-tools` is the dotfiles CLI for Rex. It runs `rex-project`, `rex-agent`,
Home, the dashboard, Overview, close review, PR tracking, diffs and Codex
hooks. Rex handles keybindings, status events, navigation callbacks and
the session index in Lua. The shell handles prompts that need shell
editing, directory changes and the portable Bash install.

See [keybindings](../cheat/cheatsheets/personal/rex), the
[build and screen measurements](PERFORMANCE.md) and the
[shared Rust/Go workflow](../tools/README.md).

## Sidebar icons

The session index adds an icon to the tab label for the focused pane.
It uses the foreground `rex-tools` PID and reads its arguments with `ps`
to distinguish 🗂️ Overview, 🏠 Home, 📊 dashboard, 📝 task creation,
🧹 close review, 🔍 changes and 🔀 pull requests. Nested screens share
their parent command’s icon. Switching to a shell removes the prefix.
Rex still controls the native pane icons in Settings.

## Install on a new Mac

Use the [dotfiles setup](../README.md#setup). The order matters because
Stow links the hook and keybinding files immediately. From `~/dotfiles` run

```sh
brew bundle install --file=Brewfile
scripts/dotfiles-tools install
stow .
```

Open a new shell and check the commands before enabling the integration.

```sh
rex-tools --version
rex-project --help
rex-agent --help
```

Use Rust 1.89 or newer with Cargo. The first build downloads locked
dependencies and installs a release executable at `~/.local/bin/rex-tools`.
Use `scripts/dotfiles-tools install rex-tools` to select just this tool.
A keypress never compiles code. The installer creates relative links
`rex-project` and `rex-agent` beside `rex-tools`. All three commands run
the same executable. The macOS install also builds `git-cow-worktree`.

Install Rex and Codex separately. Keep Git, `gh`, `fzf`, `jq`, `zoxide`,
Bash, Zsh, `ps`, `lsof` and `realpath` available. Authenticate `gh` for PRs.
The changes viewer opens files in Neovim. Python 3 and LuaJIT run the
behavioral tests, including the trusted test plan for this repository.
Regular Rex commands, screens and hooks invoke the binary directly.
### Standalone RexDrop

On paired hosts rerun the platform installer after upgrading. It builds a
locked release and copies a private executable, Lua callbacks and icons
beside the Python host. Set `REXDROP_BIN` to an absolute path to a matching
prebuilt executable for hosts without Cargo. Runtime needs neither the
checkout nor a global Rex tools installation.

The installer checks `rexdrop v1 check` before replacing the executable.
The host uses two internal commands on its bundled executable.
`rexdrop v1 list` returns a JSON array of session, block, pid, name and
state records. Python preserves the existing route hash and transfer
queue. `rexdrop v1 paste SESSION BLOCK PID PATH` holds the shared pane
lock, pins a live writer, rechecks identity and the empty composer, and
pastes a bracketed path without Enter. A failed check leaves the transfer
pending. Keep terminal parsing in Rust. Moving HTTPS, pairing and downloads
to Rust would expand the change without sharing more terminal behavior.

### Remaining upgrade prerequisites

- Confirm every machine has the installed Rust binary, both aliases and
  current hooks, including local copies. Check the rename guard before
  retiring the first-install fallback and the old Stow link cleanup.
- Until then keep the six Python forwarders and their compatibility tests.
  No tracked runtime imports `review.py`. Check external callers and paired
  hosts before removing the files and installer references together.
- The merged domain refactor introduced typed lifecycle and review policy.
  Live writer identity is now typed too. Legacy registry and pane JSON still
  use dynamic fields. Convert them at their boundaries as each consumer
  moves to typed records, retaining unknown fields on disk.

## How commands find their files

The old shell launcher selected project or agent mode, located the checkout
through its own symlink, set PATH, honored development overrides and
forwarded the original arguments once. It also handled missing builds.
A pull could change that dispatcher independently of the installed binary.

Rust now selects the mode from the invoked filename. Child processes use
the explicit `rex-tools` path and subcommand. The installed CLI follows
the stowed `init.lua` to find the checkout, with `~/dotfiles` as fallback.
It adds the user bin directory, checkout scripts and Homebrew paths for
non-login shells. The fixture overrides `REX_TOOLS_ROOT` and `REX_TOOLS_BIN`
keep tests isolated. The latter preserves the caller's PATH.

Rex invokes the binary under `$HOME/.local/bin`. The small shell command
in Lua expands HOME on the terminal host, including remote hosts. The
standalone worktree binding still chooses Bash or Zsh on that host.
Stow installs the bindings, status module, attention callback, shared
icon definitions, theme, session index and project cleanup callback in
`~/.config/rex`. The last two Lua scripts run through `rex do`. Source,
tests, old Python entry points and upgrade helpers stay out of new installs.

The portable `scripts/rex-worktree-install` distribution is still
self-contained for Bash hosts. It includes the standalone worktree
shortcuts. It does not install the project tooling.

## Development

Use the script in the worktree you are editing. A plain command on PATH
still uses the installed copy.

```sh
scripts/dotfiles-tools check rex-tools
scripts/dotfiles-tools test rex-tools
scripts/dotfiles-tools dev rex-tools --version
scripts/dotfiles-tools dev rex-tools project --help
scripts/dotfiles-tools dev rex-tools agent --help
```

`dev` builds incrementally under `rex-tools/target/debug` and sets
`DOTFILES_DEV_ROOT` so Lua assets come from this checkout. It inherits
your normal HOME, credentials and Rex connection. Use the tests below
for isolated execution. Set `CARGO_PROFILE_DEV_DEBUG=2` for debug symbols.
The default development profile uses debug assertions without debug
symbols to keep builds small.

### Verification

Run from the dotfiles root with Stow, the tools above
and the platform compilers. The first build needs access to the Cargo cache
or network. The installation test uses the cache populated by that build.
PTY tests use pyte to read the screen after incremental updates. The suite
uses uv to cache it for disposable review checkouts under
`~/.cache/rex-tools/pyte-0.8.2`. To prepare for offline reviews, run the
suite or `uv pip install --target ~/.cache/rex-tools/pyte-0.8.2 pyte==0.8.2`.
Individual tests also accept a checkout-local install in `rex-tools/target/pty`.

```sh
tests/rex-suite
python3 -B tests/rex-exhaustive.py
python3 -B tests/rex-frames.py
cargo fmt --manifest-path rex-tools/Cargo.toml --check
cargo clippy --locked --manifest-path rex-tools/Cargo.toml --all-targets -- -D warnings
tests/dotfiles-tools.sh
```

- `tests/rex-suite` runs Rust unit tests, CLI and PTY tests, both Lua suites
  and a real temporary install, upgrade and rollback. The existing standalone
  entry points `python3 -B tests/rex-projects.py` and
  `luajit tests/rex-status.lua` build rex-tools with Cargo automatically.
  Set `REX_TEST_BIN` to an absolute executable path to use an existing build.
- The suite runs in a depth-one clone. Rust fixtures cover legacy claims,
  dependencies, labels, stale PR evidence and terminal parsing. The host
  tests use disposable installs. The inventory checks current callers.
- `tests/rex-frames.py` checks stable text and resize behavior in a private
  tmux server. It requires tmux.
- The shared installer test exercises Cargo, single-file Rust, Go and Stow
  in a separate temporary home.

### Terminal screens

`terminal::Screen` owns a Ratatui `Terminal` with a Crossterm backend.
Each pass uses `autoresize`, renders widgets through `get_frame`, then calls
`apply_buffer` for cell diffing, cursor updates and buffer swaps. After
an external command, fullscreen resize invalidates the old display even
when the dimensions stayed the same. Dropping the screen restores the TTY.

Home uses cached layouts and lists. Overview uses a table for PRs,
paragraphs for horizontally scrolling cells and reports, and a stateful
list for tags. The controllers retain stable IDs and decide which page
to center so expensive row details are only computed for visible items.
Use `put` or `clip` for external labels to strip controls and fit whole
graphemes. Keep action policy and usage tracking outside the widgets.

| Surface | Rendering |
| --- | --- |
| Home and dashboard, including session picker and preview | `home/draw.rs` |
| Overview tasks, activity and compact PRs | `board/draw.rs` |
| Active and historical PRs, merge confirmation, review report, details and actions | `board/panels.rs` |
| Branches, activity heatmap and agent map | `board/work.rs` |
| Inline task tag picker | `board/picker.rs` |
| Follow-up editor, preset picker and confirmation | `followup.rs` |
| Close review and outstanding claims | `close_screen.rs` |

External fzf pickers still own repository selection, session tags, the
standalone PR picker and the diff viewer. Suspend the screen before
launching external tools or canonical line prompts.

### Inspecting screens before activation

From the dotfiles root, run a preview in a terminal.

```sh
python3 -B tests/rex-preview.py overview
```

Choose `home`, `dashboard`, `overview`, `views`, `close` or `claims`. The test harness
builds the Rust debug binary unless `REX_TEST_BIN` is set.
Each invocation uses a fresh temporary home and synthetic sessions.
Rex, Codex, GitHub, fzf and editor commands are test doubles. Close uses
a real disposable Git worktree. Nothing needs to be installed or activated
in Rex. These previews do not test live Lua shortcuts, delivery or the
appearance of external pickers.

The `views` fixture starts the Rust viewer with two agents blocking the same
plan. Try 1, 2 and 3 to compare the screens. To preview the current project
from a task checkout without installing, run
`scripts/dotfiles-tools dev rex-tools project views` inside Rex.

In Overview try `Tab` then `j` to scroll through 13 open PRs, `Tab` to
return, `t` to filter tags and Escape to dismiss. In the claims fixture
press `y` to see the second prompt, then Escape to cancel. Use `q` to
leave Home or Overview and Escape to close the dashboard.

## Project review daemon

Each project uses one `rex-tools daemon PROJECT_ID` to run up to ten
background reviews and deliver feedback in batches. Review verdicts and
recipient states survive restarts. Open **i** or run `rex-project reviews ID`
to inspect them. Reopen Overview to recover a stopped daemon.

See the [daemon lifecycle and state machines](DAEMON.md) for wakeups,
review and merge authorization, delivery receipts, safe recovery and
[local storage and retention](DAEMON.md#batching-and-storage).

## Upgrades and activation

Wait for pending reviews, close confirmations, moves and sends to finish.
Check any uncertain delivery with `rex-agent status` and any uncertain
merge on GitHub. Reopening a client must never repeat an action.

Record the old revision before upgrading. Use a clean primary checkout.

```sh
cd ~/dotfiles
previous=$(git rev-parse HEAD)
printf 'Previous dotfiles revision %s\n' "$previous"
git pull --ff-only
scripts/dotfiles-tools update
stow .
```

If `~/.codex/hooks.json` is a machine-local file, merge only the four Rex
commands from the pulled file before running update. Preserve unrelated
entries. Use `stow --ignore='^[.]codex/hooks[.]json$' .` for that local
copy. If you already ran update, repeat it after migrating the commands.
Restart Codex clients using cached hooks before retiring old paths.

The PreToolUse command runs the installed guard directly. Without a
binary it uses jq to inspect the event, so installation and Stow still
work while shared renames are blocked. SessionStart suppresses naming
inside Rex during this interval. A previously copied #45 hook can still
reach a checkout bootstrap through its original links before restowing.
Update keeps those links while it detects old hook commands.

After publication, update removes obsolete Stow links pointing into this
checkout, including old script aliases, config helpers and test files.
It removes the duplicate pairing command only if it matches the tracked
script byte for byte. Unrelated links and edited copies stay in place.
A conflicting alias stops publication. Inspect it before moving it aside.
Run `type -a rex-project rex-agent rex-tools` in a new shell to confirm
the installed commands win. Reopen Home and Overview to pick up upgrades.

Keep that revision available until validation is complete. `update`
builds locally and publishes each binary with a rename. A build failure
leaves installed binaries untouched. In a Stow checkout the configuration
links already follow Git, so restore the matching revision before resuming
work if the build fails.

PR polls resolve the current installed writer. Press `r` in Overview for
a fresh snapshot.

In a shared project only the lead activates changes. The owner runs
`rex config reload` when bindings change. Restart the index only after
a change to its Lua or LaunchAgent configuration.

```sh
launchctl kickstart -k "gui/$(id -u)/local.rex-session-index"
```

Smoke-test a standalone session and a project. Check a manually named
tab, Home search and a cached PR, open Overview and cancel the close
review with Esc. Keep the shared session name unchanged.

## Rollback

**Binary-only upgrade.** Run `scripts/dotfiles-tools rollback rex-tools`
and reopen the clients. This swaps the installed binary with its previous
copy under `~/.local/state/dotfiles-tools/previous`. Run it again to
switch back. Identical updates preserve the backup. Rolling back to #45
uses the checkout adapter for the two aliases because 0.1.0 requires
explicit subcommands. Restore the matching checkout for full #45 behavior,
including its child processes. The next update restores direct links.

**First migration or incompatible adapter change.** There may be no
previous binary. Return the same primary checkout to the revision recorded
above. Check `git status --short` and preserve local edits first. Run Stow
from the public checkout. The delete step unlinks the outgoing public layer
before the old files return. Keep the private layer and local copies intact.

```sh
cd ~/dotfiles
git status --short
test -n "$previous" && git rev-parse --verify "$previous^{commit}" &&
  stow -D . && git switch --detach "$previous" && stow .
```

Use the matching hooks, repeat the activation steps and reopen clients.
If the old checkout itself used Rust, restore its matching binary too.
To move forward again, return to the intended branch and follow the
upgrade steps. Do not restore a prior state snapshot over current work.

The integration continues to use `~/.local/state/rex-projects` for the
registry and review jobs, `~/.local/state/rex-attention` for session tags,
PR caches and Home, and `~/.local/state/rex-inbox` for private files and
receipts. There is no database conversion. Preserve outstanding claims,
manual titles, receipt IDs and consumed merge grants during rollback.

## Domain and action contracts

Task launch, claim changes and Overview share `TaskState`. For example, adding
a variant breaks the launch, claim, planning, menu, sort and label matches
until each has an explicit branch. Overview groups inactive rows last in
registry order and uses the same decision for dimming. Hidden rows still
participate in planning and dependency checks. PR rendering and ranking share `PrStatus`.
`ReviewOutcome` decides which results need owner fixes. A verified receipt
and an uncertain submission have separate `DeliveryOutcome` variants.
`tests/rex-exhaustive.py` injects variants into a temporary source copy and
checks the compiler errors, including a missing action policy.

### Local usage events

Run `rex-usage` to check collection status. Tracking is on by default.
`rex-usage disable` pauses storage and `rex-usage enable` resumes it.
`rex-usage clear` deletes events and any legacy counts, preserving pause
state. Existing screens respect that change. Older builds should be replaced
and Home and Overview reopened before relying on coverage.

- `rex-usage inventory` lists catalog bindings, policies and exemption reasons.
- `rex-usage audit` compares the running server's configured bindings from
  `rex keymap --json` to the catalog. It flags missing, mismatched and
  unregistered entries and missing dispatch metadata. It does not inspect
  client-only defaults or verify that a client executed a command.
- The lead should rebuild the tools, reload Rex and restart the session
  index after activation. Check the audit again after reloading.

#### Reading a report

```sh
rex-tools usage report --actor human --since 2026-12-01 --until 2027-01-01 | less -S
rex-usage report --actor agent | less -S
rex-usage report --build unknown | less -S
rex-usage report --actor human | awk -F '\t' '$8 == "unused" && $4 == "feature"'
```

The report reads SQLite without changing it. Dates are UTC, with an inclusive
start and exclusive end. Copy a build fingerprint from the window table into
`--build` to isolate a preview. The build fingerprints the compiled sources,
lockfile and checkout's Lua config. It identifies the recorder, which can
differ from the running server's config. Audit after changing previews.
The inventory fingerprint identifies the catalog source. Each version stores
its static entries once. The report includes the current inventory, prior
inventories observed in the selection and unmatched historical entries such
as Work views. Legacy events retain unknown actor, build and inventory.
Version 1 recorded Rust actions only after successful dispatch. These count
as successes, while legacy Lua callbacks retain unknown outcomes because
they could queue client commands without confirmation. Earlier totals have
no timeline and stay outside the report.

Start with the actor filter. A Codex or Claude Code environment suggests
`agent`, CI suggests `automation`, and an interactive terminal or Lua client
suggests `human`. Other invocations are `unknown`. Mark scripts and synthetic
input at the receiving process with `REX_USAGE_ACTOR=automation` or
`REX_USAGE_ACTOR=agent`. An explicit actor overrides inference. No identifier
is stored. These are hints. Input injected into an already running terminal
can look like typing, and a command run from an agent shell inherits its
environment. Lifecycle notifications are automation, outside action totals.

The first table shows observed windows per build, inventory and surface.
Gaps over 30 minutes, pause boundaries and detected losses split windows.
Resuming a paused v1 database preserves its last pause cutoff. Earlier
pauses without stored boundaries cannot be reconstructed.
Available seconds estimate the union of those spans for inventories tracking
each binding. A lone event contributes zero seconds. There is no heartbeat.
Time present on screen, conditional eligibility, client defaults and hours
installed cannot be inferred from silence. A busy CLI does not establish
availability in Home. Pauses, detected losses, missing history or mixed
coverage make comparisons incomplete. Uninstrumented entries have a policy
exemption. A zero is labeled unused only after at least seven observed UTC
days and an hour of estimated exposure with no attempts. Shorter samples
are too new. This threshold is a screening heuristic. Check alternative
bindings, attempted uses and the live audit before removing anything.

The second table groups visits by menu and origin. Durations include
background time. Abandoned means a new-format visit closed without a
non-navigation attempt in apparently complete recording. An attempt in a
nested picker also engages its parent visits and counts once. A worker can
still finish later. Date filters select visits by opening time. The report
checks linked actions, pauses and losses through the close, even after
`--until`. A loss with no known time rules out judging abandonment for
any visit.
A temporary file lock identifies a live visit without recording process or
session IDs. An unmatched new opening without a live lock is interrupted
(including pause, teardown or missing evidence). Legacy unmatched openings
remain uncertain. Never pair old rows by time alone.

The binding table separates navigation, menu opens and features. Uses,
active days and last use include successful and unknown invocations.
Attempts also include failures, rejected prerequisites and cancellations.
Success means the local operation returned successfully. A review request
does not establish a merge. Lua callbacks, including queued client commands, have unknown outcome
unless they explicitly reject or raise an error.
Paths show the initiating binding when known or the menu transition.
Menu opens are separate from action totals. Do not add them to uses of
the command that opened the menu.

#### Recorder and compatibility

SQLite stays in `~/.local/state/rex-usage/counts.sqlite`. The old filename
keeps existing permissions and pause settings. Legacy totals stay separate.
New data goes to `events(id, timestamp_ms, event, properties)` until cleared.
This local history preserves interaction order, timing and nested navigation.
Anyone who can read the file can reconstruct usage patterns.
Use UTC Unix milliseconds for capture time and the row ID for insertion
order. Different processes can commit out of order. JSON properties carry a
version number (`v`). Only approved metadata crosses the storage boundary.
No raw input, prompts, terminal output, clipboard data, paths, session or
repository identifiers are stored.

| Event | Meaning |
| --- | --- |
| `action` | A successful dispatch with catalog surface, action ID and binding. Nested dispatches can also include the calling surface and binding. |
| `attempt` | One dispatch with failed, rejected, cancelled or unknown outcome. Count both action and attempt rows for invocation volume. |
| `menu.open` | A displayed screen or panel transition, or a successfully spawned picker. Includes the menu and available origin. |
| `menu.close` | End of that visit, with its opening row ID and elapsed milliseconds from a monotonic clock. |
| `rex.state` | Session created or destroyed, or block closed. These can come from automation. They establish no shortcut attribution. |

`open_id` links an action or close to a menu visit when available.
`parent_open_id` links nested openings. A redraw does not start a visit.
A successful action can arrive after its menu closes. Repository actions
link to the picker, whose parent is the Home panel. Reviewer chat links to
the specific PR list, preview or report that launched it, even if another
visit to the same menu is already open. Join by ID instead of proximity.
`review_close` (previously `close`) means Overview opened a closure review.
Escape can follow that event without any tab closing. Look for the separate
successful Close action to identify a confirmed operation. Before a detached
close worker starts, the parent ends the visit and drains the queue. The
worker verifies its exact opening row and timestamp against the recording
cutoff. It owns the outcome even when tab teardown kills the parent.
Duration measures how long the view stayed open, including background
time. Rex may reuse an already running Home or Overview. Look for the Lua
navigation action on reuse. An unmatched open can indicate interruption or
pause. It does not establish abandonment.

Each interactive command queues events for one background writer. On exit
it waits up to 500 ms for pending writes, or 80 ms at the Close handoff.
If the deadline expires, pending events can be lost and collection is marked
incomplete. The detached worker commits its outcome before exiting, with
an 80 ms SQLite lock timeout to keep tab teardown responsive. Short noninteractive
commands commit before exiting. Tracked Lua actions, including native shortcuts
and direct Overview Esc, request a timestamp before dispatch. This clock read
never opens SQLite. If it fails, the callback still runs without a receipt.
The helper tries an immediate
write and hands off a busy database to a separate process with the original
timestamp. Disable, resume and clear fence off stale queued work.
Actions with a recorded start before the cutoff are excluded even if they finish later.
New actions omit any earlier parent attribution. Failed
writes never repeat an action. A queue overflow or failed insert leaves a
best-effort incomplete marker shown by `rex-usage`. Legacy markers have
no date, so reports flag them in every date range until an explicit clear.
New losses are dated separately. An abrupt kill or unwritable directory
can lose events without that marker.

Register bindings in `src/usage/catalog.rs`. The same action can have
different origins, such as `Menu` and `Overview` for project details.
Home repository pickers inherit their panel and shortcut through `WithMenu`.
Canceling a picker still ends the visit. Only successful selection or
completion generates the corresponding action. Lua records callback
dispatches, including queued navigation, with a static binding or `palette`.
A static Lua router queues native actions with the configured arguments.
Forwarded Overview keys remain private until Rust recognizes a binding.
Main Overview Esc returns in Lua and records Overview back exactly once.
Editor input forwarded to Vim is excluded.

Raw keyboard input stays in `terminal`. Screens receive `InputEvent` values
or a catalog binding paired with a verified Overview client frame. Dispatch
actions through `usage::dispatch`. Keep editor text out of events. Screen
controllers consume these events before rendering Ratatui widgets. The usage suite runs Clippy against
resolved Crossterm and stdin calls. The compiler probes also attempt a
private key read, an imported alias and a macro expansion.

### Tracked follow-up for cleanup-rex-rust-migration

- [ ] Move remaining registry task, dependency and row fields into typed
  adapters. Prerequisite IDs and readiness are decoded in `project`.
  Continue with claim records, `session_rows` and Overview.
  Remove business decisions based on `yes()`, `list()` and JSON indexing
  as each consumer migrates. Retain unknown persisted fields on write and
  test missing, malformed and legacy values before removing the adapters.
- [ ] Apply the same boundary to GitHub and Codex records. Keep live
  recipient verification, draft protection, locked claim checks and
  reviewed-head revalidation. Verify compatibility with the isolated suite.
