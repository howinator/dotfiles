# Checking the review guidance against earlier PRs

Use the first reviewed head and its base. Give a reviewer only that diff,
the checkout and the independent review prompt. Ask for the invariant,
a few high-risk interactions and observed results before opening history.
For a repeat evaluation, withhold the comparison below until then.

I ran the probes in temporary exports of the early commits with isolated
data. No later tests, reports or fixes went into those checkouts. I already
knew the later findings from the task brief, so this is a retrospective
check of which defects were observable. It cannot measure how often a
reviewer would discover them unaided.

## #101 · 7920174a to 3c352634

A local action that still needs human attention should stay visible until
authoritative evidence resolves it. The action, readiness icon and tab
should agree.

- I ran the original `pr_cache::with_reviews`, `priority::pull` and
  `pulls::status` with a local merge uncertainty or changes request,
  varying cancellation, complete or partial data, and matching, changed or
  missing heads. With a green matching head, both actions had a green
  icon. A later cancellation changed both actions to Merge ready.
  Partial data changed both to Refresh PR. Missing head data could also
  produce Merge ready. The Lua overlay read active jobs and GitHub
  problems without either local verdict.
- Crossing review and fixing activity with CI showed Agent fixing and
  Agent reviewing hiding failed CI. Required review with pending CI
  showed CI pending. A separate check in `pr_cache.rs` showed the active
  overlay keyed only by URL, even after the head changed.
- The first matrix missed transitions across successive authoritative and
  partial refreshes. The timestamp comparison in c2d473ca assumed a local
  activity time. That specific legacy failure and the return of a cleared
  warning required later resolution logic. The later Lua implementation
  needed the same sequence tests. Trace one PR through all renderers and
  replay loss of evidence after resolution.

There were 10 changes-requested reports through 5d7758b2. The inspected
history also had two later blocked heads and six skipped attempts.
The skipped attempts add no evidence about review quality.

## #116 · 07dffcce to 65be6eda

Count each completed action once. A successful nested action engages its
ancestors. Missing evidence cannot establish abandonment or full coverage.

- I ran the original binary against temporary SQLite events. Two nested
  destination pickers, one successful and one cancelled, yielded three
  successes and two abandoned parent visits. An opening counted as
  success and the receipt updated only the immediate visit.
- A visit from 23:59:59 to 00:00:02 UTC with a loss at 00:00:01 had zero
  abandonments unfiltered and one with `--until` at midnight. Filtering
  hid evidence inside the selected visit. Disable, clear and enable left
  only a resume boundary.
- Source inspection found the post-dispatch Lua timestamp, the missing
  pause boundary when importing a paused period, the append after a
  legacy one-byte marker and the benchmark copy list missing build.rs
  and init.lua. The runtime probes missed those paths. Include migration
  fixtures, a clear during dispatch and a clean build in future checks.
  The original code already exposed these defects. Recovery of combined
  marker records from preview versions concerns data those versions wrote.

Eight changes-requested reports covered seven different heads. Both
reports on c495c785 identified the nested picker issue. The first delivery
was superseded and the second was received. This is one revision, with
no intervening fix to assess. The final review merged 77a78ce7.
