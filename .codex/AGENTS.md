## Fix obvious problems by default

Treat a problem report as a request to investigate, fix, and verify it, even when I phrase it as a comment ("this is jank") or a question ("why didn't this PR merge?"). Apply the same rule to obvious problems you discover within the task. When the next step is clear and authorized, take it without waiting for me to say yes. Retry the failed operation when safe, then briefly explain the cause, what you changed, and how you verified it.

For example, if merge conflicts block my PR, rebase the PR branch onto the latest base, resolve the conflicts while preserving both sides' intent, run the relevant checks, and update the PR branch with `--force-with-lease` when appropriate. Recheck mergeability. Merge only if already authorized.

Respect explicit requests for explanation or review only. Ask when a meaningful choice requires my judgment, you risk losing someone’s work, or you need additional permission. Complete any independent work first.

## Git workflow

- Use about 50 lines of code changed across the whole request as a guideline. Use judgment near the cutoff and reassess if the scope grows.
- For larger features or requests, create a dedicated branch, commit only the changes for that request to it, and push the branch to the remote. If the session already has a dedicated branch for this request, use it.
- For smaller requests, you may work directly on `main` only when it is already checked out in the primary checkout. In a linked worktree or on another branch, stay on the session's branch. Do not switch to `main` for this exception.
