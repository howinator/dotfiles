# Dotfiles

Personal dotfiles managed with GNU Stow. Run `stow .` from the repo root to link each tracked file into `$HOME` (`.stowrc` sets `--no-folding`).

## Repo layout

- `.shell/` — Shell config split into `aliases.bash`, `functions.bash`, `variables.bash`, `evals.bash`, sourced by `.zshrc`
- `.config/tmux/` — Tmux config, hooks, and scripts
- `.config/nvim/` — Neovim (LazyVim-based) with custom plugins
- `.config/kitty/` — Kitty terminal config (Catppuccin Mocha theme)
- `.config/rex/` — Rex config (`init.lua`): tmux-style keys on a `Ctrl+Space` prefix, vim-aware `Ctrl+h/j/k/l`. Appearance is managed in Rex settings. Run `rex config reload` after edits.
- `.claude/` — Claude Code base layers (`settings.base.json`, `mcp.base.json`) and notification hooks. `~/.claude/settings.json` and the MCP list in `~/.claude.json` are built, not stowed (see below).
- `scripts/` — Standalone scripts, on PATH as `~/dotfiles/scripts` (`cleanwt`, `clean-worktrees`, `claude-config-build`, `claude-statusline.sh`, `stow-unfold`)
- `Brewfile` — Homebrew packages, casks, and fonts

Secrets live in `~/.shell/secrets.bash` (gitignored, never committed).

## Public repo + work layer

This repo is **public** and is shared by a personal laptop and a work laptop. Work-only and confidential config lives in the private repo `~/dotfiles-work`, stowed only on the work laptop:

```sh
cd ~/dotfiles && stow .
cd ~/dotfiles-work && stow .   # work laptop only
claude-config-build            # after a .claude layer changes
```

- **No folding.** Both repos have a `.stowrc` with `--no-folding`, so stow links files, never whole folders. `~/.config`, `~/.local`, `~/.shell` etc. are real folders; tool data and secrets written there stay out of the repo. Do not remove `.stowrc`.
- **Compatibility links.** Some installs (gcloud, uv Python, mason, nvm, zinit) have the old path `~/dotfiles/.local/...` or `~/dotfiles/.config/...` built in. The repo keeps links at `.local/share`, `.local/state`, `.local/bin/google-cloud-sdk`, `.config/gcloud` and `.config/nvm` that point back to the real folders in `$HOME`. They are gitignored and stow-ignored. Delete one only after the tools under it are reinstalled.
- **Shell:** `.zshrc` sources `~/.shell-work.bash` last, when it exists.
- **Claude Code:** `claude-config-build` merges `~/.claude/<name>.{base,work,machine}.json` (base from this repo, work from dotfiles-work, machine from no repo) for two targets: `settings.*` -> `~/.claude/settings.json`, and `mcp.*` (`{"mcpServers": {...}}`) -> the `mcpServers` key of `~/.claude.json` (the rest of that file is Claude Code state; leave it). Objects merge recursively; arrays in a later layer replace earlier ones. Claude Code also writes these targets (`/config`, `/plugin`, `claude mcp add -s user`); the script refuses to overwrite such changes and shows a diff. Move the change into a layer, then run `claude-config-build --force`. `--check` shows drift.
- **Codex:** `~/.codex/config.toml` lives in dotfiles-work (Codex rewrites it; if the link becomes a file, run `stow --adopt .` there). `.codex/hooks.json` stays here.
- **opencode:** `cli.json` is here; `opencode.jsonc` (Datadog MCPs) is in dotfiles-work. `~/.config/opencode/AGENTS.md` is a local link to `~/.agents/AGENTS.md`.

Before committing here, never commit tokens, keys, internal hostnames, bucket names, or employer repo details. Put them in dotfiles-work, a `*.machine.json` layer, or a gitignored file.

## Git worktree system

The core workflow automation lives in `.shell/functions.bash`. Worktrees are stored at `~/.worktrees/{repo-name}-{branch}`.

### Commands

