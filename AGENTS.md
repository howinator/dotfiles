# Dotfiles

Personal dotfiles managed with GNU Stow. Run `stow .` from the repo root to link each tracked file into `$HOME` (`.stowrc` sets `--no-folding`).

## Repo layout

- `.shell/` — Shell config split into `aliases.bash`, `functions.bash`, `variables.bash`, `evals.bash`, sourced by `.zshrc`
- `.config/tmux/` — Tmux config, hooks, and scripts
- `.config/nvim/` — Neovim (LazyVim-based) with custom plugins
- `.config/kitty/` — Kitty terminal config (Catppuccin Mocha theme)
- `.config/rex/` — Rex config (`init.lua`): tmux-style keys on a `Ctrl+Space` prefix, vim-aware `Ctrl+h/j/k/l`. Appearance is managed in Rex settings. After edits, run `rex config reload` for standalone work. In a Rex project, follow the lead-only reload rule below.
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
- **Codex:** `~/.codex/config.toml` lives in dotfiles-work (Codex rewrites it; if the link becomes a file, run `stow --adopt .` there). `.codex/AGENTS.md` and `.codex/hooks.json` stay here.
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

> When adding a new task state, PR status, review outcome or delivery outcome, the compiler should identify every place where we haven't decided how to handle it.

Use typed IDs and enums inside Rex. Decode legacy JSON at the boundary. Match every variant explicitly in policy and presentation code, without catch-all arms. Keep live verification and locked checks even when a type represents authorization. Run `python3 -B tests/rex-exhaustive.py` after building to check that adding undecided variants breaks compilation.

Use `TaskState` for Overview menu eligibility, planning, inactive sorting and dimming. Keep raw key reads private to the terminal adapter. Ratatui screens consume catalog bindings and editor events through the same adapter. When introducing an input backend, cover its raw readers in `rex-tools/clippy.toml` and add a bypass probe to `tests/rex-exhaustive.py`.

Use `rex-tools/src/priority.rs` for lists that help the user choose work. Rank human actions first, then routine work, then finished work. Use meaningful activity for recency and stable IDs for selection. Hidden tags lower only routine work. Keep deliberate physical, numbered and chronological orders. Document new surfaces or exceptions in README.md under “How Rex sorts work” and test both hidden and visible cases.

Register every user-facing command, menu item and keybinding in `rex-tools/src/usage/catalog.rs`. Use stable typed action IDs independent of display text. Derive menus, bindings and inventory from those definitions. Route execution through the shared usage dispatcher, including in Ratatui. Track by default. Exhaustively specify a policy for every action and document the reason for any exemption. Record each menu transition and successful action once, retaining both the surface and entry point so menu and shortcut uses remain distinct. Keep logging out of handlers. Register Rex Lua actions and keys through `register` and `bind` or `prefix`. CI must reject bypasses and missing inventory entries, including outside Rust. Run `python3 -B tests/rex-usage.py` for the Lua and terminal contracts. Keep local SQLite events append-only until explicit clear. Use only approved catalog metadata, menu links, timing and allowlisted lifecycle changes. Preserve pause and clear controls. Never record raw input, arguments, user content or session and repository identifiers. Keep analysis separate from collection.

- Avoid confirmation prompts by default. Reserve them for destructive actions such as discarding changes or deleting a worktree. In Leader+X, `c` closes just the tab immediately. Keep the explicit confirmation for Review and merge.

- In a Rex project working on these dotfiles, only the project lead may change live Rex configuration or symlinks and run `rex config reload`. Other agents test in isolation and request activation with `rex-project update`. The lead activates one change at a time for user testing.

- When a Rex project task completes a change in this repository, test it, commit and push the task branch, then open or update a PR against `main`. Share its URL and test results with `rex-project update`. Leave merging to the user unless explicitly asked.

- Before nontrivial Rex changes, state the rule and trace producers through all consumers. Test overlapping signals and transitions before review. Review the full diff independently before history and group related blockers with evidence. For fixes, cover the root cause and neighboring paths, then report coverage and uncertainty. After two distinct revisions fail on the same theme, reassess the design and plan coverage. See the rex-project skill for finding discussion and same-head reconsideration.

