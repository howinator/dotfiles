# Offline Git snapshots

Stop writers first. Use trusted local worktree roots, a private directory outside
the checkout and a full commit ID present in both repositories. Review the
source branch, selected files and all history since that base, including merges.
A bundle may contain private data from earlier commits. Authenticate the whole
package separately before restoring it. Its hashes detect corruption.

```sh
base=$(git -C "$src" rev-parse 'origin/main^{commit}')
rex-tools git-snapshot inspect "$src"
rex-tools git-snapshot save "$src" "$pkg" --base "$base" --include notes.txt
rex-tools git-snapshot verify "$src" "$pkg"
rex-tools git-snapshot restore "$clone" "$pkg" "$dest" --base "$base" --include notes.txt
rex-tools git-snapshot verify "$dest" "$pkg"
```

Use new paths with existing parents for `$pkg` and `$dest`. Restore adds a
linked worktree to a fresh clone or an existing repository. It preserves a
detached HEAD or creates the saved branch after checking the detached checkout.
For a different new branch, add `--branch NAME` to restore and destination verify.
Repeat `--include` on both ends for each reviewed regular untracked file.
Inspect lists nonignored candidates, which may include unsupported entries.
Unselected and ignored files are outside verification. Check them separately
before any cleanup. No command removes the source.

Each successful command prints one JSON object. Inside `rex-tools`, call
`portable_git::inspect(repo)` for an `Inspection` containing state and candidates.
`save(repo, package, base, includes)`, `load(package)`,
`restore(repo, package, dest, base, branch, includes)` and
`verify(repo, package, branch)` return `App<Snapshot>`. Compare the returned
state with the reviewed state before continuing. Paths are `&Path`, base is
`&str`, branch is `Option<&str>` and includes is `&[String]`.

Keep the Rust v1 package intact. The manifest records HEAD, branch, SHA-256
checksums of index entries, tracked bytes and staged and unstaged binary diffs,
and a sorted map of included names to executable flags and hashes. Numbered
files follow that order. A private source ref pins the tip. Temporary indexes
and synthetic commits preserve the two trees without moving HEAD. The bundle
excludes the base and its ancestors and is absent when the tip equals the base.
After independent recovery, the source pin can be released with
`git -C "$src" update-ref -d "$ref" "$worktree_commit"` using the exact save result.

Use complete history, compatible Git settings and ordinary UTF-8 paths.
Conflicts, intent-to-add, hidden or sparse index entries and submodules are
unsupported. Filters and line ending differences can fail byte verification.
An error may leave an incomplete package, imported objects or a partial
worktree. Inspect them and retry with new paths. Keep the package for recovery.

Run `CARGO_BUILD_JOBS=2 cargo test --locked --manifest-path rex-tools/Cargo.toml --test portable_git`
for isolated CLI fixtures.