| Command | Purpose |
|---------|---------|
| `gwt <branch>` | Create with `git cow-worktree` if installed, otherwise native Git, or enter an existing worktree. Symlinks `.claude/settings.local.json` from the main repo. |
| `rexwt` | Start a Codex session in Rex using `gwt <branch> --new`. |
| `tmuxwt <branch>` | `gwt` + creates a tmux window at the worktree. Runs `.tmux-window.sh` if present. |
| `cleanwt [path]` | Destroy a worktree: runs `ondestroy` hook, merges Claude permissions back, removes worktree + branch. Lives in `scripts/cleanwt`; the shell function wraps it and cd's to the main repo. |
| `clean-worktrees` | Remove stale entries under `~/.worktrees` (default older than 90 days) via `cleanwt`. `-n` dry run, `-d N` days, `-f` force, `-j N` jobs. |
| `gwt-clean` | Legacy cleanup (no lifecycle hooks). Same permission merge + worktree/branch removal. |
| `fetch_for_review <branch>` | Fetch `origin/<branch>` and force a local `<branch>` (tracking origin) to it, ready for `tmuxwt <branch>`. Does not touch the current checkout. |
| `wtfd <branch>` | Print the filesystem path of a worktree for a given branch. |
| `yolopr` | `gh pr create --fill && gh pr merge --auto --squash && gh pr view --web` |

### `.tmux-window.sh` lifecycle hooks

Repos can include a `.tmux-window.sh` at their root to hook into worktree creation and destruction. There are two formats:

**New format (recommended)** — define `oncreate` and `ondestroy` functions:

```bash
#!/usr/bin/env bash
oncreate() {
  local work_dir="$1"
  # Copy env files, set up panes, start dev servers, etc.
}

ondestroy() {
  local work_dir="$1"
  # Kill processes, clean up temp files, etc.
}

"$@"
```

`tmuxwt` calls `oncreate`, `cleanwt` calls `ondestroy`. The `"$@"` at the bottom dispatches to the right function.

**Old format** — a plain script that receives the worktree path as `$1`:

```bash
#!/usr/bin/env bash
WORK_DIR="${1:-$(tmux display-message -p '#{pane_current_path}')}"
# setup panes...
```

Both formats are auto-detected. If the script defines an `oncreate` function, it's treated as new format; otherwise old format. The tmux `after-new-window` hook (`.config/tmux/hooks/after-new-window.sh`) also runs `.tmux-window.sh` when a window is opened manually (not via `tmuxwt`), walking up the directory tree to find it.

### Claude permission merging

When a worktree's `.claude/settings.local.json` is a real file (not the original symlink), `cleanwt` and `gwt-clean` merge its `permissions.allow` entries back into the main repo's settings using `jq` before removing the worktree.

## Rex

- `Ctrl+Space h` opens or reuses the Home tab in 🚀. Press it again from Home to return through Rex’s pane history. Tab switches panels, j/k or arrows move, / searches, and Enter starts the existing Codex worktree prompt or jumps to a session. On narrow terminals Tab toggles which panel is shown.
- In Home, `g` picks a repo for a new task, `*` toggles a pin, `a` adds a local checkout, and `c` clones a GitHub repo. Use Ctrl-Y in the add/clone picker to accept a typed path or URL. Home deduplicates zoxide entries by primary checkout and stores pins and recent launches in `~/.local/state/rex-attention/home.json`.
- On Home’s Repositories panel, `f` fetches origin/main. `p` also fast-forwards a clean primary checkout on main. Other branches and linked worktrees stay in place.
- Sessions refresh locally every five seconds. On Home’s Sessions panel, / starts inline filtering and Esc clears it. The dashboard Ctrl shortcuts also work here, including Ctrl-/ for the terminal preview. Press `r` to rediscover repos and refresh PRs from GitHub, `p` on a session for its PR picker, or `q` to close Home.

