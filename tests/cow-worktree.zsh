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
(
  PATH=/usr/bin:/bin
  gwt pinned --new earlier
  [[ ! -e small && -f hook-ran && ! -e .tmux-window.sh ]]
  cd "$HOME/demo"
  git branch local-only
  gwt local-only
  gwt fresh --new
  [[ "$PWD" -ef "$HOME/.worktrees/demo-fresh" ]]
)

# Same blobs, different checkout rules. A clean diff cannot detect the mismatch.
git init -q -b main "$HOME/attrs"
cd "$HOME/attrs"
git config filter.decorate.smudge 'sed s/plain/decorated/g'
git config filter.decorate.clean 'sed s/decorated/plain/g'
mkdir nested
printf 'lines text eol=crlf\nfiltered filter=decorate\nexpanded ident\n' > nested/.gitattributes
awk 'BEGIN { for (i=0; i<1000; i++) print "plain content for checkout" }' > nested/lines
cp nested/lines nested/filtered
cp nested/lines ordinary
echo '$Id$' > nested/expanded
cat ordinary >> nested/expanded
git add .
git commit -qm transformed
git branch transformed
echo 'lines text eol=lf' > nested/.gitattributes
git commit -qam plain
touch -t 200001010000 ordinary
git worktree add -q --detach "$HOME/native" transformed
gwt older --new transformed
git diff --exit-code HEAD
grep -q decorated "$HOME/native/nested/filtered"
grep -q $'\r$' "$HOME/native/nested/lines"
for file in lines filtered expanded; do
  cmp "nested/$file" "$HOME/native/nested/$file"
done
[[ $(stat -f %m ordinary) == $(stat -f %m "$HOME/attrs/ordinary") ]]
# Reverse the transition, including removal of the source-only filter.
gwt newer --new main
for file in lines filtered expanded; do
  cmp "nested/$file" "$HOME/attrs/nested/$file"
done
# Even matching rules permit multiple clean representations.
cd "$HOME/native"
cp ordinary nested/filtered
git diff --exit-code HEAD
gwt matching
grep -q decorated nested/filtered
# Local rules can also differ from the implicit HEAD checkout.
cd "$HOME/attrs"
cp "$HOME/native/nested/.gitattributes" nested/.gitattributes
cp "$HOME/.worktrees/attrs-matching/nested/filtered" nested/filtered
gwt implicit
cmp nested/filtered "$HOME/.worktrees/attrs-newer/nested/filtered"
# No attributes on ordinary, but config alone changes its checkout bytes.
cd "$HOME/attrs"
git config core.autocrlf true
git worktree add -q --detach "$HOME/automatic" main
gwt automatic --new main
cmp ordinary "$HOME/automatic/ordinary"
