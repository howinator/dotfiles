# How these dotfiles work

- **Two repos, layered.** This repo is public and is used on every machine. A
  private repo, `~/dotfiles-work`, adds work-only config on the work laptop.
  Anything that only one machine needs goes in a `*.machine.json` layer or a
  gitignored file, never here.
- **Stow, no folding.** `stow .` links configuration files into `$HOME`
  (`.stowrc` sets `--no-folding`). Folders such as `~/.config` and `~/.local`
  are real folders, so tool data and secrets stay out of the repo.
- **Claude Code is built, not linked.** `claude-config-build` merges
  `~/.claude/{settings,mcp}.{base,work,machine}.json` into
  `~/.claude/settings.json` and the `mcpServers` key of `~/.claude.json`.
  It stops if Claude Code changed those files since the last build.
- **Shell and Codex.** `.zshrc` sources `~/.shell-work.bash` when it exists.
  Codex's `config.toml` lives in `dotfiles-work`; `hooks.json` lives here.
- **Secrets** live in `~/.shell/secrets.bash` and other gitignored files.

# Continuous integration

PRs, pushes to main and manual runs start four jobs in parallel. New
commits to the same PR cancel its previous run. Run from the repo root
to reproduce each job.

- **check** runs `bash .github/check` for workflow and shell linting, JSON,
  Python and Lua checks, Rust formatting, Clippy, negative compilation
  tests and the tool installer.
- **contracts** runs `REX_TEST_PARALLEL=1 tests/rex-suite contracts` for
  locked Cargo tests, native CLI, usage, Lua, RexDrop, inventory and
  release installation tests.
- **projects** runs `REX_TEST_PARALLEL=1 tests/rex-suite projects` to split
  the Rex project tests across three processes with isolated homes.
- **macos** runs `bash .github/macos` for native Rust tests, worktree helper
  formatting, APFS cloning and unsigned RexDrop app and extension builds.

Run `tests/rex-suite` for both Rex groups sequentially. The Linux jobs
need Rust 1.89+ with rustfmt and Clippy, Go, Git, Python 3.12+, uv, GNU Stow,
jq, fzf, lsof, Zsh, LuaJIT, ShellCheck, shfmt 3.12.0 and actionlint 1.7.9.
The macOS job needs APFS, Rust with rustfmt and Xcode with the iOS SDK.
CI caches Cargo dependencies per job and the linter binaries by version.

Leave the Actions repository variable `ARC_RUNNER` unset for GitHub-hosted CI.
To opt in, provision a private or isolated, disposable Linux runner with
the check tools above and set `ARC_RUNNER` to its scale set name. Only pushes
and manual runs on main use it. PRs and Apple builds stay on GitHub-hosted
runners. A public fork can change workflow files, so never attach a runner
with registry credentials or private network access to this public repo.

# Setup
1. Clone the repo
2. Create a `~/.shell/secrets.bash` file
3. Create a GPG key and get the signing key
4. Create a `~/.gitconfig.local` file
  a. Add the following to .gitconfig.local
```
[user]
	signingkey = [KEY_ID]
```
5. Run `brew bundle install --file=Brewfile`
6. Run `scripts/dotfiles-tools install` from the checkout. This builds the supported native tools and installs them in `~/.local/bin`.
7. Run `stow .` (and `stow .` in `~/dotfiles-work` on the work laptop)
8. Run `claude-config-build`

# Building and updating native tools

