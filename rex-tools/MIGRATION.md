# Native client migration

Keep the existing Lua event loop, client callbacks, status aggregation and session
index. They already run inside Rex. The previous experimental helper introduced
an extra process per view and has been retired. Leave working-directory changes,
shell functions, and the portable Bash host installer in the shell. Replace the
Python clients with a single compiled executable. Do not build during launch.

## Review sequence

1. Freeze the existing command, state, key and label contracts. Use the legacy
   suites, a private copy of the registry and snapshots, and fake executables
   for Rex, GitHub, Codex, ps and lsof. Keep the real application, inbox and
   project registry outside the test environment.
2. Move agent discovery, verification, pane locks, labels and delivery to a
   direct CLI. Test changes between each proof and action, including failed
   responses after a possible submission. Recover through receipts only.
3. Move the project commands and close review. Test on disposable linked Git
   checkouts. Bypass interactive shell startup and overlap independent reads.
   Never cache approval or skip checks after confirmation.
4. Port GitHub transport and cache, hooks, task launches, lead changes, review
   and handoff generation. Keep one-shot authorization and head/base checks.
5. Move Home, dashboard, diff viewer and Overview to terminal clients. Exercise
   key sequences and resize in a pseudo-terminal. Test a fresh installation,
   upgrade and rollback with existing state in an isolated home.
6. Switch entry points, remove the protocol worker and old runtime modules,
   verify the inventory and benchmark first render, startup and build cycles.
   Require separate lead activation. Do not merge or reload in a task tab.

## What to time

Record process start through the first **actionable** close review, excluding
the user's response and Rex's own layer creation. Measure shell startup,
imports, local Git and read-only Rex calls separately for diagnosis. Compare
both versions using the same task and working tree, cancel without closing,
and report the conditions and sample counts. Measure clean cached-dependency
builds in a fresh target directory, no-op builds, incremental source edits,
test builds and release builds. Record toolchain, build profile and machine.
