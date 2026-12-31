"""Check stable terminal grids using tmux as an isolated VT emulator."""

from contextlib import contextmanager
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from rex_fixture import build, ROOT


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


def check(tmux, screen, steps):
    target = screen
    tmux("new-session", "-d", "-x", "120", "-y", "35", "-s", target,
         sys.executable, "-B", ROOT / "tests/rex-preview.py", screen)
    for action, marker in steps:
        if isinstance(action, tuple):
            w, h = action
            tmux("resize-window", "-t", target, "-x", str(w), "-y", str(h))
        elif action:
            tmux("send-keys", "-t", target, *action.split())
        end = time.monotonic() + 6
        previous = None
        while True:
            time.sleep(0.09)
            frame = tmux("capture-pane", "-p", "-t", target)
            if frame == previous and marker in frame:
                if isinstance(action, tuple) and len(frame.splitlines()) != h:
                    raise AssertionError(f"Resize to {w} × {h} failed")
                break
            if time.monotonic() >= end:
                raise AssertionError((screen, action, marker, frame))
            previous = frame
    print(screen, len(steps), "stable frames", flush=True)


def main():
    with emulator() as tmux:
        check(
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
                ("C-t C-g", "TAG · MY GROUP"),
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
        check(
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
        check(
            tmux,
            "views",
            [
                ("", "Wait for api, cart"),
                ("Tab", "Recent activity"),
                ((32, 11), "Merged"),
                ("Right", "Needs input"),
                ((80, 24), "smoke waits on api"),
                ("1", "✓ schema"),
            ],
        )
        check(tmux, "close", [("", "Close tab only")])
        check(tmux, "claims", [("", "Unfinished claims"), ("y", "Outstanding claims")])
        check(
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
