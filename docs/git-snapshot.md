# Private Git snapshots

Use `scripts/rex-git-snapshot` with a stopped task, trusted local repositories,
a private package directory outside the source, and a reviewed full base commit
ID already present in both clones. Choose the newest known shared ancestor.
The base identifies the shared history across different remote URLs. Verify the
intended repository and branch during review. Git author settings and credentials
stay local. No fetch, push, provider session or Rex server is required.

```sh
base=$(git -C "$src" rev-parse origin/main^{commit})
rex-git-snapshot inspect "$src"
rex-git-snapshot save "$src" "$pkg" --base "$base" --include notes.txt
rex-git-snapshot verify "$src" "$pkg"
rex-git-snapshot restore "$clone" "$pkg" "$dest" --base "$base" --include notes.txt
rex-git-snapshot verify "$dest" "$pkg"
```

Pass worktree roots. The package and destination must be new paths with
existing parents. Repeat `--include` for each reviewed relative path on both
ends. Omit it for tracked state only. Inspect lists nonignored candidates,
including potentially unsupported entries. Save accepts regular files only.
Ignored and omitted files do not participate in verification. Check for them
separately before considering any source cleanup. Restore preserves detached
HEAD or creates the saved branch. To use another new branch pass
`--branch NAME` to restore and destination verify.

Success prints one JSON object. Treat any nonzero exit as failure. Inspect
reports head, branch, SHA-256 fingerprints of index entries, tracked bytes and
both binary diffs, included (empty) and untracked. Save returns the v1
manifest with those fingerprints, included path to [executable, SHA-256]
mapping, base, private ref, index_commit, worktree_commit and bundle SHA-256
(null when the base alone suffices). Verify and restore return the manifest
with the checked branch. Copy the entire directory without editing manifest.json.
Authenticate the reviewed package independently before import. Internal hashes
detect corruption and do not establish who created the package.

Save uses a temporary index and creates commits only for changed trees.
One local ref pins their history through HEAD. The bundle excludes the base
and its ancestors. Review all intervening commits, including merged histories,
for private data. Restore imports objects without updating existing branches,
materializes a detached worktree, checks its state, then attaches a new branch.
Use compatible Git and checkout settings. Filters, line endings or filesystem
differences can fail byte verification. Conflicts, intent-to-add, sparse or
hidden index entries and submodules are unsupported. Use ordinary repositories
with complete history and no ongoing Git operations or concurrent writers.

No command closes or deletes a task. An interrupted save can leave an incomplete
directory. A failed import can leave Git objects and a partial worktree. Inspect
them before retrying with fresh paths. Keep the package for untracked recovery.
After independent recovery verification, optionally release the source pin with
`git -C "$primary" update-ref -d "$ref" "$worktree_commit"` using the exact save
result. Worktree cleanup is separate.

Run `python3 -B tests/rex-git-snapshot.py` for disposable integration tests.
