#!/usr/bin/env bash
# Offline Git portion of issue 10. All repos, refs and worktrees are disposable.
set -euo pipefail
cleanwt=$(cd "$(dirname "$0")/../scripts" && pwd -P)/cleanwt
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
cd -P "$root"
export WORKTREES_DIR="$PWD"
export GIT_AUTHOR_NAME=Fixture GIT_AUTHOR_EMAIL=fixture@example.org
export GIT_COMMITTER_NAME=Fixture GIT_COMMITTER_EMAIL=fixture@example.org
git init -qb main primary
git -C primary commit -qm base --allow-empty
git clone -q --no-local primary independent
git -C primary worktree add -qb topic ../original
mkdir export
(
  cd original
  echo initial > data
  echo .env > .gitignore
  git add data .gitignore
  git commit -qm task
  echo stage-381 > data
  git add data
  echo edit-456 > data
  echo extra-839 > extra
  touch .env unrelated

  # Pin the stash without changing the index, files or shared stash stack.
  snapshot=$(git stash create)
  git update-ref refs/tasks/test "$snapshot" ""
  git bundle create ../export/task.bundle refs/tasks/test ^main
  cp extra ../export/
  git rev-parse HEAD > ../export/head
  test "$(git status --short)" = "$(printf 'MM data\n?? extra\n?? unrelated')"
)
"$cleanwt" "$PWD/original"
test ! -e original
test -z "$(git -C primary branch --list topic)"
git -C primary worktree add -q --detach ../local refs/tasks/test^1

check_restore() (
  cd "$1"
  test "$(git rev-parse HEAD)" = "$(cat ../export/head)"
  git stash apply --quiet --index refs/tasks/test
  cp ../export/extra .
  test "$(git status --short)" = "$(printf 'MM data\n?? extra')"
  test "$(git show :data)" = stage-381
  test "$(cat data)" = edit-456
  test "$(cat extra)" = extra-839
  test ! -e .env && test ! -e unrelated
  echo "$1 passed"
)
check_restore local
cd independent
if git cat-file -e "$(cat ../export/head)" 2>/dev/null; then
  echo 'The destination already has the task commit' >&2
  exit 1
fi
git bundle verify ../export/task.bundle
git fetch -q ../export/task.bundle refs/tasks/test:refs/tasks/test
git checkout -q --detach refs/tasks/test^1
cd ..
check_restore independent
