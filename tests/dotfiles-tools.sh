#!/usr/bin/env bash
# Real compilers, throwaway checkout and HOME, no network or installed tools.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_NET_OFFLINE=true GOWORK=off GOPROXY=off GOFLAGS='' GOTOOLCHAIN=local
export GOCACHE="$scratch/gocache"
export HOME="$scratch/user home"
checkout="$HOME/dotfiles with space"
mkdir -p "$checkout"/{scripts,tools/{demo/src,hello}}
cp "$root/scripts/dotfiles-tools" "$checkout/scripts/"
cp "$root/.stowrc" "$root/.stow-global-ignore" "$checkout/"
mkdir -p "$checkout/rex-tools/target/debug"
touch "$checkout/rex-tools/target/debug/test-bin"
cli="$checkout/scripts/dotfiles-tools"
cat > "$checkout/tools/manifest" <<'EOF'
# comment
demo cargo tools/demo all
hello go tools/hello all
cow rustc tools/cow.rs all
backup rustc tools/cow.rs all
skip rustc tools/cow.rs UnsupportedOS
EOF
cd "$checkout/tools"
cat > demo/Cargo.toml <<'EOF'
[package]
name="demo"
version="1.0.0"
edition="2021"
EOF
echo 'fn main(){println!("first {}",std::env::args().nth(1).unwrap_or_default())}' >demo/src/main.rs
echo 'fn main(){println!("rustc")}' >cow.rs
cargo generate-lockfile --manifest-path demo/Cargo.toml
printf 'module example.invalid/test\n\ngo 1.21\n' >hello/go.mod
printf 'package main\nimport "fmt"\nfunc main(){fmt.Println("Go")}\n' >hello/main.go
bin="$HOME/.local/bin"
"$cli" list
"$cli" install
(cd "$checkout" && stow .)
[[ -L "$HOME/scripts/dotfiles-tools" && ! -e "$HOME/tools" && ! -e "$HOME/rex-tools" ]]
[[ $("$bin/demo" "one two") == "first one two" && $("$bin/hello") == Go && $("$bin/cow") == rustc ]]
[[ ! -e "$bin/skip" ]]
echo 'fn main(){println!("second {}",std::env::args().nth(1).unwrap())}' >demo/src/main.rs
[[ $("$cli" dev demo 'mixed args') == "second mixed args" ]]
[[ $("$cli" dev hello) == Go && $("$cli" dev cow) == rustc ]]
[[ $("$bin/demo" demo) == "first demo" ]]
echo 'bad go code' >>hello/main.go
if "$cli" update 2>/dev/null; then exit 1; fi
[[ $("$bin/demo" demo) == "first demo" && $("$bin/hello") == Go ]]
"$cli" update demo
[[ $("$bin/demo" demo) == "second demo" ]]
"$cli" update demo
"$cli" rollback demo
[[ $("$bin/demo" demo) == "first demo" ]]
"$cli" rollback demo
[[ $("$bin/demo" demo) == "second demo" ]]
if "$cli" install ../other 2>/dev/null; then exit 1; fi
if "$cli" rollback cow 2>/dev/null; then exit 1; fi
# A valid binary name must not collide with the previous-version hard link.
echo 'fn main(){println!("updated")}' >cow.rs
"$cli" update backup
[[ $("$bin/backup") == updated ]]
"$cli" rollback backup
[[ $("$bin/backup") == rustc ]]
sed '$d' hello/main.go >hello/tmp && mv hello/tmp hello/main.go
"$cli" test
"$cli" check demo
"$cli" dev hello
printf 'Install, update, dev, failure and rollback passed\n'
