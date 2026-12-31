"""Compare complete terminal grids using tmux as an isolated VT emulator."""

from contextlib import contextmanager
from difflib import unified_diff
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from rex_fixture import build, ROOT

VERSIONS = ("python", "rust")


@contextmanager
def emulator():
    binary = build()
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        folder = Path(tmp).resolve()
        env = dict(
            HOME=str(folder),
            TMPDIR=str(folder),
            PATH=os.environ["PATH"],
            LC_ALL="en_US.UTF-8",
            SHELL="/bin/sh",
            REX_TEST_BIN=str(binary),
        )

        def tmux(*args):
            return subprocess.check_output(
                ["tmux", "-S", folder / "frames.sock", "-f", "/dev/null", *args],
                env=env,
                cwd=folder,
                text=True,
                timeout=10,
            )

        tmux("new-session", "-d", "-s", "control", "/bin/sleep", "180")
        try:
            tmux("set", "-g", "status", "off")
            tmux("set", "-g", "remain-on-exit", "on")
            yield tmux
        finally:
            tmux("kill-server")


def compare(tmux, screen, steps):
    targets = [screen + v for v in VERSIONS]
    for target, version in zip(targets, VERSIONS):
        tmux(
            "new-session",
            "-d",
            "-x",
            "120",
            "-y",
            "35",
            "-s",
            target,
            sys.executable,
            "-B",
            ROOT / "tests/rex-preview.py",
            version,
            screen,
        )
    for action, marker in steps:
        for target in targets:
            if isinstance(action, tuple):
                w, h = action
                tmux("resize-window", "-t", target, "-x", str(w), "-y", str(h))
            elif action:
                tmux("send-keys", "-t", target, *action.split())
        end = time.monotonic() + 6
        previous = None
        while True:
            time.sleep(0.09)
            frames = [tmux("capture-pane", "-p", "-t", target) for target in targets]
            if screen == "overview" and "Tasks · " in frames[0]:
                # The pinned Python board left the tab-number column blank.
                lines = frames[0].splitlines(keepends=True)
                for row, number in ((4, "1"), (5, "2")):
                    line = lines[row]
                    if "│" in line and "●" in line:
                        column = line.index("│") + 3
                        lines[row] = line[:column] + number + line[column + 1:]
                frames[0] = "".join(lines)
            if frames == previous and marker in frames[0] and frames[0] == frames[1]:
                if isinstance(action, tuple) and len(frames[0].splitlines()) != h:
                    raise AssertionError(f"Resize to {w} × {h} failed")
                break
            if time.monotonic() >= end:
                diff = "".join(unified_diff(*(x.splitlines(True) for x in frames), n=0))
                raise AssertionError((screen, action, marker, diff or frames[0]))
            previous = frames
    print(screen, len(steps), "matching frames", flush=True)


def main():
    with emulator() as tmux:
        compare(
            tmux,
            "home",
            [
                ("", "primary"),
                ("*", "★ primary"),
                ("x", "X show hidden"),
                ("X", "× primary"),
                ("x", "★ primary"),
                ("Tab /", "Type to filter"),
                ("zzz", "No matches"),
                ("Escape", "1 · Project"),
                ("C-g", "TAG · MY GROUP"),
                ("/ group", "› group"),
                ("C-t", "OTHER SESSIONS"),
                ("Escape", "Space expand"),
                ("f", "Example preview"),
                ("Tab", "Fix failing CI"),
                ("Escape", "Enter review"),
                ("hello Enter", "Send to this pane?"),
                ("Escape", "Enter review"),
            ],
        )
        compare(
            tmux,
            "dashboard",
            [
                ("", "Example preview"),
                ("xyz", "No matches"),
                ("C-u", "Example preview"),
                ((80, 24), "1 · Project"),
                ((52, 18), "1 · Project"),
            ],
        )
        compare(tmux, "close", [("", "Close tab only"), ("c", "[Enter] Close tab only")])
        compare(tmux, "claims", [("", "Unfinished claims"), ("y", "Outstanding claims")])
        compare(
            tmux,
            "overview",
            [
                ("", "Open PRs"),
                ("Left Left Left Left Left", "Lead"),
                ((200, 72), "Project activity"),
                ("t", "Type to find or create"),
                ("Down", "2/13"),
                ("z", "+ Create z"),
                ("C-u", "1/13"),
                ("Escape", "Project activity"),
                ("?", "More actions"),
                ("? v", "Project details"),
                ("v", "Open PRs"),
                ("Tab", "1/13"),
                ("j" * 12, "13/13"),
                ("Tab", "Tab select"),
                ("P", "Project PRs"),
                ("Tab", "Closed work"),
                ("Tab", "Improve search"),
                ("M", "y Send request"),
                ("Escape", "Cancelled"),
                ("q", "Open PRs"),
                ((120, 35), "Open PRs"),
                ((80, 24), "Open PRs"),
                ((52, 18), "Open PRs"),
                ((28, 8), "Resize"),
            ],
        )


if __name__ == "__main__":
    main()
