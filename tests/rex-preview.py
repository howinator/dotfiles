"""Run a populated Rex screen with test doubles, in a disposable home."""

import argparse
from importlib import import_module
import subprocess
import sys

from rex_fixture import BIN


def screen(case, name):
    for pane in case.sessions[0]["panes"]:
        pane.update(rank=5, title="", updated_at="2026-10-15T00:00:00Z")
    case.put("sessions", case.sessions)
    if name == "overview":
        repo = case.home / "example"
        repo.mkdir()
        case.p["repo"] = str(repo)
        for task in case.p["tasks"]:
            task["repo"] = str(repo)
        case.lead.update(
            labels=[f"Tag{i}" for i in range(12)],
            prompt="Review search results in rex-project before release. " * 9,
        )
        case.items.extend(
            dict(case.items[0], number=i, url=case.pr["url"][:-1] + str(i), title=f"Change {i}")
            for i in range(4, 16)
        )
        # Keep the task order aligned with live tabs.
        case.p["tasks"] = [case.lead, case.owner, case.plan]
        case.seed()
        return case.home, ["project", "board"]
    if name in ("close", "claims"):
        if name == "claims":
            case.plan()
        return case.root, ["project", "_close"]
    return case.home, ["home", *(["--attention"] if name == "dashboard" else [])]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("screen", choices=["home", "dashboard", "overview", "close", "claims"])
    args = parser.parse_args()
    if args.screen == "overview":
        case = import_module("rex-native-board").BoardFixture()
    elif args.screen in ("close", "claims"):
        case = import_module("rex-native-close").Close()
    else:
        case = import_module("rex-home").HomeFixture()
    try:
        case.setUp()
        case.env.update(ZDOTDIR=str(case.home), GIT_ALLOW_PROTOCOL="file")
        (case.bin / "python3").symlink_to(sys.executable)
        cwd, command = screen(case, args.screen)
        command = [BIN, *command]
        return subprocess.run(command, cwd=cwd, env=case.env).returncode
    finally:
        case.doCleanups()


if __name__ == "__main__":
    sys.exit(main())
