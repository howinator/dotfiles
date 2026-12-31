# Portable task acceptance

Run from the assembled dotfiles checkout for [issue 10](https://github.com/howinator/dotfiles/issues/10).

```bash
tests/portable-roundtrip.sh /absolute/path/to/claug
```

Run as an unprivileged user. Use a clean Claug checkout at `3a6995d0daaf6e51c0c366e6112a93f415002872`,
Go 1.25+ with its modules already cached, Python 3.11+, Bash, Git with
worktrees and OpenCode 1.3.13 on PATH. OpenCode requires macOS with
`/usr/sbin/lsof` or Linux with file leases on the test filesystem. The
script checks the pin in `scripts/rex-task-transfer`, builds and stamps the
binary offline, and runs in temporary homes. No stowing, Rex server, model
endpoint, Claug service, login or host connection is needed. Allow several
minutes for native database checks.

This revision includes controls `614686e`, transfer `282a5ef` and layout
`5a5fc9f` with Linux Claude detection. Use matching scripts and fresh
archives. The runtime checks both the transfer revision and the Claug pin.

## What the command proves

* Eight [historical fixture regressions](task-poc/test_probe.py) run separately.
  Their mocked “live verified” output is an assertion about fixture behavior.
  The [original PoC](task-poc/README.md) and [resume experiments](task-resume.md)
  are historical. Production acceptance never uses their transfer code.
* Real Git and `task-lineage` create a parent and child from `sub`. The test
  saves and reviews the child, runs `scripts/cleanwt` on both and restores
  fresh branches with a new linked parent. It compares HEAD, committed
  content, index, unstaged edits, included and omitted files, session
  associations, terminal cwd, split ratios and focus.
* The host cases drive the production Bash receiver via simulated Rex
  `-S`, `run`, `cp` and pane responses on one filesystem. They use separate
  orchestration homes, a base-only local clone and distinct provider homes.
  Interrupted copy retains the partial stage. Retry uses new paths. Pending
  proof, duplicate and changed source all block close. Only the confirmed
  verified move closes the fixture window. Rollback means retaining the
  source and inspecting partial resources, with no automatic cleanup.
* The actual `rex-task-transfer` calls Claug local session v1 for capabilities,
  inspect, export, import, resume-plan and stopped re-export. For each
  original ID the test checks transferred tool history, reads the generated
  challenge from the mapped cwd, scripts a second tool turn and supplies
  that pane's output to Rex capture. The test never starts an interactive
  agent. A successful check establishes storage and orchestration behavior.
* Each private reservation must match provider, ID, checkout, cwd and
  archive digest and survive the next turn. The separate pinned Claug
  `TestPrivateImportOffline` intercepts HTTP in memory across a restart,
  including hooks, discovery and backfill. It requires zero private requests
  and two positive-control requests. This tests publication guards separately
  from the transfer process.

## Provider evidence

| Provider | Offline acceptance | Lead’s macOS to Linux check | Earlier model evidence |
| --- | --- | --- | --- |
| Claude Code 2.1.358 | Recovery, duplicate and move. Reviewed JSONL, stub login/version, linked Read of missing `previous`, then scripted challenge Read. | Prior linked tool call and fresh linked read. | Live model in historical PoC. Native CLI with loopback model in Claug tests. |
| Codex 0.180.0 | Same three paths. Synthetic account files and version, paginated rollout with successful `cat marker` and fresh command output. | Prior linked tool call and fresh linked read. | Live model in historical PoC. Native CLI with loopback model in Claug tests. |
| OpenCode 1.3.13 | Recovery. Native offline import/export and SQLite writer checks. Scripted second exchange via native import. | Prior assistant context and fresh linked read. | Test provider in PoC and native CLI with loopback model in Claug tests. No live model claim. |

The lead used real Rex hosts, Claug `3a6995d` and four panes (Claude Code,
Codex, OpenCode and a shell). Test launchers adapted interactive plans to
native headless resumes with isolated synthetic profiles and loopback models.

* **macOS to Linux move at `bb59b39`.** All three agents completed linked
  reads and re-exported under their original IDs. Explicit close affected
  only the recovered synthetic source tab. The sibling and destination
  survived. The lead then removed both nested worktrees and branches
  with `cleanwt`.
* **Local macOS restore at `282a5ef`.** The earlier `bb59b39` restored the
  isolated HOME but failed foreground verification on macOS. Moving job
  control into the Bash wrapper with `set -m` fixed detection. The lead
  saved a fresh equivalent archive at `282a5ef` and verified a full
  four-pane restore into a new clone containing only the shared base.

Both checks matched staged, unstaged and selected file bytes, lineage and
terminal cwd. The earlier `8fb517e` host check also verified prior assistant
context for all three agents and historical linked calls for Claude and
Codex. Signed-in interactive use and a move with live services remain unproven.

The offline turns use
Claug's reviewed provider testdata. [OpenCode seed](portable-opencode.json)
expands its `ses_one` fixture with required native metadata and no permissions.
The scripts substitute the physical checkout and Git root commit for ROOT
and PROJECT. Only the version probe is cached after checking the executable.
Direct fixture imports and exports use `--pure` and an empty mode 0500
`$XDG_CONFIG_HOME/opencode` under each disposable home. OpenCode 1.3.13
can otherwise attempt npm plugin installation even with `--pure`.

## Independent live-host fixture for the lead

Use [host preparation and verification](../docs/task-transfer.md) on both
sides with the same assembled scripts and Claug pin. Use disposable accounts,
new private profiles per provider and independent local authentication.
Keep transcripts and IDs private. Do not copy any login or use the historical
PoC transfer commands.

1. In an empty disposable primary repo commit `sub/file` containing `initial`
   on main. Prepare the second primary clone at that exact base. From
   `sub` create a parent via `gwt parent`, then from its `sub` create
   `gwt child`. Confirm parent IDs with `task-lineage lookup`. Commit
   `committed` with `child change` in the child. Stage `sub/file` with
   `index`, overwrite with `unstaged`, and create untracked `extra`
   and `omitted`. Include only `extra` during review.
2. Use a tiled shell at the child root and two stacked agent panes in
   `sub`, focused on the first agent. Repeat with OpenCode separately.
   For each agent create a synthetic `previous` file in its cwd containing
   a distinct random value. Ask it to read the file and answer only ACK.
   Stop normally and remove the file. Record the exact native ID and
   value privately. Reject unsupported histories or active writers.
3. From another tab use **Ctrl+Space T** to save and privately inspect the
   Git changes and linked historical tool output. Compare the approved
   digest. First duplicate to the prepared host. Check IDs, layout,
   focus, branch, HEAD, `git show :sub/file`, disk contents and omitted
   paths. Ask each agent for its previous tool result without giving the
   value, then for the contents of its unique verification file. Run
   verify while visible, exit agents and verify again. Check private
   reservations and absence from publication. Duplicate must stay open.
4. Repeat move with fresh paths and profiles. Try a pending close and
   a changed source before considering a separately confirmed close.
   Preserve all evidence on failure. Use a separate disposable run for
   local recovery after saving and cleaning child then parent. Confirm the
   replacement parent ID and repeat both read checks. Record host OS,
   versions, provider, model type, result and refusals separately.
