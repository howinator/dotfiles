#!/usr/bin/env bash
# Build offline from the exact Claug revision used by rex-task-transfer.
set -euo pipefail
umask 077
root=$(cd "$(dirname "$0")/.." && pwd -P)
cli=$(cd "${1:?pass the clean Claug checkout}" && pwd -P)
pin=$(awk -F'"' '/^PIN = / {print $2}' "$root/scripts/rex-task-transfer")
[[ $(git -C "$cli" rev-parse HEAD) == "$pin" && -z $(git -C "$cli" status --porcelain) ]] ||
  { echo "Need clean Claug $pin" >&2; exit 1; }
oc=$(command -v opencode)
cache=$(go env GOCACHE)
modules=$(go env GOMODCACHE)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
work=$(cd "$work" && pwd -P)
mkdir "$work/home"
cd "$cli"
env -i PATH="$PATH" HOME="$work/home" GOCACHE="$cache" GOMODCACHE="$modules" \
  GOMAXPROCS=3 GOPROXY=off GOTOOLCHAIN=local GOENV=off bash -ec '
    go build -trimpath -ldflags "-X main.version=$1" -o "$2/claug" ./cmd/claug
    go test -count=1 -run "^TestPrivateImportOffline$" ./cmd/claug
  ' build "$pin" "$work"
cd "$root"
env -i PATH="$PATH" HOME="$work/home" CLAUG_TEST_ROOT="$cli" CLAUG_TEST_CLI="$work/claug" \
  TEST_OPENCODE="$oc" bash -ec '
    python3 -B tests/task-poc/test_probe.py
    python3 -B tests/portable-roundtrip.py -v
  '
