#!/usr/bin/env bash
# Commands in single quotes expand on their target host.
# shellcheck disable=SC2016
# From the laptop fixture root, after local verification. See README.md.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
host=${1:?Pass a configured Rex host}
remote=${2:?Pass a new private directory on that host}
[[ $remote =~ ^/tmp/[a-zA-Z0-9.-]+$ && $remote != /tmp/. && $remote != /tmp/.. ]]
[[ -d replacement/src && -d parent/src && -f transfer/lineage.json ]]
[[ ${3:-} == "" || ${3:-} == --live ]]
name=$(cat name)
source_id=$(jq -er .session_id source.json)
rex -S "$host" new "$name" --window Setup --json > target.json
target=$(jq -er .session_id target.json)
echo "Temporary sessions $source_id and $target"
rex -S "$host" run -s "$target" --wait -c "$remote" -- bash -ec '
  test ! -e transfer && test ! -e probe.py && test ! -e provider.py || exit 1
  export PATH="$PWD/node_modules/.bin:$PATH"
  for cmd in python3 git claude codex opencode; do command -v "$cmd"; done'
rex -S "$host" cp -s "$target" -r transfer "$here/probe.py" "$here/provider.py" ":$remote/"
rex -S "$host" run -s "$target" --wait -c "$remote" -- python3 probe.py restore

# Only operate on freshly created fixture windows. Leave them intact on any failure.
for agent in opencode codex claude; do
  window=$(jq -er .window_id "$agent.source")
  rex window inspect -s "$source_id" "$window" --json > "$agent.current"
  cmp "$agent.layout" "$agent.current"
  label=$(jq -er .label "$agent.layout")
  ratio=$(jq -er '.layers[0].layout.split | select(.direction=="vertical") | (100-.ratio*100|round)' "$agent.layout")
  rex -S "$host" run -s "$target" -c "$remote/replacement/src" --wait --keep-open \
    --label "$agent" --json -- bash -ec '
      cd ../..
      export PATH="$PWD/node_modules/.bin:$PATH"
      python3 probe.py resume "$@"
    ' _ "$agent" "${3:-}" > "$agent.result"
  new=$(jq -er .window_id "$agent.result")
  rex -S "$host" window rename -s "$target" "$new" "$label"
  rex -S "$host" split -s "$target" -w "$new" -c "$remote/replacement/src" \
    --label Shell --split below --ratio "$ratio" --focus=false
  rex -S "$host" window inspect -s "$target" "$new" --json > "$agent.destination"
  jq -es '
    def shape: [.label, .focused_block_id==.layers[0].layout.split.before.block_id,
                .layers[0].layout.split.direction, .layers[0].layout.split.ratio,
                .layers[0].blocks[].label];
    (.[0]|shape)==(.[1]|shape)' "$agent.layout" "$agent.destination"
  rex -S "$host" capture -s "$target" -b "$(jq -er '.block_ids[0]' "$agent.result")" --trim
done
