"""Fail if the Rex runtime inventory drifts."""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

CONFIG = ".config/rex/"
FORWARDERS = {"attention", "home", "projects", "review", "project_lead", "project_reviews"}
DROP_COMMANDS = {"scripts/rex-share-install", "scripts/rexdrop-linux-install", "scripts/rexdrop-pair"}
LUA = {"attention", "codex-status", "init", "project-cleanup", "session-index"}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT).decode()


def inventory():
    paths = {p for p in git("ls-files").splitlines() if not p.startswith(("tests/", "RexDrop/"))}
    expected = {CONFIG + name + ".py" for name in FORWARDERS}
    expected.add("tools/rex-stack/build.py")  # Offline font builder, outside the Rex runtime.
    actual = {p for p in paths if p.endswith((".py", ".pyw", ".pyz"))}
    assert actual == expected, ("Unaccounted Python files", actual ^ expected)
    lua = {p for p in paths if p.startswith(CONFIG) and p.endswith(".lua")}
    assert lua == {CONFIG + name + ".lua" for name in LUA}, lua
    # Also find extensionless Python commands outside the conventional scripts tree.
    scripts = git("grep", "-IlE", "^#!.*python[0-9.]*", "--", ":!tests", ":!RexDrop")
    assert scripts.splitlines() == ["scripts/stow-unfold"], scripts


def callers():
    # Scan shell, Lua, hooks, LaunchAgents and native command construction.
    # The review test plan must still run the repository's Python tests.
    for path in git(
        "ls-files",
        ".config/rex",
        ".shell",
        ".codex",
        "Library/LaunchAgents",
        "scripts",
        "rex-tools/src",
        ".zshrc",
    ).splitlines():
        if path in DROP_COMMANDS | {"scripts/stow-unfold"}:
            continue
        file = ROOT / path
        if file.is_symlink():
            continue
        for n, line in enumerate(file.read_text().splitlines(), 1):
            if line.strip().startswith(("//", "-- ", "# ")):
                continue
            if (
                path == "rex-tools/src/reviews/fork.rs"
                and line.strip() in {
                    '["python3", "-B", "tests/rex-projects.py"],',
                    # Allowlisted traceback label, never executed.
                    'let file = format!("rex-native-{module}.py");',
                    '" · Missing Python dependency pyte in supervisor environment"',
                }
            ):
                continue
            # These installer lists identify stale Stow links, never commands.
            if path == "scripts/dotfiles-tools" and re.fullmatch(
                r"(?:for path in )?[.]config/rex/\{[a-z_.,-]+\}(?:[.]py \\|; do)", line.strip()
            ):
                continue
            if re.search(r"\bpython[0-9.]*\b|\.py\b", line, re.I):
                raise AssertionError(f"Python invocation needs classification at {path}:{n}")
    for entry in ("rex-project", "rex-agent"):
        assert not (ROOT / "scripts" / entry).is_symlink()


if __name__ == "__main__":
    inventory()
    callers()
