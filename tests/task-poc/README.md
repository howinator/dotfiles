# Move a synthetic task between Rex hosts

This proof of concept uses real CLI session IDs and real Git worktrees.
It runs one completed text exchange per agent. It only accepts the fixture
it generates. Do not point it at real sessions or untrusted imports.

## Observed results

All three original IDs survived both worktree removal on macOS and restore
on Linux. All three two-pane layouts matched. Codex used live models on both
hosts. Claude used a live model on macOS and a loopback provider on Linux.
OpenCode passed with the loopback provider on both machines. The additional
live OpenCode request hit the free usage limit.

## Run on the laptop

Requires Bash, Git, Python 3, jq, uuidgen, Rex, Claude Code, Codex and OpenCode.
The tested versions were Claude Code 2.1.356, Codex 0.180.0 and OpenCode 1.3.13.
Sign in to Claude and Codex locally. Codex needs file-based login. This uses
live model requests and writes synthetic Claude history to the local profile.

```sh
poc="$PWD/tests/task-poc"
bash "$poc/local.sh"
```

The script prints a private directory and a Rex session ID. It creates a
primary repo, adds a parent worktree, then creates the child from `parent/src`.
The source Rex session starts there. Three two-pane tabs launch their agents
in `child/src`. Each remembers a marker absent from Git and responds ACK.
After the agents exit, the real cleaner deletes the child and branch. The
script recreates the checkout at `replacement/src` and verifies all three
original IDs there. Each probe is a separate continuation of the saved first
turn. Local verification turns aren't added to the devbox export.

The fixture pins the dirty tracked state, bundles its tiny synthetic history
and copies only `extra`. It checks the parent revision, task HEAD, staged and
unstaged versions of the same file, selected untracked contents and absence
of an unrelated file. The bundle contains the complete synthetic repository.
Do not use this bundling strategy to export a private repo.

## Run on a second host

Use a trusted configured Rex host. Install the same CLIs, Git, Bash and Python
there. The driver also looks for executables under `node_modules/.bin` in
the destination directory. Sign into Codex with the same account independently.
Create a private directory with `mktemp -d /tmp/taskpoc.XXXXXXXX` on the
destination. Use only a fresh directory for each attempt.

On the laptop, change into the directory printed by the local script. Review
`transfer/` including the bundle before copying. Set `host` and `remote` to
the Rex host label and the new remote directory. Run one of these commands.

```sh
# Live Codex, local test provider for Claude and OpenCode
bash "$poc/rex.sh" "$host" "$remote"

# Alternatively, with independent Claude login on the destination
bash "$poc/rex.sh" "$host" "$remote" --live
```

The driver creates a new Rex session with the same logical name. It copies
the fixture and two Python files, reconstructs the parent and child, then
compares the saved and current source windows before replaying each tab.
The final check compares the title, split direction, ratio, pane labels and
focus. Look for three `true` results and matching verified session IDs.
The agent panes are completed CLI probes kept open for inspection. The lower
shell is live. The source windows remain for rollback. After inspection,
close only these disposable sessions by the printed IDs and remove the
temporary directories. Claude's live mode retains its normal project history.

## What travels

| CLI | Saved representation | Restore and verification |
| --- | --- | --- |
| Codex | UUID, selected rollout metadata, two message records and an account fingerprint | Compare account fingerprints, use fresh host metadata from a neutral turn, rebuild ordered records and run `exec -C … resume UUID` in an isolated Codex home. Check the returned UUID, remembered marker and file value. |
| Claude Code | Session ID, two message UUIDs and linked text records | Create a new JSONL file under the encoded destination cwd, rebase cwd, then use `--resume` and verify the returned session ID. |
| OpenCode | Native `export` JSON without the permission field | Validate the fixture root commit, update directory and message paths, run `import` in a fresh data home and use `run -s` with the original ID. |

The loopback provider requests a real Read tool call. The harness checks
that the CLI sends the remembered message, previous ACK, new request and
tool result together. This exercises history loading and tool execution
without claiming that a model understood the exchange. No credentials are
copied between machines. Temporary Codex homes link to that host's own login
only during a command. The account fingerprint, paths and IDs remain private.

## Limits

* Native storage formats can change. The Codex and Claude adapters deliberately
  retain only the fixture's two messages. Tool histories, attachments, long
  conversations, compaction, forks and running turns need separate coverage.
* The fixture records a known primary checkout, parent, base, child and relative
  terminal path. Git alone can't infer the creating worktree later. Production
  integration must capture those at creation, including any originating agent
  and pane IDs. There is no automatic lineage tracking in `gwt` yet.
* The layout covers a vertical agent and shell pair. Programs restart. Other
  tabs, arbitrary layouts, scrollback and in-memory process state aren't copied.
  The test uses isolated histories and never merges diverging conversations.
* Only run these scripts on your own fresh fixtures. The code trusts the
  generated paths and records. It is neither a general importer nor a scanner
  for secrets. No user worktree, branch or active Rex tab is closed by the test.
