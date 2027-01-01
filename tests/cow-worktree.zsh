#!/bin/zsh -f
# Run on APFS with git-cow-worktree on PATH.
set -eu
source "${0:A:h:h}/.shell/functions.bash"
sandbox=$(mktemp -d)
export HOME="$sandbox"
trap 'rm -rf -- "$sandbox"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
git init -q -b main "$HOME/demo"
cd "$HOME/demo"
mkdir sub
big=$'sub/large file\nname'
dd if=/dev/zero of="$big" bs=65536 count=1 2>/dev/null
touch -t 200001010000 "$big"
cp "$big" dirty
cp "$big" staged
cp "$big" hidden
ln -s dirty link
echo ignored > .gitignore
git add .
git commit -qm base
git branch earlier
echo new > small
git add small
git commit -qm latest
echo local >> dirty
echo local >> staged
git add staged
git update-index --assume-unchanged hidden
echo local >> hidden
touch ignored untracked .tmux-window.sh
mkdir .claude
touch .claude/settings.local.json
if [[ ${1:-} == --unsupported ]]; then
  export GIT_TRACE="$HOME/trace"
  gwt fallback --new earlier
  [[ $(git rev-parse HEAD) == $(git rev-parse earlier) ]]
  [[ $(git status --porcelain --ignored) == "" ]]
  grep -q 'worktree add --no-track' "$HOME/trace"
  if grep -q -- '--no-checkout' "$HOME/trace"; then exit 1; fi
  exit 0
fi
cd sub
gwt feature/test --new
[[ "$PWD" -ef "$HOME/.worktrees/demo-feature/test" ]]
[[ -L link && -L .claude/settings.local.json && -f .tmux-window.sh ]]
[[ ! -e ignored && ! -e untracked && -f small ]]
[[ $(stat -f %m "$big") == $(stat -f %m "$HOME/demo/$big") ]]
[[ ! "$big" -ef "$HOME/demo/$big" ]]
git diff --exit-code HEAD
echo edit >> "$big"
[[ $(stat -f %z "$HOME/demo/$big") == 65536 ]]
if gwt feature/test --new || gwt earlier --new; then exit 1; fi
gwt earlier
[[ ! -e small && "$PWD" -ef "$HOME/.worktrees/demo-earlier" ]]
git diff --exit-code HEAD
gwt feature/test
[[ "$PWD" -ef "$HOME/.worktrees/demo-feature/test" ]]
touch -t 200001010000 dirty
tmux() { echo '@1'; }
tmuxwt review
[[ $(stat -f %m "$HOME/.worktrees/demo-review/dirty") == $(stat -f %m dirty) ]]
cd "$HOME/demo"
# A branch-only installation must never silently create at HEAD.
mkdir "$HOME/legacy"
echo $'#!/bin/sh\n[ "$#" = 1 ] || exit 1\nexit 2' > "$HOME/legacy/git-cow-worktree"
chmod +x "$HOME/legacy/git-cow-worktree"
PATH="$HOME/legacy:$PATH" gwt legacy --new earlier
[[ ! -e small && ! -e .tmux-window.sh ]]
cd "$HOME/demo"
echo $'#!/bin/sh\ntouch hook-ran' > .git/hooks/post-checkout
chmod +x .git/hooks/post-checkout
cowgwt native --new earlier
[[ -f hook-ran && ! -e small ]]
# Simulate a machine with only system Git installed.
cd "$HOME/demo"
PATH=/usr/bin:/bin
gwt pinned --new earlier
[[ ! -e small && -f hook-ran && ! -e .tmux-window.sh ]]
cd "$HOME/demo"
git branch local-only
gwt local-only
gwt fresh --new
[[ "$PWD" -ef "$HOME/.worktrees/demo-fresh" ]]
