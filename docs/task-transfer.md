# Private Rex tab transfers

Use `scripts/rex-task-transfer` outside the selected tab. Each success prints one
JSON object. Check both the exit status and `status`. Only `verified` completes
verification. A pending result means the original must stay open. This tool
never deletes a checkout, branch, session store, archive or rollback state.

## Mac picker

From a **different local tab**, press **Ctrl+Space T** or run
`scripts/rex-task-controls` in a Rex terminal. The floating picker would add
an unsupported layer to the source. It needs the runtime below, a recent
fzf with `--wrap`, and the scripts directory on PATH. The key runs only when
invoked. Esc cancels menus, `!` then Enter cancels text prompts. No agent
is stopped automatically.

1. Exit agents and jobs normally. Choose **archive**, **duplicate** or
   **move** and give a new absolute run directory under an existing
   trusted physical parent outside all checkouts. Keep this path for later.
   Select a session and tab by full ID. Dashboard numbers and badges can
   change. The focused source pane supplies the terminal directory.
2. For each pane choose shell or the stopped provider, enter the source
   HOME and choose the exact native ID. Only sessions in that pane's
   physical cwd appear. If absent, check the profile, login, version and cwd.
   Wait for writers to exit. Do not bypass a refusal by selecting shell
   unless you intend to omit that history.
3. Enter a full shared commit ID (for example, run `git merge-base HEAD main`
   in the checkout). Omit all untracked files or press Tab to mark each
   file. Enter takes the marked set or the highlighted row if none are
   marked. Check the full explicit list and type `save` to create
   `RUN/archive` locally. **Archive** ends after review. **Review** reopens
   the summary of any trusted archive. **Restore** uses an existing archive
   and a new run directory, even after cleanwt.
4. **History, tool results, commits and files may contain secrets.** In a
   private, unrecorded Terminal.app window outside Rex, run the printed
   `rex-task-controls --inspect /absolute/run/archive` command. Compare its
   SHA-256 with the picker and a trusted original. Select a native ID to
   read the actual exported records, or an included path to read its
   contents. The Git option uses a trusted clone containing the base and
   a temporary object store to show commit history, staged and unstaged
   patches from the saved bundle. Use `/` to search, `q` to return and Esc
   to exit. The viewer pipes bytes to secure less with history disabled.
   Keep transcripts and read answers out of logs and shared dashboards.
   The picker displays paths, labels and IDs, so keep those private too.
5. For local delivery type the primary clone, fresh checkout and branch.
   Enter each independently authenticated profile path or type `?` to
   browse 0700 children of a profiles directory. See the clean login
   environment below. For **Rex host** enter its configured label, prepared
   target.json path, fresh stage, remote tool and PATH. Inspect that file
   and its profiles on the destination first. The Mac picker cannot browse
   remote profiles. Check the destination and type the requested action
   to proceed. Cancelling here retains the local archive.
6. Choose **verify** with the run directory after each read and again
   after stopping the agents as described below. Only **close verified
   move** offers closure, after fresh verification. Enter the exact
   original `window:…` ID from another tab. Leave it open on any doubt.
   A failed or interrupted transfer can leave partial destination resources.
   Inspect the retained state before starting a fresh attempt.

## Prepare both machines

Use a trusted checkout of the same integration commit on both sides. No Stow,
shell startup changes, daemon or Claug service are needed. The archive checks
the bytes of the transfer, lineage, snapshot and layout scripts. Their base
revisions are 5c6ffb8 (lineage), 6ff546a (Git) and d437300 (layout). To stage
just the runtime, extract these files into a private tool directory on each
host, preserving relative paths and executable bits.

```bash
umask 077
mkdir -m 700 "$tools"
git archive HEAD scripts/rex-task-transfer scripts/task-lineage \
  scripts/rex-git-snapshot .config/rex/tab_layout.py | tar -x -C "$tools"
```

Build Claug separately in a clean checkout of the pinned revision with Go
1.25+ and put the result in the trusted tool directory. For a Linux amd64
cross-build prefix the build command with `CGO_ENABLED=0 GOOS=linux GOARCH=amd64`.
Supply that host's binary as `claug`, separately from the task data.

