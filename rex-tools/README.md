# Rex tools

`rex-tools` is the dotfiles CLI for Rex. It runs `rex-project`, `rex-agent`,
Home, the dashboard, Overview, close review, PR tracking, diffs and Codex
hooks. Rex handles keybindings, status events, navigation callbacks and
the session index in Lua. The shell handles prompts that need shell
editing, directory changes and the portable Bash install.

See [keybindings](../cheat/cheatsheets/personal/rex), the
[migration plan and entry points](MIGRATION.md), the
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
RexDrop has a separate host package in `RexDrop/host`. On paired hosts,
rerun the platform's RexDrop installer after upgrading. It installs its own
Lua and icon files and removes old Python modules only when their bytes
match a tracked version of the same file in local Git history.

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

Run from the dotfiles root with a full Git history, Stow, the tools above
and the platform compilers. The first build needs access to the Cargo cache
or network. The installation test uses the cache populated by that build.

```sh
tests/rex-suite
python3 -B tests/rex_reference.py
python3 -B tests/rex-parity.py "$HOME/.local/state"
cargo fmt --manifest-path rex-tools/Cargo.toml --check
cargo clippy --locked --manifest-path rex-tools/Cargo.toml --all-targets -- -D warnings
tests/dotfiles-tools.sh
```

- `tests/rex-suite` runs Rust unit tests, CLI and PTY tests, both Lua suites
  and a real temporary install, upgrade and rollback. The existing standalone
  entry points `python3 -B tests/rex-projects.py` and
  `luajit tests/rex-status.lua` also work. Set `REX_TEST_BIN` to an absolute
  binary path to repeat the CLI tests with another build.
