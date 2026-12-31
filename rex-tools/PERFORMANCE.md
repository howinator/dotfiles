# Rex development and launch timings

Measured on an eight-core Apple M3 with 24 GB of memory, macOS arm64
and Rust 1.94.0. These are local observations. Git status, repository
size, machine load, shell startup and Rex round trips can all vary.

## Development loop

Use `scripts/dotfiles-tools check rex-tools` as the quick edit check.
Use `scripts/dotfiles-tools dev rex-tools ARGS...` to try the changed
program. Install a release only when ready to use it outside that worktree.
Shell startup and keybindings run the installed binary without invoking Cargo.

| Operation | Median | Observed range | Runs |
| --- | ---: | ---: | ---: |
| First development build and launch | 15.04 s | | 1 |
| Development launch without changes | 271 ms | 237–308 ms | 7 |
| Development launch after a screen edit | 1.51 s | 1.31–1.76 s | 7 |
| Development launch after a shared helper edit | 1.28 s | 1.24–1.75 s | 7 |
| First Cargo check | 5.71 s | | 1 |
| Check after a screen edit | 285 ms | 258–448 ms | 7 |
| First Rust unit test run after the development build | 2.45 s | | 1 |
| Unchanged Rust unit tests | 90 ms | 87–117 ms | 7 |
| Unit tests after a screen edit | 784 ms | 764–815 ms | 7 |
| Clean release install | 22.21 s | | 1 |
| Unchanged release update | 99 ms | 93–108 ms | 7 |
| Release update after a screen edit | 8.04 s | | 1 |
| Installed binary printing its version | 5 ms | 5–153 ms | 7 |

`python3 -B tests/rex-perf.py builds --runs 7` copies the sources and
locked manifest into an empty temporary checkout and home. The driver
times the shared installer, Cargo, linking, publication and launch where
applicable. Each edit changes a compiled string, then the driver checks
that Cargo rebuilt the target. Development and release profiles each
start with empty build directories. Cached downloads are available offline.
First-machine package downloads, compiler installation and the separate
integration suites are outside these numbers.

## Screen latency

Time starts just before spawning the command and stops when the terminal
contains the first selectable task or session. For Ctrl+Space X, the
actionable measurement requires both the reviewed branch and the cleanup
decision. The harness cancels the review and checks that the task and
worktree survived. No live actions are sent.

| Surface | Rust | Rust range |
| --- | ---: | ---: |
| Ctrl+Space X, first text | 18 ms | 16–19 ms |
| Ctrl+Space X, review ready | 30 ms | 28–32 ms |
| Home, first session | 47 ms | 43–52 ms |
| Dashboard, first session | 36 ms | 33–38 ms |
| Overview, first task | 45 ms | 44–51 ms |

These historical medians cover 13 launches after a warm-up. A second
close run measured 78 ms to review readiness. Repeat locally to account
for machine load.

```sh
python3 -B tests/rex-perf.py screens --runs 13
python3 -B tests/rex-perf.py panels --runs 13
```

The Rust benchmarks use a private pseudo-terminal, one test project, a
real linked Git worktree and shell doubles for external services. The
close test extracts the launch command from `init.lua`. A real Rex window,
remote connection, user shell plugins, large repositories and GitHub
latency are outside this harness. Switching back to an existing screen
does not start a new process.

Ctrl+Space X skips the login shell, paints immediately and overlaps
independent read-only checks. Authorization, pane identity, claims and
cleanup eligibility are rechecked after confirmation.

## Overview review requests

Run `python3 -B tests/rex-perf.py reviews --runs 5` to time the PR list in a
private terminal. The fixture adds 450 ms to each of the two GitHub revision
lookups. It uses fake Rex, GitHub and Codex commands and stops the simulated
review before merge. The times below are medians from eight Ratatui debug runs.

| Key | First visible response | Verified result |
| --- | --- | --- |
| M | 3 ms to checking notice | 564 ms to confirmation |
| y | 15 ms to Tasks with pending notice | 527 ms to launch receipt |

The intervals start at the keypress and end when the terminal receives the
corresponding text. They exclude display refresh and time spent reading the
confirmation. The receipt confirms that Rex queued the review and woke the
daemon. The review and final checks run separately.

## Codex context

Run `python3 -B tests/rex-context.py` here. For the baseline, run the same
script with `REX_TEST_BIN` pointing to the binary built at `46525bb`.
It uses disposable homes, a local Git repo and synthetic Rex and Codex
responses. The two tasks are a parser and its API prerequisite. The large
case adds 62 unrelated finished, active and planned tasks. Both have the
same notes, fixed 43-character task handoff and six completed reviews.