```bash
rev=3a6995d0daaf6e51c0c366e6112a93f415002872
test "$(git rev-parse HEAD)" = "$rev" || exit 1
go build -trimpath -ldflags "-X main.version=$rev" -o "$tools/claug" ./cmd/claug
export PATH="$tools:$tools/scripts:$native_bin:/usr/local/bin:/usr/bin:/bin"
```

Use only absolute trusted PATH entries. Include Python 3.10+, Git, Rex 1.0.1,
Bash, ps and the native commands by name. Use matching Claude Code 2.1.x
patch versions (tested 2.1.358), Codex 0.180.0 or OpenCode 1.3.13. Linux
OpenCode needs working exclusive file leases. macOS OpenCode needs lsof.
Claug rejects unavailable writer checks, unsupported histories or formats,
auth conflicts, changed seeds and missing private exclusions. Use only
exclusion-aware Claug workers and preserve private-v1 reservations indefinitely.

## Select and save

Stop every agent and background job. Leave each pane at an idle shell in its
original working directory. Confirm no drafts, jobs or unsaved application
state remain. Only a single tiled tab in one tracked gwt checkout is supported.
Get full Rex IDs from `rex window inspect -s "$sid" "$wid" --json`. Use
`task-lineage lookup "$root"` and explicitly select each stopped native ID.
Use Claug v1 list and inspect in the relevant source HOME to find IDs.

Create a local panes.json keyed by full block IDs, one entry per pane. Use
`"shell"` for shells. Native values contain just provider and session_id.

```json
{
  "block:00000000-0000-0000-0000-000000000001": "shell",
  "block:00000000-0000-0000-0000-000000000002": {
    "provider": "claude_code",
    "session_id": "11111111-1111-4111-8111-111111111111"
  }
}
```

The other providers are `codex` and `opencode`. A separate source-homes.json
maps only the native block IDs to physical absolute source HOME paths owned by the caller and not writable by group or others. A 0750 source is fine. Omit
`--homes` for shells only. Never put profiles, commands or credentials in the
archive. Use private directories outside the checkout for archive and state.
All paths below are absolute physical paths. Use a new archive and state per
attempt. Pick a reviewed full base commit shared with the destination primary
branch. See [Git snapshot limits](git-snapshot.md). Inspect commits, tracked
changes, omitted files and native histories before copying anything.

```bash
rex-git-snapshot inspect "$root"
rex-task-transfer save "$archive" --source "$root/sub" --session "$sid" \
  --window "$wid" --panes "$panes" --homes "$source_homes" \
  --base "$base" --include notes.txt
rex-task-transfer review "$archive"
```

Save takes the original terminal directory. Subsequent source checks take
the checkout root. Review returns task metadata, recorded ancestry, the Git
manifest including explicitly included paths, selected IDs and a SHA-256 over
the private file set. Retain the approved digest independently. It detects
changes but cannot authenticate an unknown sender. Use only trusted archives,
repos and tool installations, no concurrent writers or path replacements.
History, patches and native records may contain secrets. No encryption is
provided at rest. Keep the entire folder private.

## Destination and local recovery

On the destination prepare a trusted target.json outside the archive. Choose
an existing primary clone, a fresh sibling checkout path with an existing
parent, and an unused branch. Supply a separate persistent, independently
authenticated physical 0700 HOME per agent. Use an empty homes object for
shell-only tabs.

```json
{
  "repo": "/work/project",
  "dest": "/work/recovered",
  "branch": "recovered",
  "homes": {
    "block:00000000-0000-0000-0000-000000000002": "/private/profiles/agent1"
  }
}
```

Use the same clean environment for local provider login as the tool uses for
Claug import, inspect, resume-plan, replay and verification. Leave the OpenCode
database absent before import. Authenticate independently without copying
source credentials. If the platform shares provider storage outside HOME,
use a dedicated OS account.

```bash
env -i PATH="$PATH" HOME="$profile" CLAUDE_CONFIG_DIR="$profile/.claude" \
  CODEX_HOME="$profile/.codex" XDG_CONFIG_HOME="$profile/.config" \
  XDG_DATA_HOME="$profile/.local/share" XDG_CACHE_HOME="$profile/.cache" \
  XDG_STATE_HOME="$profile/.local/state" claug local session capabilities --version 1
```