- `tests/rex-suite --parity` also checks the Python inventory and Lua
  declarations, runs the archived suites, replays shared tests against
  Python, and compares complete text frames with a private tmux server.
  See the [coverage matrix](MIGRATION.md#behavioral-evidence) for scope and
  known differences.
- `tests/rex_reference.py` extracts the Python release at `05764e1` from
  local Git history. It needs no permanent second checkout.
- `tests/rex-parity.py` requires existing project state. It copies the
  registry, briefs, decisions, tags, PR snapshots and tracked URLs to a
  temporary home. Both versions run against that copy with stub commands
  and no inherited credentials. It compares CLI output, prompts, claims,
  phases, blockers and stale PR evidence, then verifies the registry
  remained unchanged. The ignored Rust test runs through this command.
  Keep copies of personal data out of the repository.
- The shared installer test exercises Cargo, single-file Rust, Go and Stow
  in a separate temporary home.

### Inspecting screens before activation

Run these in two terminals of the same size from the dotfiles root.

```sh
python3 -B tests/rex-preview.py python overview
python3 -B tests/rex-preview.py rust overview
```

Choose `home`, `dashboard`, `overview`, `close` or `claims`. Both commands
use the test harness, which builds the Rust debug binary unless
`REX_TEST_BIN` is set. The Python version comes from the pinned Git tree.
Each invocation uses a fresh temporary home and synthetic sessions.
Rex, Codex, GitHub, fzf and editor commands are test doubles. Close uses
a real disposable Git worktree. Nothing needs to be installed or activated
in Rex. These previews do not test live Lua shortcuts, delivery or the
appearance of external pickers.

In Overview try `Tab` then `j` to scroll through 13 open PRs, `Tab` to
return, `t` to filter tags and Escape to dismiss. In the claims fixture
press `y` to see the second prompt, then Escape to cancel. Use `q` to
leave Home or Overview and Escape to close the dashboard.

## Project review daemon

Promoting a session, opening or restoring Overview, adding a task and
requesting a review ensure one `rex-tools daemon PROJECT_ID` is running.
Standalone sessions need no daemon. A private lock lives under
`~/.local/state/rex-projects/<project>/`. Clients wake the daemon through
`daemon.fifo`. The pipe carries no instructions. The durable queue is the
project's reviews in `~/.local/state/rex-projects/index.json`.

The daemon claims queued reviews together, runs up to three independent
review workers in threads and starts a separate Codex fork for each.
Only a confirmed **M** worker can consume its own merge authorization.
Recovery resumes unclaimed requests and pending notifications. An
interrupted review fails. An interrupted merge requires checking GitHub.

A verdict and its owner entries commit together. For a confirmed merge,
the same transaction adds one `@lead` notice per project and full merge SHA.
Duplicate records point to the first review. The prompt hook skips all
daemon-managed merge notices. Unconfirmed outcomes retain the usual
summary and require manual verification.

Owner feedback stays bound to the original conversation. A pending merge
notice follows the current lead. Once input is possible, the original
delivery ID and thread remain authoritative even if leadership changes.
The daemon never activates changes or switches previews.

One delivery pass checks owners and the lead together before paste and
Enter. Each snapshot uses one Rex request and at most one process listing
and one `lsof -p PID,...` lookup plus a second batch for unresolved writers.
Each pane retains its own lock and durable receipt. Blocked deliveries
back off from three to thirty seconds. A newer conclusive review of the
same PR supersedes only pending owner feedback. Uncertain sends only reconcile
against the original thread. The last transport error, if any, is in
`daemon.error` in the project directory.

An idle daemon sleeps between wakeups and checks session existence once
a minute. It exits after the session closes and running reviews finish.
Overview checks for a missing daemon while work is pending. After an
atomic binary replacement the daemon switches versions between reviews.
There is no additional LaunchAgent or Codex prompt hook.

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

Run `rex-tools usage inventory` to see surfaces, entry points, action IDs and
exemptions. `rex-usage` or `rex-tools usage` reports local totals. Use
`disable`, `enable` or `clear` to pause, resume or erase them. Clearing preserves
the pause setting. The SQLite file at `~/.local/state/rex-usage/counts.sqlite`
uses the period and counts tables from the usage prototype. Old totals remain
under their original IDs. A counter stores a count and last-use time, with
no event log, input, content or network requests. Storage failures leave
the action result unchanged.

Register bindings in `src/usage/catalog.rs`. Overview uses the same action
for a shortcut and a selection in More actions. For example, pressing
`? v` records `Overview.menu.?` and `Menu.details.v`. Pressing `v` directly
records `Overview.details.v`. Only static catalog entries can reach SQLite.
Home repository pickers use `WithMenu` to inherit the panel and shortcut.
For example, starting the Add picker records `Repos.add_menu.a`. Cancelling
or choosing an invalid checkout stops there. Saving a valid checkout adds
one `Repos.add.a`. Prior `Picker.select_*` totals remain in the report.

Lua callbacks report successful returns and pass the registered key or
`palette`. A tool launched from Lua skips the duplicate CLI receipt. Native
Rex bindings without callbacks remain visible with an exemption reason.

Raw keyboard input stays in `terminal`. Screens receive `InputEvent` values
or a catalog binding paired with a verified Overview client frame. Dispatch
actions through `usage::dispatch`. Keep editor text out of counters. Ratatui
widgets should consume these events. The usage suite runs Clippy against
resolved Crossterm and stdin calls. The compiler probes also attempt a
private key read, an imported alias and a macro expansion.

### Tracked follow-up for cleanup-rex-rust-migration

- [ ] Move remaining registry task, dependency and row fields into typed
  adapters. Start with `project::blockers`, `session_rows` and Overview.
  Remove business decisions based on `yes()`, `list()` and JSON indexing
  as each consumer migrates. Retain unknown persisted fields on write and
  test missing, malformed and legacy values before removing the adapters.
- [ ] Apply the same boundary to GitHub and Codex records. Keep live
  recipient verification, draft protection, locked claim checks and
  reviewed-head revalidation. Verify compatibility with the isolated suite.
