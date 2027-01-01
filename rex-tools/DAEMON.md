# Rex project daemon

A review can be **Merged** while its lead notification is still **pending**.
The review records a verdict and any merge result. Each recipient has a separate
delivery record. The Rust process that advances both can stop and restart.

Open **i** on a PR or run `rex-project reviews ID` to see the verdict,
recipient states, reasons and delivery IDs. For an uncertain send, inspect
`rex-agent status DELIVERY_ID` and the original pane before taking action.
**Never send another copy to test whether the first one arrived.**

## Why M still requires a live lead

Keep the final live identity check. A named primary CLI writer in the
original pane and process can be verified while /btw changes the terminal
title. Its attached chat and guardians must trace back to that writer.
Discovery needs no composer access. Merge and intervention notices still
require the matching owned title, no attached chat and an empty main prompt.

Codex 0.180.0 can retain the attached writer after **Ctrl+/** or **Ctrl+C**.
For owner feedback and blocked-delivery alerts, require the matching main
title and the main footer (`⌃/ for side`) when an attachment remains. Check
again before paste and before Enter. A missing hint with a retained writer,
a visible side chat or an unclassified lock blocks input. The owner's
`review-ready` and discussion commands with an attachment must come from
the registered main thread with its title visible.

Allowing an offline lead with an unchanged assignment would avoid stopping
a confirmed request after tests. But an unchanged registry cannot prove the
original conversation still exists. The #74 queue persists confirmed merges
and their lead notices together, deduplicates by project and merge SHA and
resumes pending work after daemon restart. A receipt proves a new prompt
reached a thread, never that the lead read it. A crash after GitHub accepts
the request but before local confirmation leaves an uncertain result.
An unreachable lead or an ambiguous paste can prevent delivery indefinitely.

Keep pending notices visible in Overview and the report until resolved.
If delivery stalls, inspect the original receipt and pane, restore access
for pending delivery, and ensure the lead learns of the merge manually if
delivery cannot be verified. Never automatically resend uncertain input.
An offline policy would need durable reconciliation with GitHub and an
acknowledged lead inbox with escalation for unread notices first.

A blocked M made no merge submission. Resolve the reported check and
confirm M again. For an uncertain submission check GitHub first.
The live check supplements the locked leadership, cancellation and expiry
checks, exact head and base, trusted tests and single-use authorization.

## Process lifecycle

[Project commands](src/project_cli.rs) for promotion, Overview and new tasks
ensure a local `rex-tools daemon PROJECT_ID` is running. Submitting a review
also wakes it. [Overview](src/board.rs) checks again on refresh when work is
queued or delivery needs another pass. Standalone sessions need no daemon.

```text
Client opens the project FIFO (a named pipe)
  ├─ Reader present → reuse daemon
  └─ No reader      → spawn daemon → acquire project lock
                                      ├─ held → competing process exits
                                      └─ won  → open FIFO and recover reviews

                         ┌── wake byte or timer ──┐
                         ▼                        │
                   Read registry                  │
                         │                        │
                   Reconcile PRs and waits        │
                         │                        │
                   Claim review or test work      │
                         │                        │
                   Process deliveries             │
                         │                        │
                   Wait on FIFO ──────────────────┘
```

The [daemon loop](src/daemon.rs) reads the registry on startup and after
each wake. The FIFO carries only a wake signal. Requests survive a lost
signal or a failed launch. Reopen Overview to restart a stopped daemon.
No LaunchAgent or polling prompt is required.

- **Work arrives.** The daemon claims queued jobs together under the registry
  lock. Reviews without reusable approval fork Codex. Resolved revisions require trusted GitHub CI for dotfiles or supervisor tests in a
  disposable checkout for other repositories, without launching another reviewer. A finishing worker wakes the loop. The daemon sends a short
  report pointer directly. Checking for work requires no model call.
- **Waiting for delivery.** After reserving a batch, the daemon schedules a
  receipt check in about half a second. Blocked work backs off from 3 to 30
  seconds. A wake signal resets the delay. Idle projects skip writer scans.
- **Shutdown or upgrade.** About once a minute, when no review is running,
  the daemon checks that the Rex session still exists. It exits if the
  session is gone. Between reviews it can re-exec an atomically replaced
  binary. The project lock allows only one active daemon per project.

## Branch reconciliation

The daemon checks the shared PR snapshots every 15 seconds and after a
confirmed M merge. It refreshes project data through the same batched
GitHub cache as Overview after 30 seconds and roughly every minute thereafter.
Manual refreshes and new tracked PRs feed the same reconciliation loop.
Network calls run outside the registry lock.

[The shared cache](src/pr_cache.rs) deduplicates github.com repository and PR
keys across projects, Home, Overview and CLI. Each detail alias includes
the commit OID, rollup state, review count and fork flag. A and parked
waits share those aliases in batches of eight. A nonzero `gh` exit can
still carry usable sibling results when every GraphQL error names a
requested alias. Errored aliases receive no observation timestamp. An
unscoped error or unexplained failure invalidates the batch.
For open dotfiles PRs, the
cache reader verifies the head against the live ref and uses the base ref
target, just like the display and live worker. Both waits recheck observation
order under the registry lock. Parked, Auto and uncertain submission edits
also hold the publication lock from that check through registry replacement.
Publishers release it before badge updates and never take the registry lock.
A newer hook or refresh invalidates the older batch, including any failure it would have reported. Unknown
mergeability before review keeps A waiting within its round and deadline.
M stops and needs fresh confirmation. Submission, rebase validation and owner
readiness retain live checks. Cached or partial responses cannot manufacture a new request
start time. Manual refresh respects rate-limit pauses.

[Local observations](src/observations.rs) store a timestamped action and
the last successful detail response separately. A confirmed create or
reopen displays Open immediately. Explicit tracking and creation associate
a PR with the acting task. Close, reopen, merge and push update shared
evidence without adding the acting task to the PR’s owners.
Failed commands, queued merges and enabling auto-merge provide no merge
receipt. Close, reopen and merge predictions require a github.com PR URL
or a host-qualified `-R github.com/OWNER/REPO`. A hostless success message
can refer to the same repository and PR number on another host. Pushes
need one GitHub destination in Git’s `To` line
and a matching branch and commit update. Ambiguous output waits for the
next refresh. A confirmed push drops old CI, review and mergeability. A response
started earlier cannot undo a local event, even across restart. Publication
uses a short separate lock so hooks can update snapshots during a request.
Local predictions lack GitHub timestamps and never settle submissions.
Merged history is reused. Recently closed details rest for an hour unless
forced or branch discovery shows a reopening.

The isolated attention fixture uses two requests for cold discovery plus
two PR details, zero for another warm view, and one for forced refresh.
For eight due waits, separate reads previously required eight calls per
pass. A cold detail batch needs one, a warm pass zero. The additional
scalar fields introduce no new GraphQL connections. The fixture counts
requests and aliases. Actual GitHub point charges depend on the response.

Each project stores [branch observations](src/daemon/branches.rs) by full
PR URL in `branches`. Each record includes head SHA, base name and SHA,
owners and the last condition. Closing the PR removes the observation.

| Observation | Daemon action |
| --- | --- |
| Unknown or stale | Keep prior alerts visible. Wait for fresh evidence. |
| Clear or behind | On a merge event, check ancestry, overlap and prospective conflicts for affected siblings. |
| Conflicting | Even without a merge event, queue the task owner unless a request covers this revision or a review is active for the PR. |
| Closed | Skip delivery. Recheck the live PR before any pending send. |

A merge scan tracks unresolved PR URLs and the IDs of tasks whose snapshots
are missing, stale or incomplete. A fresh empty snapshot completes a task.
The daemon saves both sets with the merge trigger and the requests it queued.
After a restart it revisits only these siblings, even if the original merge
has disappeared from the cache.

Impact predictions and merge scans compare the raw NUL-delimited pathname
bytes from Git so whitespace and non-UTF-8 names retain their identity.

Stack order follows the child's live base branch in the same repository.
Manual, conflict and merge requests share that ordering. The child lookup
also fetches open PRs associated with its base ref, even on the first scan
with no local requests or parent task. When no parent is open, Rex checks
the most recently created closed or merged parent on that ref. At every
depth, including the first lookup, the repository default branch ends the
stack before Rex considers associated PRs. An outgoing release PR from
that branch cannot hold up a feature targeting it.
Each additional lookup must match the previous response's PR, branches
and commit IDs. Cycles and changing endpoints stop delivery. A pending
ancestor holds every descendant while its owner binding remains valid,
even when the agent is temporarily unavailable. Detachment, task closure or a
changed worktree, branch or owner supersedes the standalone request. Rex
keeps attempted delivery receipts and drops unsent feedback.
A single current parent takes precedence. An ambiguous or incomplete lookup
blocks delivery. Rex checks the parent head against the child's live base
SHA and verifies ancestry before proceeding.
The same evidence can release a child after the parent PR merges or closes.
If the tips disagree or ancestry is missing, an open parent stays pending.
For a merged or closed parent, Rex blocks delivery and suggests where to
retarget the child. The next scan follows the child's actual base.

[Rebase requests](src/rebase.rs) live separately in `rebases`. A request
can be scanning, waiting on a parent, blocked, requested, done or aborted.
An explicit standalone abort suppresses manual, conflict and merge notices
for the same PR, head SHA, base branch and base SHA across restarts.
Use `rex-project rebase --resume ID` to release it. A changed revision is
eligible independently. Cancelling M ends its grant and preserves delivery
receipts without cancelling independent requests.
When a delivered request is superseded by a new head or base, its
receipt stays with the original revision. The daemon can request the new
conflicting revision independently. An owner notification
confirms delivery only. A standalone rebase never creates a merge grant.
A predicted conflict alone cannot authorize an edit or merge.

If a live check closes an unsent conflict request, a newer GitHub observation,
a transition back to conflicting or a daemon restart can return it to scanning.
Rex checks the PR again before delivery. If ownership changed and the
superseded request was never attempted, discovery builds a fresh request
for the current owner. The normal live owner and revision checks still apply.
An unchanged cache alone cannot loop the check. Aborts and delivery attempts
remain recorded and prevent automatic resubmission.

## Verified remote task tabs

The source project remains the only coordinator. After explicit review and
successful native restore verification, the transfer caller may call
[`portable_project::enroll_verified`](src/portable_project.rs) with
`ProjectId`, `TaskId`, the source window ID, configured Rex host label,
destination session and window IDs, and the full list of destination block
IDs. Call outside registry transactions. Enrollment rechecks the registered
source and live destination before saving the binding and waking the daemon.
A wake failure can leave the verified binding on disk. Repeating duplicate
enrollment rechecks the same destination and returns the same opaque
`Binding`. Keep this serializable handle with the owner's private transfer
record. Enrollment is explicit. It never authorizes closing the source.

### Binding lifecycle

For a duplicate, stop after enrollment. For a reviewed move, call
`begin_move(&binding)` before closing. The caller owns authorization, live
identity checks, the close itself and independent verification of its result.
Only after a confirmed intentional close call
`finish_move(&binding, MoveOutcome::VerifiedSourceClosed)`. On known failure
use `MoveOutcome::Failed`. If interrupted, reconcile the original operation
before reporting an outcome. Never repeat a close based on this cache.

The [transition function](src/portable_project/lifecycle.rs) separates
program status from binding state. A probe checks the full destination.

| Current state | Event and guard | Effect |
| --- | --- | --- |
| Unbound or duplicate (including backoff) | Enroll, original source registered | Probe and save active duplicate |
| Active duplicate | Begin move, original source registered | Probe and enter moving with no status |
| Moving | Repeat begin with original source before expiry | Keep the original deadline |
| Moving | Verified source close within 120 seconds | Probe and save active moved |
| Moving | Failure or timeout | Retire |
| Moving | Restart or tick before expiry | Wait without polling or exposing status |
| Moved (including backoff) | Repeat confirmation | Keep |
| Active or backoff | Due poll succeeds | Save fresh status in the same mode and clear failures |
| Active or backoff | Poll disconnects | Hide status and back off in the same mode, retiring on failure five |
| Duplicate | Source window disappears from registry | Retire |
| Any binding | Owner or task changes, task finishes, or probe detects replacement or closure | Retire |

The owner project, session and unfinished task must still match. Only moving
and moved tolerate removal of the registered window. The original ID may
remain in the registry after a close. Neither case proves a move. A new
window ID invalidates the binding. Control probes that cannot connect return
an error without advancing state. Retry confirmation within the original
deadline only with independent evidence.

Other transitions fail closed. Retirement removes the row. Re-enrollment
creates a fresh generation. Stale handles fail and late poll replies cannot
overwrite newer rows. The adapter rechecks ownership and compares the full
row under the sidecar lock after probing. On restart it rejects malformed
IDs, duplicate destinations or generations, invalid counters, unknown
fields and inconsistent status and state. The daemon never replays a close.

### Observation and retry

The owner keeps up to 32 bindings in its private project directory in
`portable-tabs.json`. Each stores the routing IDs, host, generation,
observation time, failure count and optional status. A separate thread
uses `rex -S HOST do` with a [read-only probe](src/portable_project.lua).
Only destination IDs go into the script arguments. It checks the session,
window and exact terminal block set (1–64 panes), then returns those IDs
and one program status. A live background tab counts even when unfocused.
Blocked takes precedence over error, working, done, idle and unknown.
The probe never requests prompts, paths, transcripts or free-text updates.
There is no remote registry, daemon installation or file or history transfer.

- The worker starts due probes concurrently, at most one per binding and
  32 per project. Each publishes independently. A batch of unreachable
  destinations costs one six-second command timeout in parallel. The worker
  joins the batch before the next pass and counts elapsed time toward the
  five-second polling interval. Successful checks are due again after 15
  seconds. No registry or cache lock spans a probe. The review loop only
  signals the worker through a nonblocking channel.
- A disconnect clears the observation. Retry delays are 30, 60, 120 and
  240 seconds. The fifth consecutive failure retires the binding. Restart
  resumes the saved deadlines. A closed or replaced tab, changed source
  binding or finished task retires the entry on detection. Enroll again
  explicitly after retirement.
- `portable_project::status(project, task, host, window)` reads the owner
  cache without contacting Rex. Observations expire after 30 seconds and
  cannot grant authority or prove a restore.

Run `CARGO_BUILD_JOBS=2 cargo test --locked portable_project` from
`rex-tools` with LuaJIT available. Tests use temporary state, fake transport
and a simulated Rex API.

## Review and merge state machine

### Attempt transitions

[The Rust transition function](src/reviews/machine.rs) accepts a mode, phase,
evidence and event. It returns the next phase and one effect or rejects the
event. A terminal effect stores an outcome in place of the active phase.
The registry adapter compares the saved attempt again under lock. Preparing a
request, taking a snapshot or displaying a badge never consumes a grant.

| From | Event and guard | Next state and effect |
| --- | --- | --- |
| Queued, configured, remote or legacy Starting | Claim under the registry lock | Reviewing. Reserve one worker before starting work. |
| Reviewing | v verdict on the verified revision | Finish with the verdict. No submission. |
| Reviewing | M or A approval, clean main at confirmation and start, new conflict on advancing main | WaitingForOwner. Save the linked rebase and its one owner request together. |
| WaitingForOwner | Original owner attests the pushed SHA after verified delivery and Git validation | WaitingForChecks. Pin the resolution independently of the reviewed SHA. |
| Either parked wait | Missing evidence or pending CI | Keep the wait and deadline. Schedule another observation. |
| WaitingForChecks | Exact resolution passes gates | ReadyToVerify. Reserve no worker until a slot opens. |
| ReadyToVerify | Claim with the approved binding | Verifying. Test the resolution without forking again. |
| Reviewing or Verifying | M or A approval, trusted CI or supervisor tests, live identity and exact GitHub gates | Merging. Persist submission before one worker PUT with the target SHA. |
| Reviewing | m with current GitHub approval on this SHA, positive CI and live gates | Merging. No local fork or supervisor. Graphite rejects m. |
| Merging | Confirmed merge and valid commit | Merged. Queue owner receipts and one lead notice per project and merge commit. |
| Merging | Lost response, crash or expiry | Verify merge. Hold further submissions and rebase delivery. Never replay the PUT. |
| Verify merge | Complete GitHub observation started after submission ended | Save evidence by attempt. Open permits new confirmation. Closed or unrelated merge retires the wait. Matching merged evidence completes A once. |
| Before submission | Cancel, lost worker, expiry, invalid ownership or disallowed revision | Cancel or fail. Retire the bound request. Never resume a partially executed fork. |

The worker alone consumes the single-use authorization. **M** can reuse
matching **v** evidence as described below. **A** starts independent attempts.
Graphite requires its configured trunk for local merging and keeps stack
checks on the review path. An approval never moves between A rounds.

### Bounded A policy

```text
Confirmed A → Running ── submission uncertain → Reconcile → evidence or stop
                 ├────── passing merge ───────────────────→ Merged
                 ├────── actionable blocker → Fix → verified owner signal → Check
                 └────── pending gate → Gates                                 │
                                         └── eligible GitHub evidence ────────┘
                                                        ↓
                                    old Next(id) + new Queued in one write
                                                        ↓
                                               fresh Running attempt
```

The last attempt owns the series. A preflight retry on the same head keeps
its round and deadline. A new head or a completed fork costs another round.
The default is six, configurable from one to twelve. Polls back off from six
to 96 seconds. Seven unavailable observations, an expired wait, an unusable
receipt, identity change or exhausted budget stop the series. X retires
pending requests before submission. A merge observed during Fix, Check or
Gates preserves the original verdict as **Merged externally**.

| Evidence | One-shot action | A action |
| --- | --- | --- |
| Actionable reviewer finding | v or M asks the implementer to fix and push | One fix request. Require verified delivery and `review-ready ID FULL_SHA` from the bound pane. |
| Discussion clears every blocking finding | Request fresh review. The previous verdict stands. | Allow the owner to signal the same commit only for the exact discussed head and base. Check both again before queueing. Spend a round and start a fresh fork. |
| Reviewer reports failed or incomplete tests without a blocking finding | Ask for evidence | Stop and notify the lead. Command output alone cannot authorize a fix. |
| Pending CI or unknown mergeability | End ordinary M. A parked resolution waits. | Wait for GitHub. A changed base outside a bound wait requires fresh review. |
| CI failure on the attested resolution | M requests diagnostics only | A requests one fix against the resolution SHA if budget remains. Otherwise stop and notify the lead. |
| CI failure before the last available review | No push from preflight | Wait for a passing rerun on that head. CI alone can clear a CI blocker. It cannot clear a finding. |
| Unexpected head during verification, moved bound base or retarget | Stop | Stop. A new signal cannot reuse the old approval. |

### Persistent evidence and upgrades

| Record | Meaning |
| --- | --- |
| `route`, `merge`, `settings`, `required`, `expires`, `agent`, `owners`, `recipients` | Confirmed mode, test policy and identity bindings. |
| `head`, `base`, `base_oid`, `resolve_once`, `waiting`, `advanced`, `paths`, `resolution`, `require_ci` | Original endpoints and the optional single owner continuation. |
| `state`, `worker`, `thread`, `review_outcome`, `approve`, `passed`, `verified`, `ci_verified` | Attempt phase or outcome, worker record, fork identity, verdict and separate local and trusted CI evidence. |
| `gate`, `observe_after`, `next_check` | Typed failure category, observation cutoff and parked wake time. `phase` and `failure_reason` are display text. |
| `merge_outcome`, `activity_at`, `commit`, `merge_checks[id]` | Submission result, uncertainty cutoff and durable GitHub evidence. |
| `auto.{step,round,limit,seen,until,poll,attempts,failures,blocker}` | Series progress, bounded budget, head history, timers and display reason. |
| `feedback[recipient]` | Independent outbox state and delivery ID. Receipt never proves the fix or grants a merge. |

An absent legacy route means local. Unknown routes and mismatched queue
modes fail before a worker starts. Recovery preserves a malformed active
series in `invalid_auto` for lead inspection. It cannot authorize another
round or prevent a sibling claim. A lost submission still enters Verify merge.

Existing #113 records retain their externally tagged steps. The decoder
recognizes old failure labels only when the typed gate is absent. Existing
#96 waits retain their exact request and receipt. An old A grant without
`resolve_once` cannot acquire it during migration. The common submission
reconciler handles both versions. The former A poller could race the #96
hold, compare the original head instead of the resolution and keep waiting
after fresh open evidence. The former parked failure handler also queued
feedback after A had already chosen the action. Only the attempt completion
path now schedules verdict feedback.


### Live checks and approval reuse

[Review submission](src/reviews.rs) saves the PR head, base, lead identity,
owner tasks and original owner threads before waking the daemon. The limit
is ten worker slots per project and one live attempt per PR. Running workers,
queued jobs and waiting auto-review series reserve slots. Each series transfers
its slot to its next queued job. Parked owner rebases retain the PR and resume
verification only when a slot remains after those reservations.

**v** requests review
only. **M** requires confirmation for this revision. After GitHub preflight,
the worker checks for an approved **v** from the same PR, base branch,
owners, lead assignment and thread. If either SHA differs it requires
the old base to be an ancestor of the new base and the ordered author,
author date and message fingerprints to match. Only then does it compare
the raw commit changes. If those differ, the fork point must advance.
Rex excludes only paths shared by the approved PR and the upstream diff
from the per-path comparison. It records `trusted_resolution` when
accepting edits in those files. Missing evidence or
a mismatch requires a fresh fork. Reuse records `reused_review` and, when
SHAs differ, `reviewed_head` and `reviewed_base_oid`. The new request
keeps its own confirmed head, base and merge checks.
Review outcome,
branch observation and merge progress are independent. The review can
stay approved while the branch conflicts and the merge waits.

```text
Queued → Reviewing ── approved v ───────────────────────────→ Passed
             │
             ├── approved M/A, unchanged → CI or local tests ──┐
             │                                               │
             └── approved M/A, new conflict on main             │
                      ↓                                      │
                WaitingForOwner                              │
                      ↓ verified owner confirms SHA          │
                WaitingForChecks                             │
                      ↓ GitHub ready                         │
                ReadyToVerify                                │
                      ↓ slot available                      │
                Verifying → CI or local tests ────────────────┤
                                                             ↓
                                            final gates → Merging
                                                        ├─→ Merged
                                                        └─→ Verify merge
```

`Starting` is the legacy supervisor entry into `Reviewing`. **X** or
`rex-project cancel-review ID` cancels any pre-submission phase.
The three [durable waits](src/reviews/lifecycle.rs) reserve the PR but
release the worker. The daemon rechecks the owner request and leadership
on recovery, polls the target during an owner wait and checks the exact
pushed revision while CI runs. The transition to verification claims a
slot under the registry lock. A stale result cannot overwrite cancellation,
a new resolution or reassignment.

A clean **M** or **A** can explicitly authorize one owner rebase during `Reviewing`.
If the reviewed head passes and advancing main introduces a confirmed
conflict, the worker pins a request to the original owner, PR, head and
new main SHA. The daemon holds other rebase deliveries for this PR.
An attempted delivery still covers that PR, head, base branch and base
SHA after cancellation or restart, including an uncertain receipt. If M
is cancelled before an attempt, an independent request may still proceed.

Once the daemon observes CI on the exact rebased head, even pending or
expected checks, it records that requirement through restart and the final
merge gate. Missing checks keep polling within the original deadline or
block verification if the worker has already started.

For a rebased PR, polling, worker startup and the final gate use the first
matching row. A blocked merge keeps the local approval and queues diagnostic
feedback. Only polling may wait.

| GitHub evidence | While polling | At verification or merge |
| --- | --- | --- |
| Closed PR or changed target, head or base | Stop the attempt | Stop the attempt |
| Conflict, failed CI on this head, draft, blocking review, outstanding review request, behind or blocked branch | End the wait and report the blocker | Block merge |
| Missing or inconsistent evidence, including lost CI | Retry within the deadline | Block merge |
| Pending or expected CI, or unknown mergeability | Wait within the deadline | Block merge |
| Complete passing evidence | Queue verification | Continue with the remaining checks |

`--resolved` requires the verified receipt, original owner conversation,
clean matching worktree and pushed SHA. The rebased commits must preserve
the original order, authors, author dates and messages. Extra commits,
including reverted changes, require fresh review. Git checks ancestry and
the final tree, then simulates each reviewed commit on the preceding
rebased result with `git merge-tree --merge-base`. The owner may resolve
only paths that conflict in that step and appear in the original request.
If Git cannot verify a step, the resolution needs fresh review.
The worker keeps the reviewed SHA for history and chat
and verifies the separate resolution SHA. Cancellation ends the request. Neither an ordinary push nor delivery alone resumes merging.

Reviewers may approve by inspection. Only probe a specific suspected defect.
The dotfiles worker waits for CI after approval and validates [trusted jobs](src/reviews/ci.rs)
against the test merge and live branch tips. Other repositories run their
explicit local test plan once after approval. Only the confirmed worker can
enter `Merging`. It validates the applicable evidence,
checks the grant, revalidates the lead and PR, then records `Merging`
before the [GitHub request](src/reviews/github.rs). Any further change to the authorized
head or base requires new confirmation. Recovery keeps unexpired queued
jobs and durable waits. Requests expire after one hour. Expiry or loss of
an executing worker before submission yields `Failed`. During `Merging` it yields `Verify merge`. Check
GitHub and never replay the merge. While the submission is uncertain,
hold new rebase requests and pending deliveries for that PR, even after a
restart, a changed revision or a later review. Keep sibling merge triggers
pending. The daemon saves the GitHub observation separately in `merge_checks`
by attempt ID. Only a complete PR detail request started after the attempt
can settle it. For Auto, a merged PR matching the submitted head (including
a verified rebase) and base branch needs a valid merge commit ID to queue
the lead receipt and downstream scan. Missing or malformed IDs keep the
attempt in reconciliation with the original deadline and backoff. Only a
different head or base branch counts as an external merge here. Cache hits
retain the original request time. Legacy attempts wait for a request
started after the daemon first sees them. The newest
unsettled attempt for the PR holds rebase planning and delivery. Skip
settled attempts while searching backward and stop at a confirmed merge
for that PR. An open observation releases the hold only once all relevant
attempts have settled. A confirmed closed
or merged PR retires the work without delivery. Neither revives a grant.

Revision validation and merge readiness are separate checks. On an unchanged
revision, actionable findings still reach the owner if GitHub reports unknown
mergeability. After approval, a failed readiness check before or after supervisor
tests in M yields `Merge blocked` with diagnostic feedback. The same rule applies
to failed CI on the attested head during `WaitingForChecks`. A changed head or base
cannot inherit the verdict or trigger a fix request for the old revision.

| One-shot final review state | What the worker queues with the verdict |
| --- | --- |
| `Changes requested` | A report pointer and “Fix root cause, test, push. No merge.” for each owner |
| `Tests incomplete or failed`, `Supervisor tests failed`, `Merge blocked` | A report pointer requesting evidence only. No edits, push or merge. |
| `Passed` | A read-only report pointer for each owner |
| `Merged` | Read-only owner notices and one lead notice keyed by project and full merge SHA |
| `Preflight blocked`, `Unverified checks`, `Cancelled`, `Failed`, `Verify merge` | No automatic owner send or confirmed-merge notice |

For actionable findings the owner verifies the report against the reviewed
head, fixes the issues, tests and pushes to the existing PR, then reports
the new head and test results for fresh review.

The [prompt hook](src/hooks.rs) skips daemon-managed merge notices, including
ones still pending. Other reviews can appear in the next lead prompt.
The daemon never switches previews, activates changes or reloads Rex.

## Delivery state machine

[Feedback](src/reviews/feedback.rs) stores one entry per review and owner
task. A pending `@lead` notice follows the current verified project lead.
Owner feedback stays bound to the conversation captured at submission.
After two minutes blocked or in the last two minutes of an auto fix round,
the daemon queues one `@blocked` alert to the verified lead. It uses its
own receipt and cannot replace a merge or stop notice. Recovery retires
an unsent alert. Older pending records start timing at first observation.
Once input may have reached a pane, recovery follows the original receipt
even if leadership changes. The supervisor and reviewer chat must leave
queued delivery to the daemon.

```text
pending ── verify and reserve a delivery ID ──► checking
   ▲                                               │
   └──────── proven no paste ───────────────────────┘

Receipt journal, in write order
  draft_possible ── before Enter ──► unknown ── Enter confirmed ──► submitted
                                        │                              │
                                        └── matching new user turn ────┘
                                                       ▼
                                                verified received
```

The report shows **Feedback pending** or **Lead notification pending** for
outstanding work. **Check delivery** takes priority when a receipt needs
attention. Inspect each recipient's line for the precise state.

The registry can still say `checking` while the [receipt](src/delivery.rs)
advances. The daemon writes `draft_possible` **before paste** and `unknown`
**before Enter**. A crash can leave either state even if the corresponding
write never happened. On recovery the daemon reads the receipt and updates
the report. It only initiates new input from `pending`.

[Receipt verification](src/agents.rs) checks the original conversation log
from the offset recorded before Enter. It skips synthetic environment
updates and compares the next user prompt with the saved message digest.
An intervening human prompt prevents a later match.

| Report state | What happens next |
| --- | --- |
| `pending` | Retry verification. Busy, offline, side chat, draft or ambiguous writer blocks input. Leave the draft untouched. |
| `checking` | An attempt is reserved. Only proof that no paste occurred can release it to `pending`. |
| `draft_possible` | Stop. Inspect the pane for a partial or changed draft. Recovery never presses Enter or pastes again. |
| `unknown`, `submitted` | Poll the original receipt. Losing the reply to Enter does not justify a resend. |
| `verified received` | A matching new prompt reached the thread. Check the project update and PR head for evidence of action. |
| `receipt unavailable` | Stop. A missing, expired or unreadable receipt cannot prove the absence of input. |
| `superseded` | A newer fix request, pass or merge for the same PR replaces pending owner feedback. A newer evidence request supersedes an older evidence request only. Cancellation does not. |
| `duplicate` | Consult the first review for this merge SHA. Its lead receipt remains authoritative. |

**Blank-looking prompts.** A background-filled line can hide spaces.
If the cursor has advanced past column 3, check the named owner's main
prompt for stray spaces. With a hidden placeholder or conflicting cursor,
save any draft and return to an empty prompt showing the dim placeholder
and shortcuts. Delivery retries automatically in the same Auto round.

Only pending owner feedback can remove stray input. The daemon checks the
entire visible single-line draft independently of the last message. Any
number of spaces, punctuation alone or mixed with spaces, and specific
keyboard runs such as `y`, `yy`, `yyy`, `jj`, `asdf` and `qwerty` qualify.
See [the exact list](src/composer.rs). Even a deliberate matching draft
can be removed. Other replies, active questions, approval dialogs and
unverifiable layouts stay protected. The daemon allows one cleanup per
review and owner when it sees a draft. An ordinary model status row
works with or without a separate hint row. An attached side writer still
requires a visible main hint.

After 1.2 seconds of stability, the daemon sends Home and checks for
column 3. It then sends End and requires the original cursor column.
This catches spaces hidden to the right of the cursor by background fill.
Before each key sequence, including Backspaces, the daemon checks the
writer, title, idle state, exact expected frame and rollout size. If a
check fails, the cursor may have moved. Save any draft and leave the
named task at its empty prompt. The daemon never repeats an interrupted
cleanup. A later pass must verify the empty prompt before pasting.
Lead notices, manual sends and inspection cannot remove input.

For example, if the owner has a draft when the worker finishes, the verdict
is already visible. Clearing the draft lets the daemon try again. If the
owner edits **after** paste, the exact text check fails and the daemon
stops at `draft_possible`. Those two cases require different recovery.

**Known limitation.** If no original owner thread was recorded, connecting
a new one later cannot satisfy the identity check. A finished owner can
also remain pending indefinitely. Flag the report for manual follow-up.
Do not redirect it to another conversation or clear the registry to retry.

## Batching and storage

The daemon runs up to three read-only rebase delivery checks concurrently.
Slow GitHub or Git checks leave the feedback loop free to send other messages
and reconcile receipts. A result is usable once, within five seconds of
completion, for the same session, request and recipient. A restart drops
in-flight evidence. Only the daemon reserves delivery after checking the
current pane and revalidating the request and owner under the registry lock.

Each pass selects at most one message per pane. The daemon batches owners
and leads in the same project. Each snapshot uses one Rex request and at
most one process listing and one `lsof -p PID,...` lookup, with a second
batch for unresolved writers. It keeps separate pane locks and receipts.
Fresh snapshots check the main thread, process, writer and prompt before
paste and Enter. [The Lua adapter](src/reviews/feedback.lua) checks the
session, window, foreground process and exact terminal frame at write time.

All paths below are relative to `~/.local/state/`.

| Path | Contents and retention |
| --- | --- |
| `rex-attention/observations/<URL hash>` | Latest local action and GitHub detail per PR, shared across snapshots. |
| `rex-projects/index.json` | Shared registry. Each project stores `reviews`, `branches`, `rebases` and scanned merge commits. No automatic review history limit. Legacy feedback strings never trigger sends. |
| `rex-projects/<project>/daemon.lock` and `daemon.fifo` | Coordination only. Files can outlive the process. Their existence alone does not prove liveness. |
| `rex-projects/<project>/daemon.error` | Latest dispatch or delivery error, replaced atomically. No append history or explicit size cap. A previous error can remain after recovery. |
| `rex-projects/<project>/events.jsonl` | Append-only project events, including review requests and outcomes. The registry keeps the last 100 events. The file has no rotation. |
| `rex-inbox/<delivery_id>.json` | Attempt receipt. Agent CLI launches and Home refreshes clean up receipts older than seven days. |

The [registry](src/registry.rs) saves the verdict and recipient entries in
one locked update. Within a project, look under
`reviews[review_id].feedback[task_id]` or `feedback["@lead"]` for the state,
reason and delivery ID when present. Terminal input is a separate operation.
The receipt journal protects against repeating it if the daemon stops
between writes.

Run `python3 -B tests/rex-projects.py Daemon Reviews Hook` at the repository
root to exercise [batched delivery and restart](../tests/rex-native-daemon.py),
[review and merge transitions](../tests/rex-native-reviews.py) and
[summary deduplication](../tests/rex-native-hooks.py) in disposable homes.