Rex receives only those local paths in terminal options. A fixed clean Bash
wrapper uses the resolved native executable and positional Claug arguments,
drops server overrides, preserves destination TERM, REX_BLOCK and REX_SERVER,
and prints a quoted resume command before returning to Bash after exit.
On macOS, login can reset HOME to the account home. The launcher accepts
only that specific reset when every other profile path matches. It rechecks
the physical, user-owned 0700 directory and starts the agent with the isolated
HOME used for import. Linux requires every path to match, including HOME.

```bash
rex-task-transfer restore "$archive" --approve "$digest" --state "$state" --target "$target"
```

Restore works after worktree cleanup with old IDs still present in their
original profiles. No source access is required. The saved terminal path is
returned under the new root. Each pane uses its own mapped cwd. Recorded
ancestors get fresh sibling checkouts and branches suffixed .parent-N and
-parent-N at the child's recorded parent HEAD. Parent dirty files are outside
the selection. Unknown ancestry stops traversal. Creation commits must be
available in the destination clone or bundle. The tool retains original
records in destination/original and creates local lineage IDs for future gwt
children. It creates a fresh session with the source name, replays just the
selected tab and removes its temporary bootstrap window on success.

## Duplicate and move

Both commands revalidate the exact stopped source. Use either locally by
omitting all four host options. For host transport, configure the Rex host
independently. The target file and executables must already be on that host.
Supply a new stage under an existing physical 0700 directory. The source
uses Rex new, run with Bash and wait, capture, and recursive cp. The remote
helper checks script revisions, the Git base, fresh paths, the destination
branch and provider capabilities before the copy. It checks the approved
digest and the local target settings again before restore. Failures retain staging paths.

```bash
rex-task-transfer duplicate "$archive" --approve "$digest" --state "$state" \
  --source "$root" --homes "$source_homes" --target "$remote_target" \
  --host "$host" --stage "$remote_stage" --remote-tool "$remote_tool" \
  --remote-path "$remote_path"
```

For a move replace `duplicate` with `move`. Both leave the original open.

## Verification and close

For each pending block, ask that agent to read the indicated new private
checkout file and print its exact contents. Never paste the answer yourself.
Confirm the expected prior history. Run verify while the result is visible.

```bash
rex-task-transfer verify "$archive" --approve "$digest" --state "$state"
```

When prompted to exit the agent, exit normally into its retained Bash pane
and repeat verify. The tool requires the random read value in both the
mapped live pane and a fresh Claug export of that exact stopped ID in the
mapped profile and cwd. A login, trust prompt or process name is insufficient.
This requires a supported native turn and a readable capture. If the provider
cannot export the new history, keep the source. Shell-only tabs can verify
immediately. Leave the read files and state in place through close. A new turn after
verification changes the destination history and blocks source closure.

Only after a verified move, review both sides again, including files excluded
from the snapshot. From a different tab, separately confirm the full source
window ID. Close repeats destination and source checks before one close attempt.

```bash
rex-task-transfer close "$archive" --approve "$digest" --state "$state" \
  --source "$root" --homes "$source_homes" --session "$sid" --confirm-close "$wid"
```

Inspect failures before retrying. Retain the source pin, archive, private
profiles, state/request, remote route, destination/target, bootstrap,
partial or result IDs and any incomplete worktrees. For host transfers the
destination state lives under the remote stage. Check Rex and Git directly
after an interrupted operation. Never retry an uncertain close automatically.
Recover into fresh paths. Remove only confirmed disposable resources manually
after independent verification.

## Tests

Start with [production round trips](../tests/portable-roundtrip.md) for the
pinned Claug build, offline provider matrix and independent live-host fixture.

Run `python3 -B tests/rex-task-controls.py` for scripted picker choices,
private pager input, Git review after checkout removal, profile selection,
cancel, pending reads, exact closure, busy panes, wrong versions and
interrupted fake transport. Run `python3 -B tests/rex-task-transfer.py` for isolated Git, fake Rex and
synthetic Claug checks. Set CLAUG_TEST_CLI to the absolute pinned binary
and CLAUG_TEST_ROOT to its source checkout to also exercise real Claug with
the published synthetic Claude and Codex records and stub native auth and
version checks. No live host, agent or model is used.
