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

## Native sidebar icons

Interactive screens use a named [Rex program status](https://www.superlogical.com/rex/docs/build/program-status)
record (`id=rex-tools`, `state=idle`). The `app` values select bundled
Rex artwork and are visible in program status queries. Overview uses
`rex`, Home `homey`, the dashboard `btop`, new tasks `task`, close review
`rust`, changes `git` and pull requests `github`. Nested views keep their
parent screen’s icon. Rex handles pane focus and restores the normal icon
when the command clears its record on exit.

After upgrading, restart the session index to clean up old title prefixes
and reopen Home and Overview so the new binary reports its icons.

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
A keypress never compiles code. If the executable is missing, the launcher
prints the install command and blocks an unverifiable shared-session rename.

Install Rex and Codex separately. Keep Git, `gh`, `fzf`, `jq`, `zoxide`,
Bash, Zsh, `ps`, `lsof` and `realpath` available. Authenticate `gh` for PRs.
The changes viewer opens files in Neovim. Python 3 and LuaJIT run the
behavioral tests, including the trusted test plan for this repository.
Regular Rex commands, screens and hooks invoke the binary directly.
Existing calls such as `python3 ~/.config/rex/attention.py --track URL`
still forward to it. The import-only Python helpers copied by the separate
RexDrop installer remain available to that package.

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

For a one-off test of the actual shell dispatcher, build once, then point
only that invocation at the debug binary.

```sh
REX_TOOLS_BIN="$PWD/rex-tools/target/debug/rex-tools" scripts/rex-project --help
```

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

During the first upgrade the Bash hook finds the launcher beside the
already-linked `session-start.sh` in the checkout. It can run before
Stow creates the new launcher link. Until the binary is installed, the
launcher uses `jq` to allow ordinary commands and block session renames.
Once installed, the binary checks ownership even before restowing.

Keep that revision available until validation is complete. `update`
builds locally and publishes each binary with a rename. A build failure
leaves installed binaries untouched. In a Stow checkout the configuration
links already follow Git, so restore the matching revision before resuming
work if the build fails.

Keep machine-only Codex hooks. For a local copy of `~/.codex/hooks.json`,
merge the Rex commands for SessionStart, UserPromptSubmit, PreToolUse and
PostToolUse from the checkout into the existing entries. Keep unrelated
hooks intact. Reopen Home, the dashboard and Overview after upgrading.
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
copy. Run it again to switch back. Identical updates preserve the backup.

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