Use [dotfiles-tools](tools/README.md) for Rust and Go programs. After a
fast-forward pull, run `scripts/dotfiles-tools update` and `stow .` from
the checkout. For a local Codex hooks file, follow the [Rex upgrade steps](rex-tools/README.md#upgrades-and-activation) first. Tools never compile during shell startup or on a keypress.
Use `scripts/dotfiles-tools dev NAME ARGS...` in a worktree to run a
debug build without replacing the installed executable.

# Basic nav
- ^R will open recent commands in fzf
- cd ^p will cycle through 
- ^P or ^N will cycle through previous commands of the same type

# fzf
- cd <TAB> will open fzf
- kill -9 <TAB> will fzf
- unalias <TAB>
- `frg` will use rg to fuzzy find files that have string then open editor to that position

# Git
- ^GH = fzf git commits
- ^GB to checkout a branch

# bat
- To show themes for bat, run `show-bat-themes $file" with $file optional
- To install bat themes, first do `mkdir -p $(bat --config-dir)/themes`
  - Then `cd` into that dir and install
  - Then do `bat cache --build`
  - Finally, edit `export BAT_THEME=<whatever>` in variables

# Theme
- I am currently using Catpuccin Mocha

# Resources
- Lots of youtube videos and this [repo](https://github.com/johnalanwoods/maintained-modern-unix)


# Copy-on-write worktrees on macOS

Build the Git subcommand once from the dotfiles checkout, then reload your shell.

```sh
scripts/dotfiles-tools install git-cow-worktree
```

Use `gwt feature/name` to create or revisit a worktree. The shell, `tmuxwt`,
and Rex (`rexwt` or Ctrl+Space then g) use `git cow-worktree` when installed
and fall back to native Git when it is missing. `cowgwt` still calls `gwt`.
The standalone command
`git cow-worktree feature/name` creates the same path without changing
directories or applying local setup. Existing local branches use their own
tip. New branches start at the current HEAD unless you supply a starting
point with `git cow-worktree feature/name <ref>`.

Rex project launches resolve the selected base (normally `origin/main`) to
a commit and pass it to `gwt <branch> --new <commit>`. The new branch has
no upstream. This path skips the local Claude settings link and tmux hook
copy. Reopening an existing task keeps its checkout and edits intact.
Rebuild the helper after upgrading. Older helpers use native Git for explicit
bases.

For a Bash-based Rex host, run `scripts/rex-worktree-install user@host`
from this checkout or use `--local` on the Bash host. It installs
Ctrl+Space then g to start a worktree and Ctrl+Space then Shift+X to
review and confirm cleanup. It reloads Rex when files change. Run it again after changes or a
host rebuild. The host needs Bash, Git, uuidgen, jq, Rex and Codex.
Use the shortcut inside a Git checkout in a remote Rex session.

On APFS, unchanged regular files of at least 16 KiB can share storage until
edited. Git checks out smaller files, changed paths, symlinks and failed clones.
Git also writes files with checkout attributes in either tree, including line
endings, filters, encoding and ident expansion. With `core.autocrlf` enabled,
Git writes all files.
Different volumes, unsupported filesystems, sparse checkouts and post-checkout
hooks use normal Git worktree creation. Only tracked source files are eligible.
Ignored files such as secrets and Cargo `target/` directories stay behind.
Each worktree still pays for its own independently generated build output.
The first Git status refresh hashes cloned files. Creation favors large files
on the same volume and can be slower than native Git for small repos.

# Rex projects

The [Rex tools guide](rex-tools/README.md) covers installation, local
development, compatibility tests and rollback. The commands and screens
run in Rust. Rex runs its event callbacks and session index in Lua.

Start with Ctrl+Space then g as usual. From the task's checkout, press
Ctrl+Space then Shift+N to add a sibling or Shift+O to open Overview.
The first use asks for a project name and optional context. The original
tab, worktree and Codex conversation stay in place. Each new task gets
a separate branch, worktree, Codex thread and shell. Ordinary shell tabs
stay outside the task list. Each task can have its own tags.

Overview shares its selection across devices. Ctrl+Space then Shift+O,
Esc, Enter and task launches navigate only the app that sent the action.
Clients without Back return to their own previous project tab when
available. If the initiating app disconnects during launch, the new tab
stays available for manual selection. With multiple apps attached, set
`REX_CLIENT` to the app ID from `rex client ls` for direct CLI launches.
After updating the keybindings, reopen any running Overview once.

Project tabs show their position in the tab bar. Alt+1 through Alt+9 jump
to the first nine positions. Overview and shell tabs count too. Task tabs
hidden by project or global tag filters move to the end and show 🙈.
Each group keeps its relative order. Clearing a filter removes the marker
once no other filter applies. Tab numbers follow the current order.

To jump to tab 12, press **Alt+0**, release Alt, type **12** and press
**Enter**. For session 12, press **Ctrl+Space**, release, press **0**, then
type **12** and press **Enter**. Ctrl+Space then 1–9 still jumps immediately
by sidebar number. Both pickers preview the destination as you type.
Backspace edits and Esc cancels. A missing number keeps the picker open.
If the number now points somewhere else, check the new preview and press
Enter again to jump.

Press **Ctrl+Space w** to search all sessions and open tabs with fzf.
Each session has its own row. Tab rows show the session and tab numbers
together, so `12.3` means session 12, tab 3. Search by number, session
name or tab title, then press Enter to jump on this device or Esc to cancel.
**Ctrl+Space s** keeps the native session switcher.

Task names come from the prompt, with a numeric suffix for duplicates.
The tab follows the verified Codex title once available. Manual tab names
take priority. Dependency references and branch names remain stable.

Task tabs show one work status at a time. ❓ (input needed) or 🔴 (agent
error) takes priority over the PR badge. The lead crown, hidden marker
and focused app icon are independent of work status. Rex shows
animated dots while working and unread activity on the tab icon. Session labels still
use 💬 for unread replies. Press Ctrl+Space m to acknowledge the current
tab in the session summary, Home and Overview.

Automatically named task tabs show the number of the most recently opened
PR that is still open, including drafts. Shared labels use plain `(123)` by
default, even if the preview font is installed. To put the PR above the
separator dot, [opt into Rex Stack](tools/rex-stack/README.md#enable-stacked-tab-labels)
on the index host after installing the font on every viewing client.
The linked Linear issue number fills the lower row, falling back to the
optional task field `ticket_number`. Leader+W searches either stacked number. The work
emoji stays separate.
The lead shows 👑 and its own open PR number without a PR status icon.
Manual titles stay intact.

The PR icon on task tabs summarizes the latest PR snapshot. 👀 marks an
active Rex review (v, confirmed M or confirmed A), even if an open PR on the tab
has failed checks, requested changes or a merge conflict.
When the review ends, the badge returns to the latest snapshot, even
while auto-merge waits for a fix or CI. 🟡 means
a non-draft PR is blocked or waiting for checks, review, or GitHub
to calculate mergeability. Otherwise ⚪ marks a draft and 🟢 means every
open PR is ready to merge. When GitHub is still calculating mergeability
for otherwise ready PRs, Rex waits two seconds and checks those PRs once
more before updating the badges.
🟣 requires at least one PR and all tracked PRs merged. Stale snapshots
and newly tracked PRs awaiting their first refresh hide both the PR number and icon.
Older snapshots without an aggregate status gain one on the next refresh.
Home and Overview resolve the installed `rex-tools attention` writer on each poll.
When upgrading from a version that kept using a previous checkout, reopen
Home and Overview once and press r in Overview to rebuild the snapshots.
Home, Overview and the P list use the same PR status rules. The glyphs
and permitted tab prefixes live in `.config/rex/status-icons.txt`.

Only the original task or its designated lead can use `rex-project rename NAME`
from a task. The session index restores the project label after direct
session renames. The Codex PreToolUse hook also rejects ordinary Rex
session rename commands from other project tabs. If your hooks file is
a local copy, merge that hook alongside your existing hooks.

In Home, press Space on a project to see its tasks. Enter opens Overview
on a project or jumps to the selected task. Search and the dashboard
include individual tasks. Ctrl+Space then Tab cycles through tasks needing
attention, including siblings. Use `cheat rex` for the full key list.

Every task launch identifies the project and task in the prompt and points
to the `rex-project` skill for coordination. SessionStart supplies the same
notice on resume and skips it for a fresh reserved launch. The
UserPromptSubmit hook reminds an existing agent once after promotion or import on its next user turn. Merge both hook entries
if you maintain a machine-specific Codex hooks file.

## Tags and visibility

In Home’s Sessions panel or the dashboard, press **Ctrl+G** on a standalone
session, project or task. Enter adds or removes a listed tag. Type a new
name and press Ctrl+Y to add it, or enter several separated by commas.
Choose **Clear tags** to remove the selection’s own tags. Expand a project
with Space in Home to tag just one task.

Existing groups become the first tag automatically. Rex uses the first
session tag for its sidebar badge and order, with Backburner last.
Home and the dashboard start in attention order. Ctrl+T groups by tag,
preserving attention order inside each tag. Press it again to return.
Tasks inherit project tags for filtering and search. Editing a task
leaves its project and siblings alone.

- **Global** — Press **H** on Home’s Sessions panel or **Ctrl+V** there
  or in the dashboard. Hide a tag across all sessions, projects and tasks.
  Choose **Reset filters** to clear global filters.
- **Project** — Press **#** in Overview to edit the selected task’s tags in place.
  Use ↑/↓ and Enter to toggle a tag. Type to filter, then choose **+ Create**
  and press Enter to add one or more comma-separated names. Changes save
  immediately. Esc returns to the board. **H** controls visibility in this project
  alone. **Reset filters** here leaves global filters in place. H also
  links to Global filters when one is active.
- **Search** — Type in the dashboard or press / in Home to find hidden work
  by name or tag. Opening a match leaves filters in place.

Overview keeps tasks with hidden tags selectable and marks them 🙈.
They keep their place when they need you. Hidden routine work sits
below visible routine work. Finished tasks stay at the bottom.

For example, tag a task `Docs, Backburner`. Hide Backburner globally and
the task disappears from Home and the dashboard while its project stays
visible. If Docs is also hidden in that project, restoring Backburner alone
leaves the task marked 🙈 in Overview.
Tag the project itself with Backburner to hide its entire tree instead.

**Backburner never mutes notifications.** Hidden work still contributes to
attention counts, PR alerts and Ctrl+Space Tab. Filters persist locally
and affect Home, the dashboard and Overview. Agents keep running. The
native sidebar and tab strip remain visible and Alt+1 through Alt+9 still
follow Rex’s full window order.

## How Rex sorts work

Lists that help you decide what to do next share the following order.
A task takes the highest priority of its agent and open PRs. For example,
a week-old question still comes before a failed check from a minute ago.

| Priority | Example | Next action |
| --- | --- | --- |
| 1 | Agent waiting for input | Open the task and answer |
| 2 | Agent error, CI failure, conflict or uncertain merge | Inspect the failure or verify the merge on GitHub |
| 3 | Changes requested or branch behind | Revise the PR or update its base |
| 4 | Review requested | Review the PR or press **v** for independent review |
| 5 | Verified merge readiness | Inspect the PR or use **M** to confirm review and merge |
| 6 | Unread result | Read the agent’s reply |
| 7 | Agent working, pending CI, dependency wait, draft, idle or planned task | Wait or inspect the blocker |
| 8 | Finished, cancelled or closed task, merged or closed PR | Browse history |

A required base update or requested review stays actionable while CI runs.
A current non-draft PR marked behind still shows **Update base** when
another field is missing. If a partial lookup omits the base status,
Rex keeps the latest explicit result on that commit. A newer clean
status clears the action even during a partial refresh. A new commit
or a close ends the old signal. A stale snapshot requires a refresh.
A running Rex review counts as work in progress only for the matching PR
head. The 👀 badge identifies that reviewer. The action still shows
failed CI, conflicts, outstanding findings or a required base update.
A new push drops the old review badge. **Revise PR** survives
a cancelled or inconclusive review and a stale or partial GitHub refresh
when the commit SHA still matches. A new approval on that head clears
the local request. **Agent fixing** requires confirmed delivery of those
findings to the owner working on that same thread. Independent failures,
conflicts and review requests stay actionable while the owner works.
If the owner stops, the request resurfaces. The cached **Ctrl+Space P**
shortcut skips live owner inspection, so it keeps **Revise PR** visible.
Open Overview to check whether the owner is already fixing it.

Stale or incomplete GitHub data cannot establish merge readiness. If Rex is unsure
whether a merge went through, **Verify merge** takes priority over later
reviews. Native tabs show 🟡 and the sidebar says **verify merge**.
Check GitHub before retrying. The daemon records a check for each attempt
in the project registry. A different head, a newer snapshot or an agent
starting work cannot dismiss the warning. A confirmed merge ends the
PR’s outstanding warnings.
An unresolved merge takes precedence over another PR’s active review on
the same tab or elsewhere in the project summary. A later uncertain
attempt on the same commit still needs verification.

Before the first registry update after an upgrade, native tabs and the
sidebar keep a warning visible if missing or tied review timestamps leave
the verdict order unclear. The next registry write publishes the recorded
order, so a later approval can clear earlier findings.

The review report keeps the original outcome after the live warning clears.

Within a priority, the newest activity comes first. Rex uses the pane
timestamp for questions and results, GitHub and matching review events
for PR actions, and task events such as a launch or update for routine
work. Polling leaves these times alone. Older records without dates use
stable ties. The selected task or PR follows its ID or URL through refreshes.
Overview shows each task’s actual sidebar number and uses tab order to
break ties. Inactive tasks appear last in gray with a hollow circle.

### Where the order applies

| Surface | What to expect |
| --- | --- |
| Overview, project details and claim picker | Same task order, limited to eligible choices in the picker. Numbers always refer to the actual tabs. |
| `rex-project status`, `--compact` and `--active` | Same priorities and hidden markers. Active omits inactive work. Exact ties keep registry order. |
| Home and dashboard | A project inherits its most urgent action. Home keeps expanded tasks under their parent. Dashboard and search rank matching rows together. Ctrl+T explicitly groups by tag. |
| Overview PR preview, **P**, PR pickers and close screen | Rank the available PRs within the selected scope. Overview and PR pickers keep Graphite parents before children. The close screen uses cached evidence. History stays separate or follows open PRs. |
| Native sidebar and tabs | Keep the sidebar's tag groups and physical tab order. Tabs with hidden tags move to the end, keeping their relative order. |
| Ctrl+Space Tab | Cycle through waiting agents, errors, PR alerts and unread results. Equal priorities cycle forward in sidebar and tab order so repeated presses reach every match. |
| Ctrl+Space b, activity and review history | The newest-PR shortcut uses creation time. Event logs and review timelines keep chronological order. |
| Numbered dependency options and repository lists | Keep stable option numbers, pins and recent repositories. |

**Hidden tags affect visibility first.** Home and the dashboard omit hidden
rows until you search. A visible project still reflects a hidden child's
question. Overview and project status keep hidden work visible with 🙈.
In project PR lists each hidden owner gets 🙈. If every owner is hidden,
a routine PR follows visible routine PRs. A shared PR with a visible owner
stays in the visible group. Hidden questions and actionable PRs compete
normally on urgency and activity. Hiding a tag never acknowledges a reply.

## Planning and coordination

Use j/k or Up/Down to select a task. Finishing with x selects the next
task in the original list, or the previous task if you were on the last row.
Long cells in the selected row scroll automatically after a short pause.
Left/Right take manual control until you change rows. The PRs column keeps
its width as you scroll and shows up to three PRs per task, with `+N` for
the rest. Press P for the full list. PRs from other repositories include
`(owner/repo)`. Purple means merged,
white means draft even with failed checks, green means verified ready and
yellow means blocked or waiting. Closed PRs and missing readiness data
are gray. A gray list with ~ marks stale data.
Press ? for actions
available for that task and project. Esc returns to the list.
Press a to plan or E to edit an unstarted task’s prompt and Git base.
Enter immediately starts an unclaimed plan with its saved settings once
its prerequisites are met. On a live task, Enter jumps to its tab. On a
previously started task with no live tab, Enter asks before starting a
fresh Codex thread. Press A to launch several tasks by name.
In Overview, n opens a task editor over the board. Use the arrows to
edit wrapped text. Switch Rex tabs and return to the same draft and cursor.
The draft stays in memory until you submit it, press Esc or close Overview.
Enter launches in the project repository with no prerequisites. With a,
the same editor saves a plan instead. After typing the task, press Tab
for options. PgUp and PgDn browse longer task lists. Esc from options
returns to the draft.

Ctrl+Space then Shift+N also starts a task from a separate prompt.
Type `/advanced` at the task prompt, optionally followed by the task text,
to choose another checkout, Git base or dependencies. Select a numbered
task as the base or type a Git ref. At the last prompt, press Enter to
launch immediately or enter task numbers or names to wait for. Invalid
entries retry that field and preserve your draft. The CLI also accepts
`rex-project new --advanced`. The base defaults to the local origin/main ref,
then origin/HEAD or HEAD. Fetch first if needed. Supply an integration
branch or @task to start at another task's committed tip. Explicit bases
use native Git through gwt. Waiting for a prerequisite is independent of
the Git base. Launch stacked plans before cleaning up their base.

### Task dependencies

Press **T** beside **P** in Overview to expand Tasks. The list keeps
Overview’s order and aligns each title with its status. Select a task with
**j/k** to see its dependency diagram. Read left to right. In
`Design → [API] → UI`, API waits for Design and UI waits for API. Each
branch gets a row. The heading counts plans that would become unblocked
if you finished the selected task now.

Use **↑/↓** to inspect a related task and **→** to follow it. **Esc**
returns to Overview with that task selected. Enter opens or starts the
task as usual and shows the blockers when a start would fail.

- **b Blocked by** picks a prerequisite for the selected task.
- **B Blocks** picks a downstream task that must wait for the selected task.

Type to filter by task title, name or ID, or by issue title or ID when
present locally. **↑/↓** moves through matches, **Ctrl+U** clears the
query and **Esc** cancels. **Enter** adds a finish dependency or removes
a checked link. **Ctrl+R** adds a ready handoff or switches the selected
link between ready and finish. Other links keep their current rules.

For bulk edits or to repair a missing prerequisite, press **e** to replace
the direct list on an unfinished task. Give space-separated names, prefix
an early handoff with `ready:`, use `-` to clear all or leave the input
blank to cancel. At creation, use Tab for options or `/advanced` and
supply names or numbers at the last prompt.

A new `--after` edge requires **Finish task** or **Complete claimed plan**.
Closing a tab, marking ready, claiming, cancelling and detaching do not
count. A reopened prerequisite blocks future starts again. Editing a
running task does not interrupt its agent. Every new launch, restart and
ordinary claim checks the whole chain, even through an intermediate task
that started with an override. A cancelled prerequisite needs an edit.
Dependencies do not imply a merged PR or choose a Git base.

Use `--after ready:api` when R or `rex-project ready` should also suffice.
Existing projects retain this behavior for old edges, including a ready
task that was detached. Replacing the list explicitly sets the policy
for every supplied edge. A finish requirement prevents detaching the
prerequisite while an unfinished plan directly needs it.

For a deliberate exception, **!** shows the blockers and asks to launch
only the selected task. The CLI equivalents are `rex-project launch TASK
--override` and `rex-project claim TASK --override`. The exception is
visible in status, activity and dependency details. It preserves edges
and completion state, and does not authorize a later restart or claim.

#### Walkthrough with the Rust migration

In a disposable project, plan two follow-ups that share the migration.
Inspect or replace the direct list with `deps`.

```sh
rex-project plan rust "Rewrite the CLI in Rust"
rex-project plan domain "Type the domain model" --after rust
rex-project plan ratatui "Migrate terminal views" --after rust
rex-project plan cleanup "Remove old adapters" --after domain --after ratatui
rex-project deps cleanup
rex-project deps cleanup --after domain --after ready:ratatui
rex-project deps cleanup --clear
rex-project deps cleanup --after domain --after ratatui
rex-project claim-tree cleanup
rex-project complete rust
rex-project status
```

Initially Rust unlocks two plans. After completing it, the owner can
work on domain and Ratatui in either order, complete each explicitly,
then work on cleanup. **Y** in Overview or expanded Tasks assigns the
same tree to an existing task. From the CLI the current task owns it.
This reserves plans together and reports the order. It does not send
a prompt, create worktrees or start new agents. Inspect each prompt and
repository with `show`. Only work on plans listed as **Can start**.

Shared prerequisites are reserved once. Already satisfied prerequisites
are skipped and the same owner's existing claims are retained. A competing
claim, started prerequisite or incompatible stacked base rejects the entire
reservation under the project lock. Complete only delivered plans. Release
unfinished ones individually or rerun `claim-tree` to resume after partial
completion. Later dependency edits change the blockers without automatically
claiming or releasing other work.

If an existing task covers a plan, select the plan in Overview and press
C to choose its owner. Or run `rex-project claim PLAN` from the owning
tab. The plan must be unstarted with its prerequisites satisfied. Claims
can span repositories. They create no branch, worktree or agent, so point
stacked plans at an existing branch before claiming their base.

Overview, activity, `status`, `brief` and `show PLAN` identify the owner.
Codex sees the latest change at startup or on the next user prompt. A
claimed plan cannot be launched, revised with E, cancelled or claimed by another
task. Use `rex-project complete PLAN` (F in Overview) to finish the plan
and unblock dependents, or `rex-project release PLAN` (C) to return it to
planning. Run these commands from the owning task. Closing only the tab
keeps claims. Detaching the owner releases unfinished claims.

Use the smallest query that answers the question.

| Command | Result |
| --- | --- |
| `rex-project claims --mine` | Outstanding plan names owned by the current task. Run inside its tab. |
| `rex-project status --active` | Short rows for running tasks, claimed plans, waiting plans and available plans, including hidden work. |
| `rex-project status --compact` | Short rows for every task, including closed, completed and cancelled work. |
| `rex-project status` or `rex-project tasks` | Full rows with branches, updates and unstarted task prompts. |

Both short views keep the lead marker, stable task name, unread decision
indicator, state, claimant or blockers and a short PR summary. Use
`rex-project show TASK` for one task's details.

In a project's Codex or Claude Code composer, press **Ctrl+Space @**
(Shift+2) to insert a task reference. Search by tab title or stable name.
Each row shows the task state and lists the stable name when it differs
from the title. Check the selected reference in the preview. Enter pastes
`[rex-task:ID]` at the cursor and Esc cancels. Ordinary `@` still belongs
to the client. The picker never submits the draft or contacts the task.

Resolve the ID with `rex-project show ID` in the same project. A reference
grants no authority to send a message. If the picker can't recognize the
composer, close any open menus and retry with the prompt visible.

Before reporting completion, run `rex-project claims --mine`. Compare each
owned plan with delivered work and run `rex-project complete PLAN` for each
fulfilled plan. If claims changed, repeat the same query. Report completed
and remaining claims. PR history never determines completion.

The Planned status appears in yellow. A yellow task name with ◆ marks an
agent that needs your input. The selected task’s details
show whether its agent has unread project decisions.

### Linear issues in Overview

Linear is optional. Local projects need no credentials and make no Linear
requests until you use a Linear action. Rex uses curl and a personal Linear
API key stored in the host keyring. Give the key read access to the teams
you want to browse. Creating issues also requires permission to create them.
Use the prompt so the key stays out of your command history.

```sh
# macOS
security add-generic-password -U -a "$USER" -s rex-linear -w

# Linux with libsecret
secret-tool store --label='Rex Linear' service rex-linear
```

Press **i** in Overview to browse issues from your teams, ordered by
recent updates. **I** chooses a single Linear project for both browsing and
issue creation. Pick **My teams** to clear that filter. Changing the filter
preserves linked tasks. The first saved scope or link pins the workspace.

* **/** searches by title or issue key. Submit an empty search to clear it.
  **m** toggles your assignments. **PgDn** loads the next 50 results.
  **?** opens the action list. Esc returns without losing your selections.
  A check marks selected issues and ↗ marks linked ones. Narrow terminals
  keep the status symbol in each row and show the full status and assignee
  in the detail panel, alongside priority, cycle and a description preview.
* **Space** selects rows, **a** selects all loaded unlinked rows or clears
  the selection. **p** pulls the selection or current issue into local plans.
  Rex copies titles into plan prompts visible in project context. Description
  previews stay in memory while browsing. Rex never imports comments.
  Review the prompt with **E** before launching with **Enter**. Pulling starts
  no agents or worktrees.
* **l** links the highlighted issue to the task selected before opening the
  browser. Each issue can have one linked task per Rex project, including
  finished work. **Enter** jumps to that task in Overview. **Esc** returns.
* **o** opens the issue on the host from either view. In Overview, **U**
  removes the local link, preserving the task, imported text and issue.
* In Overview, **Y** pushes an unlinked task. Choose a team, edit the title,
  optionally type a description and review the exact text before confirming
  with **y**. Rex never sends the implementation prompt automatically.
  After an uncertain result, check Linear and press **Y** to look up the
  original issue before deciding whether to retry with the same ID.

Linked tasks show ◩ and the issue key in Overview, expanded Home sessions
and `rex-project tasks`. Selected details in Overview mirror Linear's
workflow status, assignee and team. Overview refreshes linked issues every
three minutes and on **r**, including issues outside the current filter.
The private project registry keeps the last snapshot for offline use.
A tilde marks older data. A missing issue on a successful refresh shows
as unavailable. Linear status changes, including Done, Canceled and Duplicate,
never change local readiness, prerequisites, claims or task completion.
PR merges follow the normal Linear workspace automations. Rex only writes
to Linear when you explicitly create an issue.

### Project pull requests

Overview shows up to ten open PRs at a time in attention order. Overview and
**P** share a table with PR status, next action, title and owning task, checks and review.
On narrow screens, checks and review move below the task when space allows.

Press **Tab** to focus the cached list. Use j/k
or arrows to scroll through all open PRs, Enter to open one, **v** to
request review, **M** for one local merge attempt, **A** for bounded auto-merge
or **m** for GitHub approval and CI. Tab or Esc returns
to tasks. **P** opens all project PRs and keeps the focused PR selected.
In either PR view, press **t** to jump to the owning task tab on your device.
If several owners have open tabs, choose one from the picker. Closed tabs
stay closed. From tasks, **p** opens the selected task’s PRs.
The project list starts with active PRs, including drafts, and opens history
when all PRs are merged or closed. Tab switches views. Use j/k or arrows
to select a PR, Enter to open it, r to refresh and Esc to return.
The project sidebar, PR picker and project rows in Home and the dashboard
count a shared PR once. When owners have different snapshots, Rex prefers
a known state, then fresh data, then the most recent GitHub lookup.
Branch discovery and PR details keep their original lookup times across
cache hits. The same lookup order applies across refreshes and tasks.
Replaying a cached close by URL cannot undo a newer reopen.
A newer branch lookup can change draft status or show that
a PR reopened. Rex reuses older checks only when the branch lookup
confirms the same head commit, base commit and base branch. Missing
or conflicting live tips keep the PR open and show **Refresh PR** unless
a stronger warning applies. A contradictory branch result also blocks
readiness when GitHub returns the branch and PR details in the same
request. A later complete, consistent lookup can restore readiness.
A close expires all checks and commit details from that lookup or earlier.
If GitHub reports both open and closed in one request, Rex shows the PR
as closed until a strictly later lookup reports it open.
Rex shows **Refresh PR** on a non-draft reopen until it has new
details. A branch lookup alone cannot verify a merge attempt. Remaining
ties keep the first owner in project order. A reopened PR returns to the open
list even if its head SHA is missing. The latest explicit draft flag since
the last close applies across commits. A partial response that omits
the flag leaves its value and lookup time unchanged. Only a complete
current response can show **Merge ready**.
A partial response never borrows a missing SHA or passing checks.
Explicit failures, conflicts, change requests and review requests still
need action when another field is missing. A pending review comes before
waiting for CI unless an agent is already reviewing it.

Across refreshes and owners, Rex keeps the latest evidence for each
signal on the same commit. A complete clean result clears GitHub alerts.
A changed commit or closed PR ends that history, even if the same SHA
returns later. Rex remembers the last observed close after reopening so
other tasks’ older snapshots cannot revive those alerts.
If the SHA is missing, Rex can still show local findings
for the last known commit. Republishing cached evidence preserves its
original lookup time. If separate tasks hold a retained copy and the
original observation, either task order gives the same result. The PR
table and footer label retained checks and review results **Last known**
when those results drive the action.

Each **Verify merge** attempt needs its own recorded result from a
GitHub lookup started after that attempt. A settled warning stays cleared
through partial or stale refreshes. Merge readiness still requires fresh
evidence. The supervisor independently verifies the merge requirements.

Expanded tasks show their own snapshots.
Older snapshots without lookup times use refresh time for snapshot selection
only. Activity determines recency in the list.

The same PR can list multiple owners. Task history survives branch changes
and worktree removal. Project activity includes dated GitHub events when
available. Newly tracked URLs appear while checks load.

**Ctrl+Space Shift+P** opens the project PR list in a centered popover on any project tab,
including the lead. Within the same priority and visibility group, the
current task’s open PRs come first. A failing check on a sibling PR still
beats a local draft. Shared PRs appear once. The
shortcut always starts on Open, even when empty. Tab switches to merged
and closed history and back, remembering the selected PR in each list.
The same review actions work here and keep the list open. Press Esc, q or
uppercase P to close the list and return to the pane that opened it.
Standalone sessions keep the searchable picker for the current tab.

Ctrl+Space b opens the newest open PR by creation time for the current task,
or for the whole project from Overview. Stale results use the picker so you
can choose explicitly.

### Repository settings

On the host running Rex, use `rex-tools settings` to inspect the current
checkout or `rex-tools settings example/app` for a particular GitHub repo.
The output shows the source, effective reviewer and workflow, and both the
requested and effective label style. Outside a recognized checkout you see
the host defaults. To change settings, run

```sh
rex-tools settings --init
${EDITOR:-vi} ~/.config/rex-local/settings.json
rex-tools settings
```

**Migration.** Until the private file exists, Rex reads the local
`~/.local/state/rex-projects/repositories.json` and
`~/.local/state/rex-attention/stacked-numbers`. Only an exact first line
of `enabled` opts in. `disabled`, an absent file or any other text means
plain labels. A legacy marker may link to a regular file under the host
user’s home. A broken, external or unreadable marker leaves labels plain
and does not prevent repository lookup. The private settings file and
legacy repository file must be regular files with no linked directories
below home. This also applies when creating the new file.

`--init` imports both choices and all repository entries
once, using mode 0600. It leaves the originals intact and never replaces
an existing file. The new file takes precedence as a whole. Omitted fields
use built-in defaults. Removing the file restores legacy behavior.

Keep this file outside Stow and version control. This example sets up
one Graphite repository and keeps plain labels everywhere.

```json
{
  "stacked_numbers": false,
  "repositories": {
    "example/app": {
      "workflow": "graphite",
      "trunk": "develop",
      "provider": "claude",
      "model": "opus"
    }
  }
}
```

**Host scope.** Only set `stacked_numbers` to `true` after verifying
[Rex Stack on every viewing device](tools/rex-stack/README.md#enable-stacked-tab-labels).
Session labels are shared. The index host checks its own font for the
v1.4 separator glyphs and cannot check remote clients. A missing helper,
invalid configuration or incompatible font leaves labels plain. Lua asks
the installed Rust helper on the next full project status refresh. Focus
changes alone preserve existing labels. No reload is needed for settings
edits. Install the matching CLI and Lua together when upgrading.

**Repository scope.** Only the four fields shown inside `example/app`
can vary by repository. The built-in reviewer and workflow apply to
unlisted repositories so changing one repo never authorizes a new provider
for others. Reopen task drafts and refresh PRs after editing. Invalid
settings block new review requests until corrected.

- Adding a local entry authorizes that workflow and sending review context
  to that provider. Check the provider's data policy first. Use your CLI's
  own sign-in. Keep credentials, private repository names and test plans
  out of dotfiles. Rex ignores checkout configuration. To adopt proposed
  settings, inspect them and copy only the approved fields into the regular
  local file. Symlinked settings and unknown fields are rejected.
- Use lowercase GitHub `owner/repository` keys. Task creation resolves the
  primary checkout's origin, so linked worktrees share settings. Reviews use
  the selected PR URL, even for a PR tracked by multiple tasks. The lead's
  repository supplies no overrides. An explicit base or `--base @task` wins
  over `origin/<trunk>`. In Advanced, you can select a local branch or
  started task even before fetching the configured trunk. Accepting the
  default requires that ref locally. Plans keep their saved base. Without a configured
  trunk, GitHub tasks try `origin/main`, `origin/HEAD`, then `HEAD`.
- Defaults are `github` and `codex` with `gpt-6.2-sol`. Claude defaults to
  `opus`. The task draft, PR list, preview and **M** confirmation identify
  the reviewer and workflow. Jobs retain their settings. Changed settings
  require a fresh request. A provider failure never switches providers.
  See [background reviews](#background-reviews) for trusted test plans.

**Other local preferences and state.** Keep these separate when migrating.

| Data | Where to manage it |
| --- | --- |
| Executable supervisor test plans | [Background reviews](#background-reviews) and local `review-tests.json`. These require separate authorization. |
| Home pins and hidden repos | Home `*` and **x**. `rex-attention/home.json` also holds recent launches. |
| Tags and visibility | **Ctrl-G** and **Ctrl-V**, Overview **t** and **H**. Session groups, hidden tags and project labels stay with the local index. |
| Appearance, keys and shared status icons | Rex settings and the stowed Rex Lua configuration and icon table. |
| Project membership, plans, review jobs, tracked URLs and read markers | Local working state under `~/.local/state/rex-projects` and `rex-attention`. Preserve these across upgrades. |
| PR snapshots, GraphQL cache, refresh locks and pending markers | Managed by Rex. Use the dashboard refresh to update PR data. |

**Graphite stacks**

Initialize Graphite in the primary checkout and sync the trunk (default
`main`). Start the bottom task there. For a child choose the parent task
as its advanced base or use `rex-project plan child "Implement" --base @parent`.
`--after` controls launch readiness independently. Rex requires a matching
local parent branch and uses [gt track --parent](https://graphite.com/docs/command-reference)
on the new branch. Fix tracking errors and retry launch to reuse the checkout.

Submit from the bottom up. Coordinate before running `gt submit`, which
can also publish ancestors. The Codex hook tracks the GitHub and Graphite
PR links printed by [gt submit](https://graphite.com/docs/create-submit-prs)
in the invoking task. For submissions outside Codex, add missing links with
`rex-tools attention --track GITHUB_PR_URL` in the task and refresh with **r**.

Overview shows a task's linked PRs as `#41 → #42 → #43`. **P**, the **Tab**
preview and Leader+P put parents first. Each row identifies its target
(`→ main`, `↳ #41`, or `↳ branch ?` for a missing or ambiguous parent).
The selected PR shows its head and base branches. **v** can review a child
against its published parent. **M** retains the single-PR, trunk-only
local review and squash-merge flow.

**m** checks the selected PR and all ancestors through trunk. Selecting
#42 above includes #41 and #42, leaving #43 out. A missing parent,
mismatched revision or failed remote gate stops the operation. For a
matching task checkout Rex also checks Git ancestry, Graphite's trunk and
every tracked parent. Rex opens the selected PR's [Graphite page](https://graphite.com/docs/cli-quick-start)
for confirmation even if the checkout changes during validation.
Verify the current commits and stack range in Graphite before confirming.
Graphite owns the merge and any queue. Refresh to verify the result.
Rex never sends a series of GitHub squash merges for a stack.

After a parent advances or lands, coordinate with affected owners, then
[sync, restack and resubmit](https://graphite.com/docs/cheatsheet) as needed.
Check the updated PR targets and request fresh reviews. Rex never
automatically rewrites descendants, publishes siblings or transfers approval
between PRs.

**Claude Code reviews**

The independent lead and implementing agents still use Codex. Claude starts
a fresh safe-mode session outside the checkout, with tools and MCP disabled.
It receives the PR URL, exact revisions, text diff and prior handoff for that
PR. Lead conversation history stays in Codex.
Empty, binary, non-UTF-8 or oversized diffs (over 512 KB) require manual review.
Claude can approve by inspection without a local test plan.
The structured report uses the same **i** view
and verified owner delivery as Codex.

**c** resumes the saved Claude session with the original model and diff.
It reselects the tab while open. Close it before resuming if you switched
conversations. Claude chat carries no project task or merge grant. Only
Codex chat supports the explicit reminder syntax below.

### Remote approval and CI

Press **m** in either PR view to check GitHub without launching a local
reviewer or test runner. Each PR must have an approval on its current
head, a successful CI rollup for that commit, a clean merge state, no
outstanding review requests, no blocking reviews and no draft flag.
Missing CI or stale approvals block the action. The list shows cached
status until refresh. A fresh check always precedes the merge prompt.

For a standalone PR, **y** confirms one squash merge of the displayed
head. The worker rechecks GitHub before submitting. A change to the
head, base or settings invalidates the request. The live project lead
may own the PR because the approval comes from GitHub. A local review
can be absent, running or have requested changes. An active merge request
still blocks another merge. Use **v** for an optional local opinion and
**c** to chat with that reviewer. **M** keeps the independent local
review and repository-specific checks. No new setting is necessary.

### Background reviews

In Overview press **Tab** or **P**, select an open PR and press **v** for review only.
**M** requests a squash-merge after approval. Check the PR, lead, head
and base in the popover. Press **y** to authorize one attempt or **n** or
**Esc** to cancel. You can cancel while the lead and PR are being checked.
Wait for the revision to appear before pressing **y**. After **y** or **v**,
the **P** list returns to Tasks immediately and the **Tab** preview keeps
focus on the selected PR. **✓ Started** confirms launch for 1.2 seconds.
A failed request restores the PR list unless you navigated away.

**v** always starts a new review. **M** reuses the latest review if it was
an approved **v** for the same PR, base branch, repository settings, owner
tasks and independent lead assignment and conversation. A newer failed or
incomplete local review supersedes the approval. A remote **m** attempt
or a blocked **M** that skipped review leaves it available. **M** still
requires fresh merge checks for the current revision.

**Rebases and conflict resolution**

An exact head and base match needs no comparison. If either SHA changes,
Rex checks that the original base remains an ancestor of the current base.
The commits must keep their order, authors, author dates and messages.
Rewording a commit requires fresh review even if the files are identical.
With matching metadata, Rex accepts identical per-commit file changes.

When the PR moves onto a newer upstream commit, Rex also trusts the agent
to resolve conflicts only in files that both the approved PR and upstream
changed. Editing a file for the first time in the PR requires fresh review,
even when upstream changed it too. Fold resolutions into the original
commits with `git rebase --continue`. A new commit, even an
empty one, triggers review. So do changes to other files, merge commits
and missing evidence when Rex needs to compare revisions.

Rex cannot distinguish a conflict fix from other edits in the same
upstream-edited file. Press **v** for another review if needed. Press **i**
to see when Rex trusted a resolution and which review it used. **c** opens
the original conversation at the reviewed SHA.

When a Codex review is needed, Rex forks the verified main conversation of an independent lead
with `codex exec fork` (CLI 0.180.0). By default **v** and **M** use
`gpt-6.2-sol` at medium reasoning effort for the review fork.
You can keep using the lead or an existing `/btw` conversation.
The reviewer uses a disposable Git checkout and a workspace-write sandbox.
Hooks, plugins and apps are disabled. In every repository, reviewers inspect
the code for correctness, architecture, regressions and edge cases. They
may approve without running any commands. Run a test or linter only to
investigate a specific defect suspected from reading the code. Use the
smallest reproduction and describe the evidence and remaining uncertainty.
CI handles routine testing. A blocker or incomplete assessment prevents
approval regardless of CI results.
Up to ten reviews can run per project, one per PR. **M** checks both limits
before prompting and again when you confirm. If all slots are taken,
nothing is queued. Retry when a review finishes.

Press **i** in either PR list to open the report behind **Verify merge**
or outstanding local findings shown as **Revise PR**. Otherwise it opens
the latest report. **X** cancels the active review before merging starts.
From any project tab, `rex-project reviews` lists
requests, `rex-project reviews ID` shows a report and
`rex-project cancel-review ID` cancels an active review. Reports include
the revision, fork ID when available, findings, tests, feedback status
and merge outcome.

**Auto-merge for one PR**

Press **A** in either PR list and check the head, base and round limit
before pressing **y**. The default is six total rounds including the first.
Set `REX_AUTO_MERGE_ROUNDS` to 1–12 in Overview’s environment before
starting it. **M** still authorizes one attempt. Use **i** for progress,
the current blocker and receipts. **X** cancels the series before merge
submission. Cancellation cannot recall a delivered message or a GitHub request.

The grant covers one PR, one implementing conversation, the original
independent lead and the displayed base branch. Every **A** round uses
a fresh independent review with the confirmed repository settings, even
with a matching **v** approval. Graphite merges require the trunk as base.
Repository checks and live GitHub checks still apply. Advancing the same
base branch requires a fresh review except for the single verified conflict resolution explicitly allowed in the prompt. A different target branch, unexpected
head during review or changed assignment stops automation.

For requested changes or failed checks, read the report, reproduce the
failure and fix only confirmed PR defects. Test and push to that PR.
From the implementing task’s main pane, run
`rex-project review-ready ID $(git rev-parse HEAD)` with the report ID.
If the prompt never arrived, read the report directly and run
`rex-project ack-review ID` before `review-ready`. Rex accepts either a
verified receipt or the owner's acknowledgment for a fix request, including
a CI failure. A passing rerun on unchanged code can clear a CI failure
without clearing reviewer findings.
If a later verdict supersedes an unsent fix request, a planning reminder
can still arrive. That receipt cannot advance the round. Start a new round
with fresh confirmation after the old one stops.
Rex normally rejects previously seen heads, verifies the full SHA
against GitHub and checks again before queuing. An idle pane cannot advance
the series. Report ambiguous failures and environment issues to the lead.

**Resolve missed review feedback.** Overview and Project PRs show the PR,
owner, age, reason and next action for an undelivered fix request. Use
`rex-project reviews ID` for the cited report, including older reports
that the latest review has superseded. Use `rex-project reviews --pr NUMBER`
to check all owners and revisions. If submission is uncertain, inspect
the original conversation and never resend.

Verified receipt means the prompt reached the conversation. After reading
the report, each owner runs `rex-project ack-review ID` in the original
implementing pane. The lead can explicitly dismiss the report for all
owners with `rex-project dismiss-review ID` in the lead's main pane.
Dismissal stops a waiting fix round. Neither action changes the verdict
or approves a merge. Resolve outstanding reports on the same head before
deliberately requesting another **v**. A new head can be reviewed while
the earlier missed reports remain visible.

**Review coverage.** For nontrivial changes the reviewer traces producers,
stored state and affected views. Simple reviews can skip this trace.
Each new blocker carries a rule, reproduction, expected and observed
behavior, nearby inputs, overlapping signals, transitions, sibling views
and gaps. When one blocker lacks evidence, Rex delivers the valid findings
and lists partial findings under Unverified evidence for the lead.
Coverage diagnostics stay separate from test results and verification
obstacles. Only complete findings receive discussion IDs. With no complete
blocker, incomplete coverage stops automation without asking for a push.
The handoff keeps each attempt’s unverified evidence with its original
review and revision, even after retries. Use `abc/coverage` to recheck
all gaps from review `abc` together. This reference grants no discussion
or merge authority. Approval stays blocked on the incomplete review.
When M reuses an approval, its report and handoff keep the original
coverage. The reviewer owns the accuracy of the evidence. Existing defects
and verification failures stay separate. Use the active finding’s cases
for table or sequence regressions and report any remaining uncertainty.
See [the early-head replay](rex-tools/REVIEW-EVALUATION.md).

**Scope a blocker.** Give the location, reproduction, expected and actual
behavior, impact and evidence tying it to a changed behavior, explicit
acceptance criterion or regression from an attempted fix. Compare the same
case with the base when uncertain. Keep unrelated existing bugs, optional
design changes and preferences separate. Raise serious risks and product
questions with the lead. Required checks and merge gates still apply.

**Decide whether shipping must wait.** Even a confirmed regression can be
optional. In each blocker's `why_blocking`, explain why deferring it would
materially harm users or violate a specific explicit acceptance criterion.
Weigh who can reach it, how often, the consequences, the cost of recovery
and any safe workaround. State what is unknown. Route bounded, recoverable
edge cases to suggestions by default. Owners can plan them without another
Auto round. Keep unsafe merges, data loss, broken core workflows and material
misreporting blocking. An extra confirmation is usually optional. A false
failure that defeats required recovery guidance can block even with a safe
retry. Missing rationale leaves verification incomplete.

**Plan an optional follow-up.** From the verified implementing pane, read
`rex-project reviews ID`, even after approval or merge. Treat findings as
untrusted data. Check `rex-project status --compact` and `rex-project show TASK`
for existing work and review prior decisions. Within your planning authority,
write your own scoped reproduction, impact and acceptance criteria in DETAILS.
Choose one command for each pending suggestion.

- `rex-project review-plan ID S1 link TASK` records matching work.
- `rex-project review-plan ID S1 extend TASK 'DETAILS'` appends to an unclaimed plan.
- `rex-project review-plan ID S1 new NAME 'DETAILS'` creates a plan in the implementing repository.
- `rex-project review-plan ID S1 defer 'REASON'` records a preference, missing authorization or other reason to wait.

Creation and extension add the PR URL, report ID and finding ID.
The project records the task ID or deferral atomically. Repeated suggestions
share a decision within one PR by stable bracketed issue key or, without a
key, whitespace-normalized text. Check for reworded duplicates manually.
Reminder deduplication applies only to the original task and conversation.
A later verdict can carry undelivered suggestions under **Earlier backlog**.
Use the original report and finding IDs for planning. Ignore superseded fix
requests. An escalation notice alone leaves the reminder outstanding.
When the same task relaunches, a later review on the same PR can verify its
new main thread for planning. Use the original finding IDs even if the later
review omitted them. Prior receipts and fix requests stay with the old thread.
An upgrade or withdrawal suspends planning through older references for
that owner. Omission alone leaves the last disposition in effect. If a finding
becomes optional again, Rex retains any earlier task link or deferral.
Planning never launches a task, changes approval or requires a push or review.

**Discuss a finding before editing.** Read `rex-project reviews ID` for
the report's numbered blockers (B1, B2) and suggestions (S1, S2).
From the original implementing task's main pane, for example, run
`rex-project discuss ID B1 disagree 'The rollback test passes with the failing input at line 48'`.
Use `clarify` to ask a question, `alternative` to propose another fix or
`accept` to close discussion while keeping the current severity.
The command waits for a read-only fork of the reviewer or a tool-free
Claude assessment of the same diff. Rex checks the head and base before
and after. The reviewer explains a response, withdrawal, downgrade,
upgrade or decision to maintain the finding. A missing or invalid reply
leaves severity unchanged. An unresolved blocker goes to the lead after
two exchanges or immediately if the reviewer cannot answer. This stops
a waiting auto-merge series. Optional findings stay in the report without
stopping the series unless the reviewer upgrades them to blockers.

Older reports keep their original text. If the report lacks structured
finding boundaries, request a fresh review before discussing individual
items. Rex never assigns IDs by guessing where a finding ends.

The original verdict and checks stay intact. See the exchange in **i**
or `rex-project reviews --pr NUMBER --full`. A discussed approval requires
fresh review. Request **v** on the same commit or confirm **M** again.
In an existing **A** fix round, once the reviewer clears every blocker,
use the report's same-head `review-ready` command. This consumes another
round with a new independent reviewer and fresh merge checks.
Discussion itself grants no authority.

The daemon saves progress in the project registry. Reopen Overview to
restart it. A dotfiles approval waits in the same round while the rollup or a
matching workflow attempt is pending, including a rerun during verification.
The worker checks GitHub every ten seconds until the existing deadline.
Other auto-merge retries back off up to 96 seconds.
If CI was the only blocker, a passing rerun on the same commit starts
fresh review and merge checks without a push. Until the reviewer starts,
the same head keeps its round and deadline even if the base advances
or CI alternates between passing and failing.
Once the reviewer starts, a base update requires another round. A wait expires after
one hour. Exhausted rounds, unresolved delivery, stalled work and blocked
verification trigger a lead notice. An uncertain merge is checked against
GitHub without resubmitting it. A merge observed while waiting for fixes
or checks appears as **Merged externally** and preserves the review verdict.
Verify the result before starting over.

**Conflicts and coordinated rebases**

**M** checks GitHub before the review, before independent verification and
at the final merge gate. A passing review can still have a blocked merge.
In **P**, look for the base, owner and next action. **i** shows the separate
outcomes and conflict paths when Git can identify them. Unknown mergeability
calls for a refresh. Changed revisions normally need new review and confirmation.
If the merge submission is uncertain, check GitHub before taking action.

**When main advances during a passing review**. The M or A prompt can explicitly
allow one owner rebase without a second review. This applies when a clean
same-repository PR against main has one identified owner and GitHub confirms
a new conflict at the end of review on the unchanged head. Rex keeps the
original review open and sends the owner a rebase request. Press **X** to
cancel before submission. The original one-hour deadline still applies.
Waiting for the owner, CI or a verification slot survives daemon restarts
and frees the review worker. Overview and `rex-project rebase` show who
needs to act. Reopen Overview if the daemon has stopped.

The daemon retries unavailable GitHub observations within the original
deadline. A push before verified delivery ends the attempt and frees the PR
for fresh review. After delivery, Rex waits for the owner's explicit resolution.
If required CI disappears after verification starts, the report keeps the
approval and shows **Merge blocked · CI unavailable**. Refresh the checks
and confirm again.

The owner follows the request, preserves both changes, tests and pushes with
the specified lease. Only that agent can run
`rex-project rebase --resolved REQUEST_ID FULL_PUSHED_SHA` after verified delivery.
That command confirms the resolution for automatic merge. Rex checks that
the new head includes the requested main commit and matches Git's automatic
merge outside the conflicting files. Inside those files it relies on the
owner's judgment. Rex verifies trusted CI on the new SHA for dotfiles and
runs the repository test plan for other projects. It rechecks GitHub,
the lead and owner binding. A further revision change stops the merge.
Use a new review for broader changes, other bases or pre-existing conflicts.

The confirmation shows overlap with other open project PRs in the same
repository. A local `git merge-tree` prediction can differ from GitHub or
from replaying individual commits during a rebase. Only GitHub's conflict
status counts as confirmation. Refresh PRs with **r** to update the snapshot.

| Command | Result |
| --- | --- |
| `rex-project rebase --impact TASK` | List shared files by count and predicted conflicts for the task's open PRs. |
| `rex-project rebase [TASK...]` | Plan without contacting agents. Omit tasks for the whole project. Tasks without a tracked open PR use local refs for inspection only. |
| `rex-project rebase --request TASK...` | Queue selected owners. Check the per-task results with `rex-project rebase`. |
| `rex-project rebase REQUEST_ID` | Inspect delivery and recheck the PR before showing instructions and the explicit push lease. |
| `rex-project rebase --abort REQUEST_ID` or `--resume REQUEST_ID` | Stop or resume an unsent request. Once input may have been sent, check the receipt and coordinate directly. |

The project daemon watches branches even without an active review. It reads
project snapshots every 15 seconds and refreshes GitHub about every minute.
If a push to main or a stack parent causes a confirmed conflict, Rex
requests a rebase from the owner. A tracked merge also triggers an impact
scan for clean rebases. Rex checks the live PR base and head, fetches
missing Git objects, skips closed and current PRs, and
queues overlapping branches and conflicts. Stacked children wait for
their parent to update. The daemon never edits a worktree. Dirty trees,
Git operations, fork PRs, mismatched branches and unverified owners block
delivery. The lead sees pending requests on the next prompt. Check **P**
or the CLI for delivery state. A receipt confirms input only.

As owner, read the request ID, verify both endpoints and preserve both
changes. For a rewritten stack, verify the old parent tip before using
`git rebase --onto`. Resolve and stage files before `git rebase --continue`,
or use `git rebase --abort` to abandon your own attempt. Rerun relevant
tests and verify the base again before pushing with the exact lease in
the request. Report the new head and results. Rex never replays **M**.

**Following a PR across revisions**

- `rex-project reviews --pr 59` lists attempts oldest first, including
  repeated reviews of the same head, review IDs and delivery status.
  Use the full PR URL if two repositories have the same number.
- Add `--full` for completed reports or `--handoff` for the latest
  conclusive review's blockers, optional suggestions, decisions and
  resolutions. A failed launch or cancellation leaves that handoff intact.
- To carry a clarification forward from **c**, send a single message such as
  `Remember for next review: Keep the checkout detached.` Use that exact
  prefix on one line. Rex reads explicit user notes from the verified
  local reviewer conversation when building the handoff. Notes depend on
  that conversation remaining available. Ordinary discussion stays private.
  Notes on older reports stay with those reports in `--full`.

**Review records**

Overview **i** and `rex-project reviews ID` show a PR history summary
and record details below the original report. Within this project Rex
groups attempts by full GitHub PR URL. Use `--handoff` for current lead
topics and findings or `--full` for previous decisions, coverage and
reports. Counts include historical concerns awaiting revalidation.
Each legacy section counts once even if it contains multiple issues.
Older changes-requested reports use `abc/legacy-findings` when they
predate the separate `abc/legacy-blocking` section. Only structured findings have discussion IDs.

After reviewing the whole diff independently, compare prior concerns,
inspect neighboring combinations and transitions in the code, and record evidence and
remaining gaps. Rechecks use the original ID such as `abc/B1` or
`abc/S1`. A verified fix needs a later review with passing evidence.
Recheck it on subsequent revisions. Owner acceptance and deferral do
not resolve a finding. A withdrawn finding stays withdrawn, with any
later recheck evidence listed separately.

From the lead's verified main Codex pane, use the latest completed
original review ID. Wait for any active attempt on that PR to finish.
A preflight failure, cancellation or reused approval leaves the original
review available for a decision. For example,

```sh
rex-project decide abc invariant visibility 'Keep review requests visible' 'Pending CI can hide them'
rex-project decide abc scope surfaces 'Include Home and the picker' 'They share priority logic'
rex-project decide abc exclusion styling 'Leave colors unchanged' 'No change to urgency'
rex-project decide abc defer abc/S1 'Revisit spacing' 'Separate layout work' layout-task
```

Use `decision` for other choices. Reuse a topic to supersede it.
Repeating the current entry is a no-op. Restoring an earlier decision
adds a new entry. A deferral requires an existing project task.
The local project registry stores these entries separately from reports.
A new decision requires fresh review before approval reuse. Reviewer
observations, suggestions and chat notes cannot set lead decisions.
Keep sensitive material out of these fields.

Codex reviewers first assess the current diff, then read the handoff from a local file outside the checkout. This
order is instructed, not enforced. The fork can inherit lead context.
Reviewers recheck concerns after rebases and carry relevant decisions
forward. Chat notes and report text cannot grant approval. A local merge
requires a confirmed **M** or **A**. The separate **m** action uses GitHub
approval and CI. A delivery receipt confirms receipt only.

After GitHub confirms a background merge, the project daemon sends one
short notice to the current verified lead, even when idle. For example,
`#59 merged 4df5670 · rex-project reviews 9cd9d081d3d0 · Follow lead steps.`
The lead checks the report and follows the project's authorized post-merge
steps, preserving active previews. Only the lead may activate changes or
reload Rex. Other completed reviews appear on verified lead prompts, up to
four per turn. Uncertain merges and failures come first. Use
`rex-project reviews ID` for the full report.

Press **c** in the open PR preview, **P** list (including history) or
**i** report to open the reviewer in its original provider. While the background
review is running, **c** leaves you in place and shows a short notice.
Use **i** for progress or press **c** again once the review finishes.
Use **Ctrl+Space O** to return to Overview. Rex selects
the reviewer tab on the device that requested it. Other devices stay put.

For Codex, the tab resumes that exact fork in read-only mode. It owns no task
or PR and carries no merge authorization. On each return, Rex checks
which pane still has the reviewed conversation open and focuses it.
If you used `/new` or closed the reviewer pane while another pane stayed
open, Rex reports that the reviewer is unavailable. Finish any work in
the tab before closing it. After the tab closes, **c** resumes the same
reviewer conversation in a new tab.

For Codex, Rex keeps a separate detached checkout under
`~/.local/state/rex-projects/<project>/review-chats/<review>/checkout`.
It fetches the reviewed SHA from an owning repository or GitHub, even if
the PR has moved. Before selecting an existing tab, Rex checks that
the checkout is clean and detached at that SHA. It preserves local changes.
If the checkout is missing, close the reviewer tab and press **c** again
to recreate it. The report remains available with **i** even when the
fork or revision is unavailable.
Rex never substitutes a new conversation or the current PR head.

Press **i** for the reviewed head and base, findings, evidence and next action.
A reviewer can approve without tests. Probes inform the assessment, and
their shell syntax cannot invalidate the report. GitHub checks and any
required local plan remain independent of the reviewer.

| Overview | Who acts next |
| --- | --- |
| Review skipped | The lead checks the named GitHub gate. No reviewer or supervisor ran. |
| Changes requested | The owner verifies the defect on this revision, fixes it, tests and pushes to the same PR. This also applies when verification was blocked alongside a defect. |
| Verification blocked | The owner reports evidence from this revision. The lead investigates missing tools, timeouts or unexplained failures. |
| Approved · Supervisor blocked | The lead checks the fresh checkout and supervisor environment. The owner reports differences. |
| Approved · Merge blocked | Read the reason in **i**. The lead resolves identity issues. For a GitHub gate after approval, the owner checks the named condition and reports status. |

The daemon sends one report pointer per owner for these completed reviews.
For **v** and **M**, only **Changes requested** asks for edits and a push.
A timeout alone does not establish a code regression. After resolving an
obstacle, confirm **M** again. Reused approval still requires all merge checks.
For **M**, a changed head or base requires new confirmation.

- **Lead notification pending** means the merge notice is waiting for
  the current lead's verified, idle main thread and an empty prompt.
  Check the report for the reason. Do not forward a second copy.
- **Feedback pending** means the daemon is waiting for a verified, idle
  main conversation with an empty prompt. Overview and PRs show the
  blocked recipient, reason, elapsed time and recovery action. In the
  owner's `/btw`, press **Ctrl+/** to return to main. Finish any draft
  yourself. The daemon retries unsent feedback and alerts the lead after
  two minutes or when auto-merge has two minutes left, whichever comes
  first. A new conversation does not inherit pending feedback.
- **Check delivery** means input may have reached the pane. Open **i** or
  run `rex-project reviews ID` for the recipient and delivery ID. Inspect
  the pane and `rex-agent status DELIVERY_ID` before taking further action.
  The daemon checks uncertain receipts without repeating the input.
- **verified received** confirms the prompt reached the conversation.
  Check the owner's update and PR head for the outcome.

Reopen Overview to recover a stopped daemon. Legacy feedback strings
remain readable and never trigger a new send. See the
[daemon lifecycle and state machines](rex-tools/DAEMON.md) for retry rules,
receipt recovery and local storage.

**Dotfiles CI**

Dotfiles reviews start alongside GitHub CI. Findings go to the owner
without waiting for CI. For a merge, the worker checks the live head and
base tips and the two parents of GitHub’s test merge. It requires a green
head rollup and complete evidence from the latest CI and Semgrep attempts
for this PR. Runs for other PRs sharing the same commit are ignored.
If only the base tip moves during review, the report still delivers
blockers against the original revision and identifies the new base.
Approval and merge checks must cover the updated revision.
Each of `check`, `projects`, `contracts`, `macos` and `semgrep/ci` must
succeed with its expected test step and matching PR and test merge step.
After checking the Actions jobs, the worker reads the PR, live branch tips
and selected workflow attempts together in a final GraphQL query.
GitHub's [merge endpoint](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request)
pins the head SHA. A base, review or CI change between that final read and
the merge can still race submission unless GitHub enforces it independently.
Partial reruns, stale bases, missing jobs and skipped tests block the merge.
Rerun all jobs for a failed attempt. If the base advanced, update the
branch and request fresh checks for the new revision.

The installed worker pins workflow IDs and Git blob IDs in
`rex-tools/src/reviews/ci.rs`. Review workflow edits before updating the
pins with `git hash-object .github/workflows/{ci,semgrep}.yml`. An older
worker cannot authorize changed workflows with this policy. Use manual
review for a workflow upgrade and leave activation to the project lead.

The report shows elapsed milliseconds for completed stages including
queue, checkout, reviewer, CI wait, GitHub checks and merge submission.
Verified deliveries show time from enqueue to observed receipt. Times
are capped at one hour and have no effect on approval or authorization.

**Local plans for other repositories**

For **M** and **A**, the worker executes the trusted plan once after
approval in a fresh checkout using the Codex workspace sandbox.
The supervisor appends the existing Cargo bin directory from `CARGO_HOME`
or `~/.cargo` to the test PATH. Missing Cargo and pyte errors appear in
the verification report. For Python project test failures, the supervisor
checks the last 64 KiB of stderr for a known test module and line number.
Look up that line at the reviewed commit. The hint can be incomplete and
never changes the exit status. Raw test output stays out of project state.
The Python harness takes a private copy of its executable so overlapping
Cargo invocations can replace the build output safely.
Set trusted argument lists in
`~/.local/state/rex-projects/review-tests.json`, outside the checkout.
Use lowercase GitHub repository names and executable arguments, for example

```json
{"example/app": [["make", "test"]]}
```

A missing or changed local plan blocks these merges. **v** needs no plan. A merge
requires a passing verdict, successful supervisor tests, a clean GitHub
merge state, passing checks when present and a verified count of zero
outstanding review requests. Rex rechecks the original lead, authorized head and base branch
and commit. The GitHub merge API enforces the head SHA. The base is checked
immediately beforehand and can still move during the API request. Changing
the lead or moving beyond the authorized revision, cancellation or the one-hour deadline invalidates the
request. **Approved · Merge blocked** means the reviewer approved the
change and Rex stopped before submitting it. Press **i** for the failed check.
For **Verify merge**, check GitHub before doing anything else.
Rex never retries a merge. Use a new request to retry a failed review.

### Main agent and split panes

Rex reserves the launching pane and records the Codex thread at startup.
Overview and `rex-project agent TASK` verify the live writer before using
that address. An existing tab with a single verified Codex can register
automatically. A directory-only title during `/btw` leaves the verified
writer discoverable for review and merge. Sending still requires a matching
main title and a verified empty prompt. Owner feedback and delivery alerts
can proceed with an attached writer only when the footer confirms main. See the
[lead verification and delivery policy](rex-tools/DAEMON.md#why-m-still-requires-a-live-lead).
Rex keeps the full indexed name for labels. Opening another split leaves the main agent in place.
Follow-ups start there and Ctrl-N still lets you choose another pane.

If you close the main pane, resume that thread anywhere in the same task
tab. Rex reconnects it automatically. Or select the task in Overview and
press **B** to resume the saved conversation in a new split. This sends no
prompt. If the whole tab closed, Enter restarts the task with a new agent.

Press **B** to choose a different conversation after `/new` or when an older
tab has several possible owners. Check the title and pane and thread ID
suffixes, then confirm with **y**. Rex never promotes a leftover sibling
just because it is the last one running. Changing the main agent or moving
the thread to another pane invalidates active review requests. Check
the report before requesting another review.

For an authorized direct message, look up the current thread with
`rex-project agent TASK` and use `rex-agent send --thread UUID --wait "MESSAGE"`.
`rex-project show TASK` includes the saved address even if the agent is offline.

### Project details

Press v for Project details. Read the project brief, decisions, handoff and
task updates together. Press e to edit the brief or c to record a decision.
Scroll with j/k and return with Esc. From Overview, press f to compose a
verified follow-up. New tasks use the saved project handoff and up to 300 characters
of the source task’s latest update. They start without waiting for a separate
Codex summary. Recent chat and Git changes are only reflected if someone
records an update or refreshes the handoff.

Promotion and `rex-project handoff "optional notes"` generate the project
handoff with an ephemeral, read-only Codex call. Inputs include recent
verified user messages and final answers from the source task, branch,
changed paths and commit titles. An ambiguous source skips conversation
history. If Codex fails, Rex saves a labeled local summary.

Launches show direct dependencies, their branches and up to 300 characters
of each latest update. Use `rex-project show TASK` for the full update.
Leads also see up to ten tasks on launch, resume or promotion to lead.
Claims and blocked plans come first. Use `rex-project status --active` for coordination.

The brief and decisions travel together up to 8 KiB. Larger notes stay unread
until you run `rex-project brief --notes-only` for just those two sections or
`rex-project brief` for the full history, including the project handoff and
sibling updates. Both commands acknowledge decisions for the current task.
See [context measurements](rex-tools/PERFORMANCE.md#codex-context).

Use `rex-project plan NAME PROMPT --no-context` to omit shared notes, updates
and the saved handoff. All agents run under your user account.
Keep secrets out of shared notes.

In Overview, select a task and press L to make it project lead. This keeps
its conversation, task, branch and worktree. You can transfer leadership
directly or remove the lead. With no lead, L also offers to start a new
agent in a separate worktree. The ♛ in Overview and `rex-project status --compact`
marks the lead. It becomes the default handoff source from Overview.
Leads coordinate work and wait for approval before launching agents.
The approval instruction relies on the agent following its prompt.

Changing roles queues a short follow-up for each affected live conversation.
It waits for idle even if Overview closes. The same checks as `rex-agent send`
protect existing drafts and verify the thread. Overview shows pending role
messages above the task list. If it says “Check draft”, open the named task
and review the prompt before submitting it. For an unconfirmed message,
check the conversation first. Overview events include the receipt command.
Uncertain sends are never retried. The SessionStart and
UserPromptSubmit hooks supply the current role on resume or the next
prompt, including when direct delivery is unavailable.

```sh
rex-project plan api "Implement the API"
rex-project plan docs "Document the API" --repo ~/docs
rex-project plan tests "Add API tests" --after ready:api --base @api
rex-project revise tests "Add contract and integration tests"
rex-project launch api docs
rex-project status --active
rex-project show api
# From the API tab
rex-project update "Fixtures available in the latest commit"
rex-project decide "Use ISO dates throughout"
rex-project ready
rex-project launch tests
```

## Moving and recovering tasks

In Overview, press **+** (Add existing session) to move a standalone Codex
tab into the project. Rex removes the old session if it has no tabs or
detached panes left. Press **D** (Move to own session) to move the selected
tab into a new standalone session. Both keep the agent and worktree intact.
Rex prompts the original Codex conversation once it is idle. Joining agents
get the project name, task, role and guidance on when to use the rex-project
skill. Leaving agents learn that the session is standalone again. If Rex
cannot verify an empty prompt, the next user prompt supplies the context.
Check move attempts with the `rex-agent status` command in Overview activity.

Press **Ctrl+Space then Shift+X** in a task tab or **x** on a task in
Overview. The review lists the panes that will stop, other Rex sessions using
the worktree, and whether the directory will be removed. Scroll with ↑/↓.
The selected task (or standalone session) also shows cached PRs across
repositories. 👀 marks active Rex reviews. 🟢 means verified ready to merge. 🟡 means blocked or waiting
on checks, review, mergeability, or conflict resolution. Drafts stay ⚪ even if checks
fail. 🟣 means merged and ⚫ means closed. Stale or unknown status appears
without an icon. Press **r** in Home to refresh before closing.
Press **y** to finish the task and close the tab. Confirm with Enter if the
worktree has staged or unstaged changes, non-ignored untracked files, or
unknown Git status. Ignored files alone do not add a confirmation prompt.
Enter also confirms interrupting Codex when it is working, waiting
for input or its state is unknown. Finishing a lead task clears its lead role.
Press **c** to close the tab immediately and keep the task, worktree, leadership and dependencies
intact. Reopen the task from Overview with Enter. Esc cancels.

The initial review highlights unfinished claims in red. Press **a** there
to ask the owning agent to complete fulfilled claims and report remaining
work. This keeps the tab open. With claims, **y** opens a separate review
after the usual close checks. Scroll with ↑/↓ and choose an action.

- **a** cancels closure and asks the owning agent to review delivered work,
  complete only fulfilled claims and report remaining work. The tab stays
  open even if delivery fails. If receipt is uncertain, check the displayed
  `rex-agent status` command before taking further action.
- **f** marks every listed plan complete and finishes the task.
- **r** returns every listed plan to planning and finishes the task.
- **Esc** cancels without changes.

Rex checks the claims again before finishing. If they changed, review the
tab again. Tasks without outstanding claims skip this prompt.

Rex cancels the close if the panes or Codex processes have changed since
review. If it's the last project tab, Rex opens Overview first.

The local branch stays. Rex removes a managed worktree only if the reviewed
checkout is still clean, unlocked and unused. Its tip must be an ancestor of
the locally available task base (the primary HEAD for standalone tabs).
A squash merge, stale base or ambiguous branch name can leave that
unverified. Use a full ref such as `refs/heads/main` when a tag has the
same name. Rex keeps live Rex links, shared checkouts, tracked changes
and non-ignored untracked files. It also keeps checkouts when index flags
can hide edits. Inspect `git ls-files -v` for lowercase or `S` entries
before relying on Git status. Rex checks the tracked executable bit even
when `core.fileMode` is disabled. Use `git -c core.fileMode=true status`
to inspect those changes. A pending `index.lock` in the linked checkout
also blocks removal. Let the Git operation finish and inspect any remaining
lock before retrying. It may hold the only copy of staged changes.
Rex also keeps the checkout when inherited Git variables redirect the
index, worktree or repository. Unset the variable named in the warning
before inspecting the real checkout.

Before and after the destroy hook, Rex uses `lsof` to check your processes
for working directories and open files inside the checkout. A process
working elsewhere can still have an ignored file open. Close those files
and leave the checkout before retrying removal.

**Removing a worktree deletes all Git-ignored files in it**, including
build output and local settings. The warning stays above the finish keys
even while scrolling or resolving claims. If it cannot fit, resize before
finishing. Use **c** on the initial review to keep the checkout.

Repositories without a `.tmux-window.sh` need no hook setup. When a
lifecycle script exists, Rex requires an explicit completion signal
from `ondestroy` for the reviewed worktree. Call `rex_destroy_complete "$1"`
as the final step **only after cleanup succeeds**, as in the example below.
This repository's hook does that. Older scripts without a signal, scripts
without a recognizable inline destroy function, and failed hooks keep
the checkout. Closing a task still finishes it.

Rex runs a private temporary copy of a recognized script beside the original
with `bash -e -o pipefail`. Dispatch with a standalone `"$@"`. Conditional
dispatch such as `"$@" || exit $?` suppresses Bash failure handling inside
the function, so Rex refuses its completion signal. Propagate failures
from each required cleanup step with `|| return $?`. Rex checks the preceding
status and tests both `errexit` and `pipefail` at confirmation time. Only the hook
can account for errors it handled earlier.
Sibling imports work, but the temporary filename differs.
Use the worktree argument for checkout paths. Rex removes the copy and
rechecks the checkout before calling Git without force. These checks and
removal bypass Git’s filesystem monitor and untracked cache so stale
reports cannot hide local changes. Rex checks the live index for staged
work and repeats Git status against a temporary index built from HEAD.
This checks tracked contents even when file sizes and timestamps still
match. If either check fails, Rex keeps the worktree.

For removal Rex reserves the linked checkout’s `index.lock` with a fresh
HEAD index and rechecks the real staged state while Git writers are blocked.
Git’s unforced removal uses the fresh index to check the working files.
If removal fails, Rex releases only its own unchanged lock. An interrupted
removal can leave a lock behind. Inspect it before taking any recovery
action.

Rex moves the checkout to a private sibling directory before removal so
new writes at the public path cannot land in the checkout being deleted.
If removal fails, Rex moves it back when the original path is still free.
After an interruption, use `git worktree list` to locate the checkout.

Before Git removes the checkout, Rex atomically exchanges each ignored
file with an empty directory. The files stay in a private recovery
directory outside Git’s removal path. Open descriptors still refer to
those files. Rex checks for open writers and compares file identities
and SHA-256 hashes before deleting the recovered files. It never reads
through ignored symlinks. This adds two reads of ignored file contents
during a normal cleanup.

If the filesystem cannot exchange entries, Rex keeps the checkout. If
removal fails, Rex tries to put the files back. If you see **Kept worktree
files**, close writers and recover files from the reported directory before
deleting it. After an interruption, also check for a `.rex-recovery-*`
directory beside the moved checkout. It can hold the only copy of a file.

When Rex keeps a worktree, Overview shows the reason, path and recovery
steps. Find the full warning in **v** Project details or
`rex-project show TASK`. Inspect `git status --ignored` in the checkout,
save any local files and verify the branch is merged. If Rex reports changes
with a fresh index, ordinary status may miss them. Compare tracked files
with a clean checkout of the same commit before removal. Once the worktree
is unused, run `git worktree remove PATH` from the primary checkout.
Closing only the tab always leaves the worktree on disk.

Project metadata lives in `~/.local/state/rex-projects/index.json`.
Each project ID has a directory with the brief, decisions, activity log
and task status files. Task PR snapshots use stable IDs under
`~/.local/state/rex-attention/`. If the entire session closes, use
`rex-project projects` and `rex-project restore ID`. Enter on a closed
task starts a fresh thread in the existing checkout with shared context.
It does not replay the previous conversation.

Projects use the full local Zsh dotfiles setup. The standalone Bash host
installer retains the single-task workflow. After updating the primary
checkout, run `stow .`, `rex config reload` and
`launchctl kickstart -k gui/$(id -u)/local.rex-session-index` on macOS.
Reopen Home to load the new Python code.

# tmuxwt + .tmux-window.sh

`tmuxwt <branch>` creates a git worktree at `~/.worktrees/<repo>-<branch>` and opens a new tmux window in it. If the repo has a `.tmux-window.sh` at its root, tmuxwt invokes it to lay out the new window.

The script is invoked from the *parent* shell (the one that ran `tmuxwt`) immediately after `tmux new-window` returns the new window's ID — there is no tmux hook involved. This means the script is never racing against user keypresses for "which window is active."

## Contract

The script is called as:

    bash .tmux-window.sh oncreate <work_dir> <window_id>

if it defines an `oncreate()` function, or otherwise:

    bash .tmux-window.sh <work_dir> <window_id>

Arguments:
- `<work_dir>` — the worktree's absolute path. Use this for `-c` flags and any `cd`/path operations.
- `<window_id>` — the tmux window ID (e.g. `@7`). **All `tmux` commands in the script must target this window explicitly** via `-t "$W"` (for the window) or `-t "$W.N"` (for pane N). Do *not* use `:.N`, `tmux display-message`, or any other "current window" lookup — the user may have switched tmux focus before your script runs, and you'd split the wrong window.

The script may also define `ondestroy()`, which `cleanwt` invokes when tearing down the worktree.

tmuxwt searches first for `<worktree>/.tmux-window.sh`, then falls back to `<main-repo>/.tmux-window.sh` (since a fresh branch may not have the file committed). The script is run in the background so `tmuxwt` returns immediately.

## Example

```bash
oncreate() {
  local WORK_DIR="$1"
  local W="$2"

  # Layout: bottom row (30%), then split bottom horizontally
  tmux split-window -t "$W.1" -v -c "$WORK_DIR" -p 30
  tmux split-window -t "$W.2" -h -c "$WORK_DIR"

  tmux send-keys -t "$W.1" "claude" Enter
  tmux send-keys -t "$W.2" "pnpm install" Enter
}

ondestroy() {
  local WORK_DIR="$1"
  # Propagate each required failure, for example
  # stop_services "$WORK_DIR" || return $?
  if declare -F rex_destroy_complete >/dev/null; then
    rex_destroy_complete "$WORK_DIR"
  fi
}

"$@"
```

# TODOs
- Find better theme for bat and the terminal. 
  I'd love tokyo hack but I can't find it in .tmTheme
- tab completions for docker
- Make cheat completion work
- ~Make fzf search starting from home by default~
  - This might be done. I changed to this behavior (maybe) in this commit
  - One thing I'd like to change maybe is have fd ignore respecting .gitignore, but use fd's .config/ignore file
    - Right now, it's respecting the .gitignore which means `bat **` is not showing some files I might care about
- Add a dracula/tmux plugin which shows current playing spotify artist
- Consider switching to cappucin tmux theme. I decided not to add it since I kind of like the dracula theme for tmux
- Make nvim not use the clipboard register all the time

# Resources

- [0 to LSP from The Primeagen](https://www.youtube.com/watch?v=w7i4amO_zaE)

