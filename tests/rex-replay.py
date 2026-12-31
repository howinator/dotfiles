"""Produce a private contract from the pinned Python release, using only copies."""

from copy import deepcopy
import json
from pathlib import Path
import sys
from unittest.mock import patch


def replay(reference):
    sys.path.insert(0, str(reference / ".config/rex"))
    import attention
    import projects as db
    import project_board as board
    import project_cli as cli
    import home

    data = db.read()
    result = dict(projects={}, snapshots={}, tags={})
    for path in (Path.home() / ".local/state/rex-attention").glob("session:*/group"):
        sid = path.parent.name
        tags = home.session_tags(sid)
        result["tags"][sid] = dict(names=tags, hidden=db.matches(tags, home.hidden_tags()))
    for key, project in data.items():
        summary = result["projects"][key] = dict(
            brief=db.context(project),
            tasks={},
            prs=attention.project_snapshot(project),
            labels=db.labels(project),
        )
        for task in project["tasks"]:
            copy = deepcopy(task)
            prompt = cli.prompt(project, copy)
            summary["tasks"][task["id"]] = dict(
                prompt=prompt,
                seen=copy.get("seen"),
                phase=board.phase(project, dict(task=task, panes=[])),
                blockers=db.blockers(project, task),
                claims=cli.outstanding(project, task),
                suffix=db.label_suffix(task),
            )
    for path in (Path.home() / ".local/state/rex-attention").glob("*/snapshot.json"):
        key = path.parent.name
        original = path.read_bytes()
        history = attention.load_history(dict(sid=key, key=False))
        before = attention.pr_history(key)
        # A failed inspection must preserve old PR evidence and mark it stale.
        with (
            patch.object(attention.time, "time", return_value=1234567890),
            patch.object(attention, "run", side_effect=AssertionError("Unexpected command")),
        ):
            summary = attention.save_snapshot(history, {}, {})
        result["snapshots"][key] = dict(
            history=before, summary=summary, snapshot=attention.read_snapshot(key)
        )
        path.write_bytes(original)
    return result


if __name__ == "__main__":
    if not (Path.home() / ".replay-home").is_file():
        raise SystemExit("Run through tests/rex-parity.py with an isolated home")
    (Path.home() / "expected.json").write_text(json.dumps(replay(Path(sys.argv[1]))))