- `Ctrl+Space Tab` jumps to another session needing input, then errors, PR alerts and unseen results. Ties cycle forward in sidebar order. With nothing pending, it uses Rex navigation history.
- In Home’s Sessions panel or the dashboard, Ctrl-G moves the selection to a group. Enter chooses an existing group, Ctrl-Y creates a typed name, and Ungrouped removes the assignment. Rex has a flat sidebar. The index places new sessions before named groups, keeps Backburner last and shows group badges. Membership is stored per session in `~/.local/state/rex-attention/<session-id>/group`. Ctrl-T switches between group and status sections without moving sidebar slots. Search includes group names.
- Press `f` on Home’s Sessions panel or Ctrl-F in the dashboard to type a follow-up below a live Codex preview. Ctrl-N cycles panes. Tab opens presets, Enter inserts one before the draft. Enter reviews the task, y sends it and Esc backs out. Sending requires the original idle or finished agent and a recognizable empty prompt. The full task must fit on one visible line and match the terminal exactly before submission.
- Press `d` on a Home session, Ctrl-D in the dashboard or `Ctrl+Space d` in a checkout to browse changes from the merge base through the working tree, including untracked files. Uses local PR base or default branch refs without fetching. Filter files by typing, scroll patches with Ctrl-D/U, open a file in Neovim with Enter, and close with Esc.
- Home checks open PRs and newly tracked URLs every three minutes. Failed checks and requested changes put a session in Needs attention. Select a session for check and review details or use its PR picker to see each PR.
- Sidebar status icons appear only for 🟡 waiting, 🔴 error and ✅ unread results. Home and the picker also show working and idle states. The index saves the last Codex completion timestamp and process ID so idle updates and index restarts preserve unread results until review or new activity. Home, the picker and numbered shortcuts remember seen Codex completions by pane and update timestamp. Press `Ctrl+Space m` to acknowledge the current tab after direct sidebar navigation. PR badges come from the last dashboard snapshot. The PR picker reads that snapshot immediately. Failed inspections retain previous alerts, mark the snapshot stale and trigger a retry on the next polling cycle. Changed PR snapshots update the sidebar immediately. Ctrl-R in the dashboard forces a GitHub refresh.
- `Ctrl+Space a` opens the Codex dashboard. Type to filter, Enter to jump to the selected pane, Ctrl-R to refresh including GitHub, Ctrl-/ to toggle the preview, Esc to close. Ctrl-U clears the filter. The picker shares Home’s session rows and places the terminal preview beside them on wide screens or below on smaller screens. Attention sorting leaves numbered shortcuts unchanged.
- `attention.py` uses Python 3, fzf and gh. It reads Rex program status through `attention.lua` and combines branch PRs with PR URLs reported by Codex’s Bash PostToolUse hook for `gh pr create`. Ctrl-P lists the PRs and Enter opens one in the browser. To add a missed PR from its Rex session, run `python3 ~/.config/rex/attention.py --track URL`. Session records live under `~/.local/state/rex-attention/`. The GitHub GraphQL cache and refresh lock are shared across processes. Lookups run in batches of up to eight with a one-minute cache. Merged PR details are reused. Manual refresh bypasses the cache but respects rate-limit pauses. `PR ?` flags a failed lookup and previously known data may be stale.
- `Ctrl+Space G` opens floating LazyGit in the focused pane's directory. Press q to close.
- The session index LaunchAgent remembers project prefixes across task renames. After changing `session-index.lua`, run `launchctl kickstart -k gui/$(id -u)/local.rex-session-index`.

## Tmux

- Prefix: `C-Space`
- PR status dots appear in window tabs (via `.config/tmux/scripts/pr-status.sh`)
- Plugin manager: tpm. Plugins include vim-tmux-navigator, Dracula theme, resurrect, continuum.
- Sessions auto-restore on tmux start.

## Shell

- Zsh with zinit plugin manager, Powerlevel10k prompt
- `fd` + `fzf` + `bat` + `eza` + `ripgrep` + `zoxide` for file navigation
- Custom `cd` wraps zoxide, custom `gh` wrapper clears PR status cache on PR state changes
- `brew-install` auto-updates the Brewfile and commits

## Editing this repo

