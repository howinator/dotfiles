# Native dotfiles tools

The [manifest](manifest) lists each installed command once. The
[build script](../scripts/dotfiles-tools) runs the standard Rust or Go
toolchain. It needs Bash, `realpath`, and the compiler for each selected
tool. The Brewfile provides the compilers on a new Mac. An existing rustup
installation takes precedence. Use Rust 1.89 or newer for Rex.

## First install

From a fresh `~/dotfiles` checkout, follow the [setup steps](../README.md#setup).
Run these commands in order so hooks can find their executables on the first launch.

```sh
brew bundle install --file=Brewfile
scripts/dotfiles-tools install
stow .
```

Then apply any private layer and run `claude-config-build`. New shells include
`~/.local/bin` and `~/dotfiles/scripts` on PATH. Until then you can use the
full paths. The first build can download the dependencies recorded in each
tool's lockfile. Neither Stow nor the shell startup files compile anything.

## Daily use

Run commands from the checkout you want to build. The copy on PATH resolves
to the installed dotfiles checkout, so use `./scripts/dotfiles-tools` in a
linked worktree.

| Command | Effect |
| --- | --- |
| `scripts/dotfiles-tools list` | Show applicable tools and source paths on this OS. |
| `scripts/dotfiles-tools check NAME` | Run Cargo check, Go vet or rustc metadata generation. |
| `scripts/dotfiles-tools test NAME` | Run language-level tests. Follow the tool's own guide for integration tests. |
| `scripts/dotfiles-tools dev NAME ARGS...` | Build locally and run from the current working directory. Cargo reuses the checkout's incremental debug target. |
| `scripts/dotfiles-tools update NAME` | Build and install a release from this checkout. Omit NAME for all tools. |
| `scripts/dotfiles-tools rollback NAME` | Swap the installed executable with its previous version. Repeat to undo. |

`dev` leaves the installed executable alone. The command still sees your
usual HOME, credentials and services. Use the tool's isolated fixtures for
tests that would change user state.

## Upgrade

```sh
cd ~/dotfiles
git pull --ff-only
scripts/dotfiles-tools update
stow .
```

`install` and `update` do the same work. Neither pulls Git refs, upgrades
dependencies, edits config nor reloads an application. Compilation completes
for all selected programs before installation starts. A failed build leaves
all installed tools in place. Binary destinations must be regular files or absent.
The Rex aliases are relative symlinks owned by the installer. See the
[Rex migration guide](../rex-tools/README.md#upgrades-and-activation)
for cleanup and local hooks. Each executable is replaced with a same-filesystem rename.
Running processes keep their old executable until restarted.

The installer migrates #45 backups and keeps one previous executable per command in
`~/.local/state/dotfiles-tools/previous`. Identical bytes leave the backup
unchanged. A rollback only swaps that program. If a change also requires
different config or adapters, use the matching dotfiles revision and restow.
If an install was forcibly killed, check that no installer is still running
before removing the empty `~/.local/state/dotfiles-tools/install.lock` directory.

## Add a tool

Prefer Rust or Go for programs that have grown beyond small scripts. Keep
application callbacks in the host's native language. Use a separate directory
per new tool under `tools/`. Commit source files and dependency lockfiles,
then add one line to `tools/manifest`. For example, either of these entries
would add a command called `example`.

```text
example cargo tools/example all
example go    tools/example all
```

Use a Cargo binary named after the command, or a Go module with a main
package at its root. Cargo builds use `--locked`, Go builds use
`-mod=readonly`. The `rustc` builder accepts a single dependency-free Rust
source file. Use `Darwin` or `Linux` in the last field for an OS-specific
tool. Each field is a single word, with paths relative to the repository.
Keep names unique and avoid collisions with existing programs in `~/.local/bin`.

Run the tool's checks and tests, try `dev` and then explicitly install it.
Run `tests/dotfiles-tools.sh` to exercise the installer with real Cargo,
rustc and Go fixtures in a temporary home.