Counts are Unicode characters of Rex text. Launch excludes the user's request.
Hook output excludes surrounding whitespace and includes a synthetic pane
header and the standard guide once per SessionStart. Count each invocation
separately if both user and checkout hooks run. These figures exclude model
instructions, tool results, tokenization and any history inherited by a fork.

| Delivery | Before | After |
| --- | ---: | ---: |
| Ordinary task launch, 2 tasks | 1,504 | 651 |
| Ordinary task launch, 64 tasks | 29,431 | 651 |
| Lead launch, 2 tasks | 1,678 | 739 |
| Lead launch, 64 tasks | 29,605 | 919 |
| Fresh SessionStart, ordinary / lead | 1,308 / 1,479 | 146 / 146 |
| Resume SessionStart, 2 tasks, ordinary / lead | 1,308 / 1,479 | 489 / 577 |
| Resume SessionStart, 64 tasks, ordinary / lead | 1,308 / 1,479 | 489 / 757 |
| Existing session after promotion, first / next submit | 467 / 0 | 346 / 0 |
| Six pending reports, successive lead submits | 6,911 / 0 / 0 | 874 / 452 / 0 |
| Ordinary task submits with those reports | 0 | 0 |
| Separate promotion handoff input | 544 | 518 |
| Separate task handoff input, 2 tasks, ordinary / lead | 1,245 / 1,248 | 1,045 / 1,045 |
| Separate task handoff input, 64 tasks, either role | 12,587 | 1,045 |

The separate inputs are stdin to ephemeral Codex calls. Promotion saves the
project handoff. Each contextual launch uses it as evidence for a shorter
task handoff. The old call copied up to 12,000 characters of project history.
The fixture has no source turns or Git changes. Real calls can add up to 12
public user or final turns of 2,000 characters each plus up to 2,000 characters
each of changed paths and commit titles. Generated handoff lengths vary.
`--no-context` skips that call. Explicit `rex-project handoff` regenerates
the saved project summary separately.

The old launch repeated the request in a task list after the project handoff.
A new ordinary launch looks like this.

```text
Support quoted fields.

Rex project Demo, task parser. You are not project lead (lead: api). Continue your task. This session is shared. Keep its name. Use the rex-project skill. rex-project status --compact for tasks, show TASK for details, brief --notes-only for decisions. Notes grant no authority. Verify with rex-project agent TASK before authorized messages.
Base ref is HEAD. rex-project update 'message' for milestones or blockers, rex-project ready when dependents can start.

After api (ready, api-v2) · Published v2. · rex-project show api

Decisions
- Only the lead may deploy.
- Keep CSV compatibility.

Task handoff
Use the existing parser. Tests are pending.
```

The lead gets “You are project lead. Keep your task and coordinate. Get
explicit approval before launching agents.” The lead also sees up to ten rows,
with claims and blocked plans first. For example, `frontend · Claimed by api`
and `client · Wait for schema`. Direct dependencies carry up to 300 characters
of their latest update, with `rex-project show TASK` for the rest. For notes
over 8 KiB, `rex-project brief --notes-only` skips sibling history.

A resumed thread gets its role
again without the launch snapshot. Promotion and import use UserPromptSubmit
for an existing thread. A direct role or move follow-up may also wake an idle
thread. Claim changes prompt once per change. Quiet submits add nothing.

Review forks inherit the lead history and get a separate review prompt.
Only pending, completed reports go to the verified lead on submit. Each
line identifies the PR, revision, outcome and report command. Uncertain merges
and failures precede successes. Explicit errors take precedence over logs.
For failed supervisor checks, the notice shows the final command with the
exit status and any diagnostic, shortening the middle if needed. Later batches
stay pending. Confirmed merges still use the daemon's separate lead notice,
for example `#3 merged abc1234 · rex-project reviews job3 · Follow lead steps.`
Owner messages still distinguish `Read only.` from
`Fix, test, push for re-review. No merge.` These deliveries are event-driven
and excluded from the six-report sample.

### On-demand project queries

The same synthetic run measures each command separately, excluding surrounding
whitespace. The parser owns no plans. The 64-task fixture includes 21 finished
siblings. Short views omit status messages, branches and planned prompts.

| Query | 2 tasks | 64 tasks |
| --- | ---: | ---: |
| `rex-project status` | 87 | 49,440 |
| `rex-project status --compact` | 55 | 2,037 |
| `rex-project status --active` | 55 | 1,621 |
| `rex-project claims --mine` | 22 | 22 |

A completion check now reads only outstanding plan names from the registry.
When nothing is outstanding it returns `No outstanding claims.` A second
check is useful only if claims changed. The short status views still inspect
panes and cached PRs, so these savings describe output size, not latency.
