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
