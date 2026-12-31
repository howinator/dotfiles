# Resuming a task after cleanup or on another Rex host

> **Historical experiment.** Use [production transfer acceptance](portable-roundtrip.md)
> for current checks. The commands below predate Claug integration.

[Issue 10](https://github.com/howinator/dotfiles/issues/10) · Tested with Codex CLI
0.180.0 on macOS and Linux, Rex 1.0.1 locally, Git 2.54 and 2.47.

**Follow-up** — [the three-CLI proof of concept](task-poc/README.md) now
recreates Rex tabs and resumes the same session IDs on Linux. The original
experiments below explain the fallback for an unsupported session format.

**Save the code once.** Keep the original Codex UUID for local resume. For a
devbox, duplicate the Rex session, rebuild the selected tab around the restored
checkout and restore the original agent ID where supported. Keep a reviewed
conversation as a fallback for a new thread. Close the source
tab only after verifying the new one. This is a tested procedure and a proposal
for automation. It makes no changes to `cleanwt` or Rex controls.

## What survived

`scripts/cleanwt` runs the destroy hook, merges local Claude permissions when
applicable, force-removes the worktree and attempts branch deletion. A failed
remote lookup can lead to forced deletion. The index, working files and
untracked files disappear. Unreferenced commits may linger until garbage
collection. A SHA identifies a commit but doesn't keep it alive.

Codex history is outside the checkout. Save the UUID before cleanup, or use
`codex resume --all` to find an interactive thread across directories. For an
exec thread, search the local rollout metadata by the old absolute path.
Inspect matches by date and UUID before choosing one.

```sh
find "${CODEX_HOME:-$HOME/.codex}/sessions" -name 'rollout-*.jsonl' \
  -exec sh -c 'for f do head -n 1 "$f"; done' sh {} + |
  jq -r --arg old "$old_path" 'select(.type=="session_meta" and .payload.cwd==$old)
    | [.payload.timestamp,.payload.id,.payload.git.commit_hash] | @tsv'
```

The recorded revision can predate later edits and commits. If cleanup already
ran, look for a surviving ref, remote branch or local object and verify its
contents. Without a snapshot, Git cannot reliably recreate the index or edits.

## Repeat the code test

Run `bash tests/task-resume.sh`. It uses the real cleaner in a temporary repo
and an independent clone made before the task commit. It requires no network,
Rex session or model calls.

1. Stop writers and record repository identity, exact HEAD, shared base,
   branch, thread UUID and checkout-relative pane directories outside the
   worktree. Use a unique private ref per save.
2. For dirty tracked files, pin `git stash create` with `git update-ref`.
   Its first parent is HEAD. This leaves the source and shared stash stack
   alone. For a clean tree, pin HEAD directly and skip stash application.
   Save only explicitly selected untracked files beside the manifest.
3. Locally, add a new worktree at the saved HEAD. For another clone, bundle
   just the saved ref excluding the known shared base. Verify the bundle and
   fetch into a fresh ref. Stop on a missing prerequisite or mismatched HEAD.
4. Apply `git stash apply --index <ref>` in the clean checkout, restore the
   approved files without overwriting anything and compare both diffs and file
   contents. Create a fresh branch before committing. Keep the snapshot until
   acceptance, then expire its ref and private files.

A second successful restore used a bundle of the topic commit followed by
`git diff --cached --binary` applied with `git apply --index`, then
`git diff --binary` applied with `git apply`. Separate patches are convenient
for review. The stash ref needed fewer pieces and also protected local HEAD.
Neither experiment covers conflicts, dirty submodules, LFS payloads, sparse
checkouts or special index flags. Reject those until separately tested.

## Conversation checks

In a disposable checkout, ask Codex to remember a random word and reply OK.
Keep the word out of the repository. Stop the agent before saving. After
restore, ask for the word and the results of `pwd`, `git rev-parse HEAD`,
`git status --short`, `git show :data`, `cat data` and `cat extra`.

| Experiment | Observed result |
| --- | --- |
| Run from the replacement directory with UUID only | The saved cwd still pointed at the deleted worktree. Shell startup failed. The agent eventually found the replacement by searching. |
| `codex --no-daemon exec -C "$new_path" resume "$uuid" "$question"` | The default shell used the replacement path. For interactive use, specify `codex resume -C "$new_path" "$uuid"`. |
| Original completed rollout under the same relative sessions path in a fresh local Codex home with the same login | UUID resume with explicit cwd recalled the word and read the independent clone. No source SQLite databases or session index were copied. |
| Reviewed user and assistant exchange in a new thread on Linux | The agent recalled the word and read the same HEAD, `MM data`, `?? extra`, `stage-381`, `edit-456` and `extra-839`. The ignored and unrelated files were absent. |

The last test used ephemeral exec for isolation. Use an interactive thread for
ongoing work. A reviewed exchange preserves what was said, with a new UUID.
The later proof of concept verified same-UUID migration for a short text exchange. The rollout is an
internal format containing account identifiers, original cwd, permission roots,
instructions and potentially tool output. Old paths in history remain historical
even with `-C`. Rex agent routing also depends on local titles, open files,
writer locks and live processes. Rediscover the destination agent there.

## Moving the tab

A direct `rex window move --to` from the laptop to a Linux session ID returned
“session target … not found”. The following reconstruction worked over Rex.
Use a fresh destination session with the same logical name and keep other
source tabs in place. Capture the source with `rex window inspect --json`.
In the two-pane fixture, the tiled split was vertical, its first pane occupied
65%, and focus was on the first pane.

```sh
# Run locally. The reviewed files and restored checkout must already be on the host.
# target is the session_id returned by rex -S "$host" new "$name" --json.
created=$(rex -S "$host" run -s "$target" -c "$checkout" --label Agent \
  --json -- codex --no-daemon -C "$checkout" "Read the reviewed handoff at $handoff_path and confirm the task.")
window=$(printf '%s' "$created" | jq -er .window_id)
rex -S "$host" window rename -s "$target" "$window" Review
rex -S "$host" split -s "$target" -w "$window" -c "$checkout" \
  --label Shell --split below --ratio 35 --focus=false
rex -S "$host" window inspect -s "$target" "$window" --json
```

The live test ran a read-only exec probe in the Agent pane. The Review title,
Agent and Shell labels, split, focus and both destination directories matched.
Both panes remained after closing the disposable source session. This recreated
terminals. Running jobs, editor buffers, scrollback and shell state stayed on
the laptop. For automation, map tiled splits recursively to new block IDs,
translate relative directories and focus the corresponding new pane. Stop on
unsupported layers, unsaved work or unknown programs. Never replay shell history.
On failure keep the source open. On success recheck the source IDs and contents
before offering to close just that window. Keep cleanup separate.

## Transfer boundary

Build a private staging directory from an explicit inventory. Review every
outgoing commit, both tracked diffs, selected regular files and conversation
text for secrets and unrelated changes. A stash includes all tracked edits.
Abort or prepare a narrower export if any are unsuitable. Reject ignored
paths, symlinks, traversal and paths outside the checkout. Send only the
reviewed directory over an authenticated connection to an empty private
location. Never copy a whole home, raw rollout by default, credentials, local
settings, environment, Rex state or the worktree's absolute `.git` pointer.
Authenticate separately on each host.
