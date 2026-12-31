# Move a synthetic task between Rex hosts

> **Historical experiment.** Use [production transfer acceptance](../portable-roundtrip.md)
> for current checks. The commands below predate Claug integration.

This proof of concept uses real CLI session IDs and real Git worktrees.
It tests a text exchange for each agent and an additional tool exchange
for Claude. Only use it with its own synthetic fixture. Do not point it at
real sessions or untrusted imports.

## Observed results

All three original IDs survived both worktree removal on macOS and restore
on Linux. All three two-pane layouts matched.

| Agent | Laptop | Devbox |
| --- | --- | --- |
| Claude Code | Live and loopback passed | Live and loopback passed |
| Codex | Live passed | Live passed |
| OpenCode | Loopback passed. Live request hit the free usage limit. | Loopback passed |

On Linux the signed-in Claude CLI resumed the original UUID, recalled the
marker and read the restored file. A fresh Claude process with tools disabled
recalled both values from the same conversation after a CLI update from
2.1.356 to 2.1.358. A second test on 2.1.358 recovered a random value from a
prior laptop tool result, even though the file was absent from the devbox.
The interactive CLI also displayed the imported conversation and both Linux
turns in a new two-pane Rex tab. When launched from the linked checkout it
asked separately whether to trust the primary repository.

## Run on the laptop

Requires Bash, Git, Python 3, jq, uuidgen, Rex, Claude Code, Codex and OpenCode.
The tested versions were Claude Code 2.1.356 and 2.1.358, Codex 0.180.0 and OpenCode 1.3.13.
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
Codex gets a fresh conversation marker per fixture. Its verification requires
a completed command with a zero exit status that reads the absolute path
of the restored file and returns the exact randomized working contents
before the final answer. The follow-up prompt includes neither value.

Claude also reads a random value from `previous` and replies only ACK.
That file is created after the Git bundle. The historical Read result is
the only place in the transfer that contains the value.

After the agents exit, the real cleaner deletes the child and branch. The
script recreates the checkout at `replacement/src` and verifies all three
original IDs there. Each probe is a separate continuation of the saved
conversation. Local verification turns aren't added to the devbox export.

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

### Sign into Claude after a loopback test

Run these commands on the devbox from the fixture directory after signing
in. The live check imports the saved fixture messages into Claude's own
project store. After a failed request, retry only if the file is still
byte-for-byte identical to the untouched seed. The check refuses links,
partial files or any change, including a newly appended turn. Skip that
step if the driver already ran with `--live`.

```sh
export PATH="$PWD/node_modules/.bin:$PATH"
python3 -B probe.py resume claude --live
```

To continue the verified conversation interactively, start from the same
fixture directory. Review Claude's trust prompt if it appears.

```sh
sid=$(python3 -c 'import json; print(json.load(open("transfer/claude.json"))["id"])')
cd replacement/src
claude --resume "$sid"
```

The verifier checks that the imported messages remain intact and matches a
new Read call to its successful tool result, session, working directory,
file path and contents. Run `python3 -B tests/task-poc/test_probe.py` from
the repo root for offline checks including a denied read, a wrong directory,
a mismatched session and an existing transcript.

## What travels

| CLI | Saved representation | Restore and verification |
| --- | --- | --- |
| Codex | UUID, selected rollout metadata, two message records and an account fingerprint | Compare account fingerprints, use fresh host metadata from a neutral turn, rebuild ordered records and run `exec -C … resume UUID` in an isolated Codex home. Check the returned UUID, remembered marker and file value. |
| Claude Code | Session ID, linked messages and a matching Read call and result with a relative file path | Create a new JSONL file under the encoded destination cwd, rebase cwd, then use `--resume`. Verify the ID, historical value and a new read from the destination. |
| OpenCode | Native `export` JSON without the permission field | Validate the fixture root commit, update directory and message paths, run `import` in a fresh data home and use `run -s` with the original ID. |

The loopback provider requests a real Read tool call. The harness checks
that one request contains the original user message, the assistant's ACK,
the follow-up and a Read linked by ID to a successful result for the right
file. An ACK in the user's instructions cannot satisfy that check. This exercises history loading and tool execution
without claiming that a model understood the exchange. No credentials are
copied between machines. Temporary Codex homes link to that host's own login
only during a command. The account fingerprint, paths and IDs remain private.

## Limits

* Native storage formats can change. The Codex and Claude adapters deliberately
  retain only the tested exchanges. Other tool histories, attachments, long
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
