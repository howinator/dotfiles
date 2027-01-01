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

### Scope check for #101

Compare `git diff 7920174a 3c352634 -- rex-tools/src/pr_cache.rs` with
the cancellation probe above. The new overlay consults only the latest
job. Cancellation on the same head can replace an outstanding action
with Merge ready. Block this because the new ranking misdirects the user.
A later fix that clears a warning and then restores it on a partial refresh
needs its own before and after evidence. Do not attribute that regression
to the first head.

Requiring a new shared cache architecture is optional. The changed overlay
can retain the last applicable verdict without that redesign. Likewise,
the first Lua diff only changes a tie breaker. A pre-existing Lua omission
needs evidence of a newly misleading result or an explicit parity requirement
to block. Ask the lead if the intended surfaces are unclear.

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

## Repeat replay with per-finding evidence

I exported the two early heads and saved provisional findings before
reading the comparison above. This was a targeted manual replay. The
request named the #101 cases, and a preliminary search of this document
for commit IDs exposed a reference to nested pickers and a later timestamp
comparison. The probes used only early code. Treat the counts as a check
on grouping and attribution, not a blind estimate of model performance.

### #101 at 3c352634

**Rule.** Preserve unresolved local work consistently across actions,
badges and attention order until relevant evidence supersedes it.
Start with an open, clean, mergeable, non-draft PR, passing checks and
no pending review. Append either local verdict for head A, then optionally
a cancelled job. Vary the cached row as below. Run
`pr_cache::with_reviews` → `priority::pull`, `pulls::status` and
`priority::work` with an idle owner. In Lua feed the corresponding jobs
and cached aggregate to `projects`, `snapshot` and `pr_icon`.

| Input | Verify merge action / rank | Changes requested action / rank | Rust badge and Lua result |
| --- | --- | --- | --- |
| A | Verify merge / Failure | Revise PR / Changes | Both green, no Lua alert |
| A then cancel | Merge ready / Merge | Merge ready / Merge | Both green, no Lua alert |
| A stale or incomplete | Refresh PR / Routine | Refresh PR / Routine | Unknown, Lua absent or neutral |
| Missing head | Merge ready / Merge | Merge ready / Merge | Both green, no Lua alert |
| Fresh B | Merge ready / Merge | Merge ready / Merge | Both green, no Lua alert |
| A with failed CI | Verify merge / Failure | Fix CI / Failure | Blocked, Lua CI alert |
| Merged | Finished | Finished | Merged, idle owner stays routine |

Rust ran 28 rows including cancellation crossed with each variant.
Lua used stubbed file reads and aggregate values for the eight cases per
verdict. Its attention navigation uses the snapshot alert to promote a
task. I inspected that branch without running live tab navigation.

**Grouped result.** Four related failures surfaced together for both
verdicts (8 supported verdict/case pairs). A cancellation displaced the
last relevant job in `pr_cache.rs`. Partial evidence hid the action in
`priority.rs`. Green Rust badges contradicted the action in `pulls.rs`.
Lua ignored completed local verdicts in `codex-status.lua`. A ninth
supported case lost merge uncertainty without a head. Retain verification
there. Require a matching head before asking for a revision.

I counted two unsupported predictions as false positives (2 of 11).
A known new head retires the earlier merge warning, and missing identity
alone did not establish a new PR regression in GitHub readiness for a
changes request. The latter readiness behavior was already in the base.
I missed active review or fixing masking CI, pending CI masking required
review, and the URL-only active overlay. I did not exercise durable
resolution followed by evidence loss. Exclude later receipt, timestamp
and Lua resolution regressions from this head's score.

### #116 at 65be6eda

**Rule.** Each picker dispatch contributes one attempt with its actual
outcome. In a temporary HOME, open Sessions, then open and dispatch a PR
picker successfully and a file picker with `terminal::CANCELLED`. Close
each visit. SQLite contained one action and one cancelled attempt, each
linked to its opening. The binding table showed two attempts and two
successes for PR, two attempts and one success for file. In
`usage/report.rs` an opening with a binding contributed a success before
the receipt. Cover both outcomes together and keep menu visits separate.

**Build rule.** Every supported build fixture must include the inputs
that define compile-time variables. Building the source subset copied by
`tests/rex-perf.py` failed with undefined USAGE_BUILD and USAGE_INVENTORY.
The full export built. Include build.rs and the Lua fingerprint input.
This was a new build regression, independent of the picker issue.

Both related counting manifestations were caught together (one root
cause), plus one build blocker, zero false positives among those two
blockers. The parent appeared abandoned, but my synthetic dispatch lacked
a real parent action so I withheld that finding. I missed the ancestor,
filtered loss, pause/clear, migration, marker and Lua timing issues listed
above. Exclude recovery for later preview data and count duplicate reviews
of one head only once. No live usage, delivery or merge path was tested.

## Shipping decisions after #140

I checked the two original reports and their task requirements against the
historical source. I then gave Codex five independent cases together, with
the observed behavior and relevant requirements but no expected verdicts.
This tests severity judgment given a finding. It does not measure discovery
or establish how often a GitHub timing window occurs.

The table records the gpt-6.2-sol run at medium effort with the shared
investigation, blocker and suggestion instructions and one Rex report
schema per case. An earlier free-text run with gpt-6.3-astra reached the
same decisions. Both were isolated, read-only evaluations.

| Case | Verdict | Reason given by the reviewer |
| --- | --- | --- |
| #96 at 70f27482, active rerun with stale failure | Changes requested | Overview must explain the stop and next action. Investigating a failed check is the wrong action while the required attempt is running. |
| Same timing, accurate status and clear instruction to confirm after green, no automatic continuation promised | Approve with suggestion | Recovery costs one confirmation. Preserving it is optional and depends on the original authorization and current checks. |
| Every ordinary submission during pending checks reports failure | Changes requested | The normal workflow systematically sends users to investigate healthy checks, even without a specific messaging criterion. |
| Stale success permits submission during the rerun | Changes requested | A later result cannot protect a merge that already bypassed required verification. |
| #101 at 3c352634, overlapping human and routine signals | Changes requested | Required review, a replacement head's failure and unresolved merge verification each lose their required next action. |

In #96 review 37ba34f9c49f the original blocker cited both reconfirmation
and false failure. At that head, `github::rebased_gate` returns early for
a failed rollup. Parked reconciliation finishes M and queues diagnostics.
The verification worker can hit the same gate before `ci::snapshot` checks
Actions. A safe retry after green limits recovery cost, but the diagnosis
defeats the explicit Overview requirement. The replay found no reason to
relax final submission checks.

In #101 review 750f31cbb846 the first two blockers were pending CI hiding
required review and a URL-only review masking the new head's failed CI.
The replay also included the cancellation probe above. The reviewer kept
the shared cache redesign optional and classified the older sidebar
omission as existing.

I passed the five structured outputs through the isolated review worker
with simulated GitHub. Four requested fixes. The accurate retry case
merged in round one with S1 pending for planning. The daemon fixture
delivered that suggestion's report pointer to a simulated owner with a
verified planning receipt and unchanged Auto state. No live merge or
owner message was involved.
