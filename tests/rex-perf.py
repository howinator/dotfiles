"""Measure builds and Ctrl+Space X without changing the checkout or a live session."""

import argparse
from importlib import import_module
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter

from rex_fixture import ROOT, Terminal
import rex_reference


def report(label, values):
    print(
        f"{label:34} {median(values) * 1000:8.1f} ms   "
        f"({min(values) * 1000:.1f}–{max(values) * 1000:.1f} ms, n={len(values)})",
        flush=True,
    )


def binding(folder):
    # Extract the actual argument array handed to the terminal by init.lua.
    text = (folder / ".config/rex/init.lua").read_text()
    code = re.search(
        r'local function worktree_command\(entry\)\s+return \{ "/bin/sh", "-c", \[\[(.*?)\]\], entry \}',
        text,
        re.S,
    )
    return ["/bin/sh", "-c", code[1], "_rexwt_finish"]


def panels(case, runs):
    """Measure a new screen through its first selectable local session or task."""
    case.env["REX_CLIENT"] = "client:one"
    case.pane.update(rank=5, title="", updated_at="2026-10-15T00:00:00Z")
    case.t.update(prompt="Fixture", seen=0)
    case.p.update(revision=0, events=[], overview="window:board")
    case.here["window_id"] = "window:board"
    case.put("sessions", case.sessions)
    case.put("panes", [case.pane])
    case.put("identity", case.here)
    case.save()
    for name in ("brief.md", "decisions.md"):
        (case.projects / "p" / name).touch()
    case.shell(
        "rex",
        r"""
case "$1 $2" in
  "whoami --json") cat "$HOME/identity" ;;
  "session inspect") printf '{"windows":'; cat "$HOME/windows"; printf '}' ;;
  "do -s") cat "$HOME/panes" ;;
  "do "*) cat "$HOME/sessions" ;;
  "-C client:one") echo true ;;
  "client ls") echo '{"clients":[{"client_id":"client:one","info":{"kind":"app"}}]}' ;;
  "capture "*) echo preview ;;
  "ls "*) echo '{"sessions":[]}' ;;
  *) echo unexpected >> "$HOME/unexpected"; exit 1 ;;
esac""",
    )
    for name in ("ps", "lsof", "gh", "zoxide", "codex", "open", "ssh"):
        case.shell(name, "exit 1")
    python = 'exec python3 -B "$HOME/reference/.config/rex/home.py"'
    launcher = ["/bin/sh", "-c", 'exec "$HOME/.config/rex/rex-tools" "$@"', "rex-tools"]
    for name, args, legacy, marker, quit_key in (
        ("Home", ["home", "--focus"], ["/bin/zsh", "-lic", python + " --focus"], "1 · Project", "q"),
        (
            "Dashboard",
            ["home", "--attention"],
            ["/bin/sh", "-c", python + " --attention"],
            "1 · Project",
            "\x1b",
        ),
        (
            "Overview",
            ["project", "board"],
            ["/bin/zsh", "-lic", "exec rex-project board"],
            "Lead · Task",
            "q",
        ),
    ):
        order = [("Python", legacy), ("Rust", launcher + args)]
        times = {key: [] for key, _ in order}
        for i in range(runs + 1):
            for key, cmd in order:
                start = perf_counter()
                ui = Terminal(case, cmd, cwd=case.root, size=(34, 140))
                ui.see(marker)
                elapsed = perf_counter() - start
                ui.send(quit_key)
                ui.wait()
                if i:
                    times[key].append(elapsed)
            order.reverse()
        for key, data in times.items():
            report(name + " " + key + " first row", data)
    assert not (case.home / "unexpected").exists()
    assert case.root.is_dir() and case.tasks()[0]["id"] == case.t["id"]


