"""Run a populated Rex screen with test doubles, in a disposable home."""

import argparse
from importlib import import_module
import subprocess
import sys
import time
from datetime import datetime, timezone

from rex_fixture import BIN


def screen(case, name):
    for pane in case.sessions[0]["panes"]:
        pane.update(rank=5, title="", updated_at="2026-10-15T00:00:00Z")
    case.put("sessions", case.sessions)
    if name == "views":
        # Feed the actual Rust client a project with both finished and waiting work.
        now = int(time.time())
        case.lead.update(name="release", tab="Coordinate release")
        case.owner.update(name="api", prompt="Check payment retries")
        case.plan.update(name="smoke", after=["owner", "cart"])
        cart = dict(case.plan, id="cart", name="cart", after=["schema"], window="window:cart",
                    root=str(case.home), tab="Choose cart copy")
        schema = dict(case.plan, id="schema", name="schema", after=[], finished="finished")
        case.owner["after"] = ["schema"]
        case.sessions[0]["panes"][1].update(codex=True, state="working", title="Check payment retries")
        case.sessions[0]["panes"].append(dict(case.sessions[0]["panes"][1],
            id="block:cart", window="window:cart", state="blocked", title="Choose cart copy"))
        for task in [case.lead, schema, case.owner, cart, case.plan]:
            task["repo"] = str(case.home / ("payments" if task is case.owner else "shop"))
        case.put("sessions", case.sessions)
        case.p.update(name="Checkout release", tasks=[case.lead, schema, case.owner, cart, case.plan],
                      events=[dict(at=now-60*age, message=msg) for age, msg in [
                          (240, "Launched release"), (220, "Planned schema"), (219, "Launched schema"),
                          (135, "Finished schema"), (130, "Launched api"), (129, "Launched cart"),
                          (128, "Planned smoke"), (44, "cart · Waiting for copy"), (15, "api · Running tests")]])
        def stamp(minutes):
            return datetime.fromtimestamp(now-minutes*60, timezone.utc).isoformat()
        case.items[0].update(createdAt=stamp(80), title="Validate retries")
        merged = dict(case.items.pop(), createdAt=stamp(185), mergedAt=stamp(140), title="Add receipt fields")
        (case.attention / "task:schema").mkdir()
        case.put(case.attention / "task:schema/snapshot.json", dict(prs=[merged], stale=False))
        case.seed()
        return case.home, ["project", "views"]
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
        # The fake GitHub endpoint serves #3. Keep it first under activity sorting.
        case.items[0]["updatedAt"] = "2026-10-18T12:00:00Z"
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
    parser.add_argument("screen", choices=["home", "dashboard", "overview", "views", "close", "claims"])
    args = parser.parse_args()
    if args.screen in ("overview", "views"):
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
