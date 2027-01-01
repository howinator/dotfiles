"""Measure builds, screens and review requests without changing the checkout or a live session."""

import argparse
from importlib import import_module
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import tempfile
from time import perf_counter, sleep

from rex_fixture import ROOT, Terminal, git_dir


def report(label, values):
    print(
        f"{label:34} {median(values) * 1000:8.1f} ms   "
        f"({min(values) * 1000:.1f}–{max(values) * 1000:.1f} ms, n={len(values)})",
        flush=True,
    )


def reviews(runs):
    """Time frames separately from the two simulated GitHub round trips."""
    board = import_module("rex-native-board")
    samples = []
    for _ in range(runs):
        case = board.BoardFixture()
        try:
            case.setUp()
            case.env["TEST_MODE"] = "fork_error"  # stop the fake supervisor before merge
            delay = 'import time\nif "latestReviews" not in str(args): time.sleep(.45)\n'
            case.fake("gh", delay + board.reviews.GH)
            ui = case.start()
            ui.send("P")
            ui.see("Review & merge")
            start = perf_counter()
            ui.send("M")
            ui.see("Checking #3")
            progress = perf_counter()
            ui.see("y Send request")
            confirm = perf_counter()
            ui.send("y")
            ui.see("Verifying review request")
            tasks = perf_counter()
            ui.see("✓ Started #3")
            receipt = perf_counter()
            samples.append((progress - start, confirm - start, tasks - confirm, receipt - confirm))
            case.finish(ui)
            while next(iter(case.current()["reviews"].values()))["state"] != "Failed":
                if perf_counter() - receipt > 10:
                    raise RuntimeError("Fake review worker did not exit")
                sleep(0.05)
        finally:
            case.doCleanups()
    for label, values in zip(("M progress", "M confirmation", "y Tasks", "y receipt"), zip(*samples)):
        report(label, values)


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
    launcher = ["/bin/sh", "-c", 'exec "$HOME/.local/bin/rex-tools" "$@"', "rex-tools"]
    for name, args, marker, quit_key in (
        ("Home", ["home", "--focus"], "1 · Project", "q"),
        (
            "Dashboard",
            ["home", "--attention"],
            "1 · Project",
            "\x1b",
        ),
        (
            "Overview",
            ["project", "board"],
            "Lead · Task",
            "q",
        ),
    ):
        times = []
        cmd = launcher + args
        for i in range(runs + 1):
            start = perf_counter()
            ui = Terminal(case, cmd, cwd=case.root, size=(34, 140))
            ui.see(marker)
            elapsed = perf_counter() - start
            ui.send(quit_key)
            ui.wait()
            if i:
                times.append(elapsed)
        report(name + " first row", times)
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
        (home / ".config/rex").mkdir(parents=True)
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
        (case.bin / "git").symlink_to(git_dir() / "git")
        case.env.update(PATH=f"{case.bin}:/usr/bin:/bin", ZDOTDIR=str(home))
        case.env.pop("REX_TOOLS_BIN")
        case.env.pop("REX_TOOLS_ROOT")
        if measure_panels:
            return panels(case, runs)
        times = []
        cmd = binding(ROOT)
        for i in range(runs + 1):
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
                times.append((checking, actionable))
        assert not (home / "unexpected").exists()
        assert case.root.is_dir() and case.tasks() == [case.t]
        report("Close first text", [v[0] for v in times])
        report("Close review ready", [v[1] for v in times])
    finally:
        case.doCleanups()


def builds(home, runs):
    # An empty target directory, warm package downloads, real debug and release
    # profiles. Mutate string constants so this also exercises codegen and link.
    root = home / "dotfiles"
    for path in (
        "rex-tools/build.rs",
        "rex-tools/Cargo.lock",
        "rex-tools/Cargo.toml",
        ".config/rex/init.lua",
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
    parser.add_argument("mode", choices=("screens", "panels", "builds", "reviews"))
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("positive run count required")
    if args.mode == "reviews":
        reviews(args.runs)
    elif args.mode != "builds":
        screens(args.runs, args.mode == "panels")
    else:
        with tempfile.TemporaryDirectory() as tmp:
            builds(Path(tmp).resolve(), args.runs)