- Overview P then v starts an independent fork of the lead. Confirmed M can reuse a matching v approval across rebases. Trust conflict resolutions only in files changed by both the approved PR and upstream when commit identities and all other file changes match. Added commits require fresh review. In every repository reviewers may approve by inspection. Only test or lint a specific defect suspected from the code. CI owns routine tests. Dotfiles requires trusted CI on the current test merge. Other repositories keep independent local merge plans. Only the review worker may consume a confirmed merge grant. Leave lead and side-chat composers alone. After a confirmed merge, the project daemon alone sends one notice to the verified lead. Check the report before following authorized lead steps and preserve active previews. Use i for the report and c in either PR list or report for reviewer chat. During review, c stays in place and shows an inline notice. Press c again after completion to resume the same fork in its own read-only tab at the reviewed SHA. Chat owns no task, PR or merge grant. Use X to cancel before merging, or `rex-project reviews [ID]`. Check GitHub for uncertain merge outcomes. Activation remains lead-only.

- Ctrl+Space N adds a sibling worktree task, Ctrl+Space O toggles Overview. Both promote an ordinary session in place. Home Space expands a project. Finish only the selected task with Ctrl+Space X.
- Ctrl+Space @ inserts a project task reference into Codex or Claude Code. Resolve `[rex-task:ID]` with `rex-project show ID` in this project. A reference alone never authorizes messaging.
- Enter at the task prompt launches with the project defaults. Use `/advanced` for repo, base and dependency settings. The launch prompt and SessionStart identify the project and point to the `rex-project` skill. UserPromptSubmit covers existing agents after promotion or import.
- Keep the project name stable. Use `rex window rename` for a task-specific label. The project owner can use `rex-project rename NAME`. Promotion generates a Codex handoff. Task launches reuse it. Refresh with `rex-project handoff`. In a project task, use `rex-project brief --notes-only` for decisions, `rex-project status --active` for coordination, `rex-project status --compact` for discovery, `rex-project claims --mine` for completion checks, `rex-project update "message"` for handoffs and `rex-project ready` for explicit early handoffs. Use T for the dependency diagram, b for Blocked by and B for Blocks. New edges require finished work by default. Plans are separate from launches. See README.md for the lead and recovery workflows.
- Build a local CLI with `scripts/dotfiles-tools dev rex-tools --version`. Run `tests/rex-suite` for the isolated CLI, terminal, Lua and installer tests. See `rex-tools/README.md` for upgrades and rollback.
- Project state is local to `~/.local/state/rex-projects`. Use the stable task ID for PR snapshots and the current Rex session, window and pane IDs for routing. Run `python3 -B tests/rex-projects.py` and `luajit tests/rex-status.lua` when changing these paths.

- Use the `rex-agents` skill for authorized handoffs. `rex-agent list --json` shows local Codex panes. Inspect by exact title, `--thread UUID` or `--pane block:UUID`. `rex-agent send --thread UUID --wait "Message"` checks readiness, submits once and polls for receipt for up to 15 seconds. Use `--dry-run` instead of `--wait` to check without sending.
- `rex-agent send --thread UUID --file feedback.md --wait` delivers a private Markdown copy for acknowledgement only. CLI launches and Home refreshes remove copies and receipts older than seven days from `~/.local/state/rex-inbox`. Receipt verifies the new prompt only.
- `rex-agent status DELIVERY_ID` checks the original thread log without sending input. Omit the ID to recover recent attempts after an interruption. Only retry a rejected request after resolving the cause. Never automatically resend a possible draft, unknown submission or expired delivery.
- Home and the dashboard sync default pane labels on refresh and preserve manual labels. Secondary Codex starts suppress Rex’s session naming instruction. When installing, keep any machine-only Codex hooks and update the Rex SessionStart entry in the active hooks file if it is a local copy.
- Routing requires local embedded Codex, ps, lsof and a named thread. It checks Codex’s session index, open rollout files, writer locks and live Rex status. These Codex files are implementation details. Only the CLI conversation can receive input. Spawned agents must trace back to that CLI through matching parent IDs, and guardians must belong to the CLI or a verified descendant. Unclassified writer locks, including during a switch or a fresh resume before the first turn, prevent delivery. Check the intended pane manually. Never fall back to matching preview text.

