# Rex project review daemon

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
                   Claim queued reviews           │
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
  lock. Each runs on a worker thread with disposable checkouts. A finishing worker wakes the loop. The daemon sends a short
  report pointer directly. Checking for work requires no model call.
- **Waiting for delivery.** After reserving a batch, the daemon schedules a
  receipt check in about half a second. Blocked work backs off from 3 to 30
  seconds. A wake signal resets the delay. Idle projects skip writer scans.
- **Shutdown or upgrade.** About once a minute, when no review is running,
  the daemon checks that the Rex session still exists. It exits if the
  session is gone. Between reviews it can re-exec an atomically replaced
  binary. The project lock allows only one active daemon per project.

## Review state machine

[Review submission](src/reviews.rs) saves the PR head, base, lead identity,
owner tasks and original owner threads before waking the daemon. The limit
is ten active reviews per project and one per PR. **v** requests review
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

```text
Queued ── claim ──► Reviewing
                        ├── approved v ──────────────────► Passed
                        ├── findings or failed checks ───► see table
                        └── approved M + final checks ───► Merging
                                                             ├─► Merged
                                                             └─► Verify merge
```

`Starting` is the older supervisor path into `Reviewing`. The daemon goes
directly from `Queued` to `Reviewing`. Progress labels such as
`Checking GitHub` describe work inside that phase. **X** or
`rex-project cancel-review ID` can cancel any of these pre-merge phases.

A clean **M** can explicitly authorize one owner rebase during `Reviewing`.
If the reviewed head passes and advancing main introduces a confirmed
conflict, the worker pins a request to the original owner, PR, head and
new main SHA. The daemon holds other rebase deliveries for this PR.
`--resolved` requires the verified receipt, original owner conversation,
clean matching worktree and pushed SHA. Git checks ancestry and the
automatic merge outside the conflict paths. The owner attests to edits
inside those files. The worker keeps the reviewed SHA for history and chat
and tests the separate resolution SHA. Cancellation or worker loss ends the
request. Neither an ordinary push nor delivery alone resumes merging.

Reviewers may approve by inspection. Only probe a specific suspected defect.
The dotfiles worker waits for CI after approval and validates [trusted jobs](src/reviews/ci.rs)
against the test merge and live branch tips. Other repositories run their
explicit local test plan once after approval. Only the confirmed worker can
enter `Merging`. It validates the applicable evidence,
checks the grant, revalidates the lead and PR, then records `Merging`
before the [GitHub request](src/reviews/github.rs). A changed head or base
invalidates that confirmation. Recovery keeps unexpired queued
jobs. Requests expire after one hour. Expiry or loss of a worker before
merging yields `Failed`. During `Merging` it yields `Verify merge`. Check
GitHub and never replay the merge.

| Final review state | What the worker queues with the verdict |
| --- | --- |
| `Changes requested` | A report pointer and “Fix, test, push for re-review. No merge.” for each owner |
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

For example, if the owner has a draft when the worker finishes, the verdict
is already visible. Clearing the draft lets the daemon try again. If the
owner edits **after** paste, the exact text check fails and the daemon
stops at `draft_possible`. Those two cases require different recovery.

**Known limitation.** If no original owner thread was recorded, connecting
a new one later cannot satisfy the identity check. A finished owner can
also remain pending indefinitely. Flag the report for manual follow-up.
Do not redirect it to another conversation or clear the registry to retry.

## Batching and storage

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
| `rex-projects/index.json` | Shared registry. Each project's reviews hold the queue, outcomes and feedback. No automatic review history limit. Legacy feedback strings never trigger sends. |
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