- Functions go in `.shell/functions.bash`, aliases in `.shell/aliases.bash`, env vars in `.shell/variables.bash`
- After adding a brew package, run `brew bundle dump --file=~/dotfiles/Brewfile -f` to update the Brewfile
- Tmux hooks go in `.config/tmux/hooks/`, scripts in `.config/tmux/scripts/`
- GPG signing is enabled for commits — the signing key is in `.gitconfig.local` (gitignored)

## Cheatsheets

Keep `cheat/cheatsheets/personal/rex` in sync with Rex controls. View it with `cheat rex`.

When the user asks how to do something in neovim, update `nvim-cheatsheet.md` at the repo root with the answer (keymap, command, or workflow). `cheat/cheatsheets/personal/nvim` is a symlink to that file, so `cheat nvim` will pick up the change automatically.

## RexDrop for iPhone

RexDrop/ contains a SwiftUI app and a Share Extension called Rex. On the Mac,
connect Tailscale and run these from the checkout with Homebrew OpenSSL on PATH.

```sh
scripts/rexdrop-pair
scripts/rex-share-install --native
ios-release --team TEAM_ID RexDrop/RexDrop.xcodeproj "Release notes"
```

Pairing writes only the address and certificate fingerprint to the ignored
Local.xcconfig. The key stays under ~/Library/Application Support/rex-share.
Rebuild after changing the Mac address or certificate. Before the one-year
certificate expires, move server.crt and server.key to private backup storage
and repeat the three commands. Keep Local.xcconfig and signing data out of Git.

Open RexDrop on a registered iPhone connected to Tailscale under the same
account. In Photos or Files, use Share → Rex → session. Favorite Rex under
More → Edit. The extension sends up to 20 files per transfer (under 256 MiB).
The Mac must be awake with Rex running. The bridge binds only to the Mac’s
Tailscale IPv4 on TCP 47831 and accepts iOS peers owned by the same user.
The client uses HTTPS with TLS 1.2 or later and pins the server certificate.
Both targets need an ATS exception for exactly the paired address to use the
private certificate. Run `python3 RexDrop/verify-pairing.py path/to/app.ipa`
to check the exported settings. The bridge records its latest connection stage
in ~/Library/Application Support/rex-share/connection.txt for troubleshooting.
The receiver saves generated filenames
under ~/.local/share/rex-files/drops/<pane key>/<transfer ID> and pastes
only the local path. It never presses Enter. Busy panes retry every five seconds.
Closed targets leave the files on disk for manual recovery. Remove old files
manually when no longer needed.

The local.rex-share LaunchAgent is managed by launchd. Check it with
`launchctl print gui/$(id -u)/local.rex-share`. Run the native installer
again after changing the receiver. Use `scripts/rex-share-install --stop`
to stop it. Run `python3 -B tests/rexdrop.py` for loopback tests.

## Legacy iPhone sharing pilot

This is an alternative mode of the same LaunchAgent. Switching to it stops
the native endpoint.

Run `scripts/rex-share-install --this-pane` in the destination Rex pane on one Mac.
It copies the receiver into Application Support and installs the local.rex-share
LaunchAgent. Rerun after receiver changes. Use `--all` only to opt into publishing
all local Codex pane labels. The two modes share one iCloud picker.
Run `scripts/rex-share-install --stop` to unload the agent and prevent restart.
This leaves synced files and the last picker in place.

Run `scripts/rex-share-shortcut` in a scratch directory to sign Send to Rex.shortcut.
Put it in iCloud Drive, open it in Files on iPhone and tap Add Shortcut.
Share a photo or file using Send to Rex. In Files, open iCloud Drive →
Shortcuts → Rex, open the desired session folder and tap Save. Favorite Rex
for faster navigation. The suffix identifies the specific Codex process.
sessions.txt lists active destinations. Old nonempty folders retain their files.

The receiver checks every 15 seconds while the Mac is awake, plus iCloud delay.
It links new files under ~/.local/share/rex-files and pastes a file path
(or directory for a batch) into an empty idle Codex composer without submitting.
Files arriving later wait for another empty prompt. A closed or replaced agent
leaves files in iCloud. Deleting synced originals breaks the local links.
Test with `python3 -B tests/rex-share.py`.