- `Ctrl+Space h` opens or reuses the Home tab in 🚀. Press it again from Home to return through Rex’s pane history. Tab switches panels, j/k or arrows move, / searches, and Enter starts the existing Codex worktree prompt or jumps to a session. On narrow terminals Tab toggles which panel is shown.
- In Home, `g` picks a repo for a new task, `*` toggles a pin, `a` adds a local checkout, and `c` clones a GitHub repo. Use Ctrl-Y in the add/clone picker to accept a typed path or URL. Home deduplicates zoxide entries by primary checkout and stores pins and recent launches in `~/.local/state/rex-attention/home.json`.
- On Home’s Repositories panel, `x` hides or restores a repo and `X` toggles the Hidden section. Hidden paths persist in home.json. Sessions and pins are preserved. Press `f` to fetch origin/main. `p` also fast-forwards a clean primary checkout on main. Other branches and linked worktrees stay in place.
- Sessions refresh locally every five seconds. On Home’s Sessions panel, / starts inline filtering and Esc clears it. The dashboard Ctrl shortcuts also work here, including Ctrl-/ for the terminal preview. Press `r` to rediscover repos and refresh PRs from GitHub, `p` on a session for its PR picker, or `q` to close Home.

- `Ctrl+Space Tab` jumps to another session needing input, then errors, PR alerts and unseen results. Ties cycle forward in sidebar order. With nothing pending, it uses Rex navigation history.
- In Home’s Sessions panel or the dashboard, Ctrl-G edits tags on a session, project or task. Enter toggles a tag and Ctrl-Y adds typed names separated by commas. The first line of `~/.local/state/rex-attention/<session-id>/group` is the primary tag for sidebar badges and order (Backburner last). Ctrl-T switches tag and status sections. Home H or Ctrl-V in either view filters tags globally. Overview # opens an inline task tag list. Arrows select, Enter toggles or creates typed tags and Esc returns. H filters locally. Tasks inherit project tags for search and global visibility. Hidden work stays searchable. Never mute Backburner or exclude hidden work from attention.
- Press `f` on Home’s Sessions panel or Ctrl-F in the dashboard to type a follow-up below a live Codex preview. Ctrl-N cycles panes. Tab opens presets, Enter inserts one before the draft. Enter reviews the task, y sends it and Esc backs out. Follow-ups can steer a working agent. Sending requires the original agent and a recognizable empty prompt. Pending questions and existing drafts block submission. The full task must fit on one visible line and match the terminal exactly before submission.
- Press `d` on a Home session, Ctrl-D in the dashboard or `Ctrl+Space d` in a checkout to browse changes from the merge base through the working tree, including untracked files. Uses local PR base or default branch refs without fetching. Filter files by typing, scroll patches with Ctrl-D/U, open a file in Neovim with Enter, and close with Esc.
- Home checks open PRs and newly tracked URLs about every minute. Failed checks and requested changes put a session in Needs attention. Select a session for check and review details or use its PR picker to see each PR.
- Sidebar status icons appear only for ❓ waiting, 🔴 error and 💬 unread results. Home and the picker also show working and idle states. The index saves the last Codex completion timestamp and process ID so idle updates and index restarts preserve unread results until review or new activity. Home, the picker and numbered shortcuts remember seen Codex completions by pane and update timestamp. Press `Ctrl+Space m` to acknowledge the current tab after direct sidebar navigation. PR badges come from the last dashboard snapshot. The PR picker reads that snapshot immediately. Failed inspections retain previous alerts, mark the snapshot stale and trigger a retry on the next polling cycle. Changed PR snapshots update the sidebar immediately. Ctrl-R in the dashboard forces a GitHub refresh.
- `Ctrl+Space a` opens the Codex dashboard. Type to filter, Enter to jump to the selected pane, Ctrl-R to refresh including GitHub, Ctrl-/ to toggle the preview, Esc to close. Ctrl-U clears the filter. The picker shares Home’s session rows and places the terminal preview beside them on wide screens or below on smaller screens. Attention sorting leaves numbered shortcuts unchanged.
- `rex-tools attention` uses fzf and gh. It reads Rex program status through `attention.lua` and combines branch PRs with PR URLs reported by Codex’s Bash PostToolUse hook for `gh pr create`. Ctrl-P lists the PRs and Enter opens one in the browser. To add a missed PR from its Rex session, run `rex-tools attention --track URL`. Session records live under `~/.local/state/rex-attention/`. The GitHub GraphQL cache and refresh lock are shared across processes. Lookups run in batches of up to eight with a one-minute cache. Merged PR details are reused. Manual refresh bypasses the cache but respects rate-limit pauses. `PR ?` flags a failed lookup and previously known data may be stale.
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

