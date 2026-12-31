#!/usr/bin/env bash
# No arguments. Only the disposable repo created here is passed to cleanwt.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
cd -P "$(mktemp -d)"
echo "Fixture directory $PWD"
python3 -B "$here/probe.py" fixture
name="poc-$(uuidgen | cut -c1-8)"
printf '%s\n' "$name" > name
rex new "$name" --window Parent -c "$PWD/parent/src" --json > source.json
source_id=$(jq -er .session_id source.json)
echo "Temporary source session $source_id"

for agent in claude opencode codex; do
  # Run from the task directory while keeping the packet outside the checkout.
  rex run -s "$source_id" --label "$agent" -c "$PWD/child/src" --json --wait --keep-open \
    -- python3 -B "$here/probe.py" save "$agent" --from-pane > "$agent.source"
  window=$(jq -er .window_id "$agent.source")
  rex window rename -s "$source_id" "$window" "Review-$agent"
  rex split -s "$source_id" -w "$window" -c "$PWD/child/src" \
    --split below --ratio 35 --focus=false --label Shell
  rex window inspect -s "$source_id" "$window" --json > "$agent.layout"
done

WORKTREES_DIR=$PWD "$here/../../scripts/cleanwt" "$PWD/child"
test ! -e child
test -z "$(git -C primary branch --list child)"
python3 -B "$here/probe.py" restore
for agent in claude opencode codex; do
  python3 -B "$here/probe.py" resume "$agent" --live
done