def screens(runs, measure_panels=False):
    binary = ROOT / "rex-tools/target/release/rex-tools"
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--target-dir", binary.parents[1]],
        cwd=ROOT / "rex-tools",
        check=True,
    )
    os.environ["REX_TEST_BIN"] = str(binary)
    # Reuse the close suite's real linked checkout, two blocks and fake state.
    case = import_module("rex-native-close").Close()
    try:
        case.setUp()
        home = case.home
        reference = rex_reference.extract(home / "reference")
        (home / ".config/rex").mkdir(parents=True)
        (home / ".config/rex/rex-tools").symlink_to(ROOT / ".config/rex/rex-tools")
        case.bin = home / ".local/bin"
        case.bin.mkdir(parents=True)
        shutil.copy2(binary, case.bin / "rex-tools")
        case.shell(
            "rex",
            r"""
case "$1 $2" in
  "whoami --json") cat "$HOME/identity" ;;
  "session inspect") printf '{"windows":'; cat "$HOME/windows"; printf '}' ;;
  "do "*) cat "$HOME/sessions" ;;
  *) echo unexpected >> "$HOME/unexpected"; exit 1 ;;
esac""",
        )
        (case.bin / "python3").symlink_to(sys.executable)
        (case.bin / "git").symlink_to(rex_reference.git_dir() / "git")
        # The old login shell has just the required functions, no user plugins.
        (home / ".zshrc").write_text(
            'export PATH="$HOME/.local/bin:$HOME/reference/scripts:/usr/bin:/bin"\n'
            'source "$HOME/reference/.shell/functions.bash"\n'
        )
        case.env.update(PATH=f"{case.bin}:/usr/bin:/bin", ZDOTDIR=str(home))
        case.env.pop("REX_TOOLS_BIN")
        case.env.pop("REX_TOOLS_ROOT")
        if measure_panels:
            return panels(case, runs)
        order = [("Python (minimal zsh)", binding(reference)), ("Rust", binding(ROOT))]
        times = {key: [] for key, _ in order}
        for i in range(runs + 1):
            for key, cmd in order:
                start = perf_counter()
                ui = Terminal(case, cmd, cwd=case.root, size=(34, 110))
                ui.see("Checking worktree")
                checking = perf_counter() - start
                frame = ui.see("Close tab only")
                actionable = perf_counter() - start
                assert b"topic" in frame and b"DELETE" in frame, "Incomplete review"
                ui.send("q")
                ui.wait()
                if i:
                    times[key].append((checking, actionable))
            order.reverse()
        assert not (home / "unexpected").exists()
        assert case.root.is_dir() and case.tasks() == [case.t]
        for key, data in times.items():
            report(key + " first text", [v[0] for v in data])
            report(key + " review ready", [v[1] for v in data])
    finally:
        case.doCleanups()


def builds(home, runs):
    # An empty target directory, warm package downloads, real debug and release
    # profiles. Mutate string constants so this also exercises codegen and link.
    root = home / "dotfiles"
    for path in (
        "rex-tools/Cargo.lock",
        "rex-tools/Cargo.toml",
        ".config/rex/status-icons.txt",
        "tests/rex-pr-status.json",
        "tools/manifest",
        "scripts/dotfiles-tools",
    ):
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / path, root / path)
    shutil.copytree(ROOT / "rex-tools/src", root / "rex-tools/src")
    env = dict(
        HOME=str(home),
        PATH=os.environ["PATH"],
        CARGO_NET_OFFLINE="true",
        CARGO_HOME=os.getenv("CARGO_HOME", str(Path.home() / ".cargo")),
        RUSTUP_HOME=os.getenv("RUSTUP_HOME", str(Path.home() / ".rustup")),
    )
    cli = root / "scripts/dotfiles-tools"
    dev = [cli, "dev", "rex-tools", "--version"]
    check = [cli, "check", "rex-tools"]
    test = [cli, "test", "rex-tools"]
    update = [cli, "update", "rex-tools"]

    def measure(name, cmd, n, change=None):
        if change:
            file, needle = change
            original = file.read_text()
            assert needle in original
        values = []
        for i in range(n):
            if change:
                file.write_text(original.replace(needle, needle + str(i), 1))
            start = perf_counter()
            result = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True)
            elapsed = perf_counter() - start
            if result.returncode:
                raise RuntimeError(result.stderr)
            if (
                change
                and "Compiling rex-tools" not in result.stderr
                and "Checking rex-tools" not in result.stderr
            ):
                raise AssertionError("Cargo skipped the source change")
            values.append(elapsed)
        report(name, values)

    draw = (root / "rex-tools/src/home/draw.rs", "Repositories   ")
    shared = (root / "rex-tools/src/support.rs", "HOME is required")
    print(subprocess.check_output(["rustc", "--version"], env=env, text=True).strip())
    measure("clean dev", dev, 1)
    measure("no-op dev", dev, runs)
    measure("dev, screen edit", dev, runs, draw)
    measure("dev, shared helper edit", dev, runs, shared)
    measure("first check", check, 1)
    measure("check, screen edit", check, runs, draw)
    measure("first unit tests", test, 1)
    measure("no-op unit tests", test, runs)
    measure("unit tests, screen edit", test, runs, draw)
    measure("clean release install", [cli, "install", "rex-tools"], 1)
    measure("no-op release update", update, runs)
    measure("release update, screen edit", update, 1, draw)
    measure("installed --version", [home / ".local/bin/rex-tools", "--version"], runs)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("screens", "panels", "builds"))
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("positive run count required")
    if args.mode != "builds":
        screens(args.runs, args.mode == "panels")
    else:
        with tempfile.TemporaryDirectory() as tmp:
            builds(Path(tmp).resolve(), args.runs)