- Default to Rust or Go for new dotfiles tools that grow beyond a script or shell function. Prefer the host application's native language for configuration and callbacks, such as Lua in Rex. Keep shell adapters small.
- Functions go in `.shell/functions.bash`, aliases in `.shell/aliases.bash`, env vars in `.shell/variables.bash`
- After adding a brew package, run `brew bundle dump --file=~/dotfiles/Brewfile -f` to update the Brewfile
- Tmux hooks go in `.config/tmux/hooks/`, scripts in `.config/tmux/scripts/`
- GPG signing is enabled for commits — the signing key is in `.gitconfig.local` (gitignored)

## Cheatsheets

Keep `cheat/cheatsheets/personal/rex` in sync with Rex controls. View it with `cheat rex`.

When the user asks how to do something in neovim, update `nvim-cheatsheet.md` at the repo root with the answer (keymap, command, or workflow). `cheat/cheatsheets/personal/nvim` is a symlink to that file, so `cheat nvim` will pick up the change automatically.

## RexDrop for iPhone

RexDrop/ contains a SwiftUI app and a Share Extension called Rex. The relay
deployment and all site-specific configuration live outside this public repo.
Keep the HTTPS hostname in the ignored RexDrop/Local.xcconfig as REX_HOST.
Never commit a paired build, device credentials, private endpoints or network
policy. Both targets use system HTTPS validation and a shared Keychain group.

Each machine runs one outbound agent as the same user as its local Rex server.
Set a private relay.json with host and token (plus an optional absolute ca path
for a dedicated trust anchor) in its install folder. Use a separate token per
host and set file permissions to 0600. The agent has no listening socket.

- macOS uses ~/Library/Application Support/rex-share and
  `scripts/rex-share-install`. Check `launchctl print gui/$(id -u)/local.rex-share`.
  Use `scripts/rex-share-install --stop` to stop it.
- Linux uses ~/.local/share/rexdrop and `scripts/rexdrop-linux-install`.
  Check `systemctl --user status rexdrop`. Each agent records connection status
  in connection.txt in its install folder. Rerun the installer after updates.

Build with `ios-release --team TEAM_ID RexDrop/RexDrop.xcodeproj "Release notes"`.
Check the IPA with `python3 RexDrop/verify-pairing.py path/to/app.ipa`.
Run `scripts/rexdrop-pair` on the Mac to get a single-use code valid for
30 minutes. Enter it once in RexDrop. In Photos or Files use Share → Rex →
session. Add Rex to Favorites under More → Edit. Search by host or session.

Agents publish active Codex panes and collect transfers every five seconds.
The extension accepts up to 20 files under 256 MiB combined. The relay
acknowledges queueing. The agent acknowledges receipt after the local files
are in ~/.local/share/rex-files/drops/<pane key>/<transfer ID>. It pastes
only a local path into a verified empty prompt and never presses Enter.
Files stay on the destination until removed manually. Run
`python3 -B tests/rexdrop.py` for routing, malformed input and retry coverage.
