"""Exercise registry behavior offline. Never emit real task contents."""
import json
import os
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))


def replay(source, home):
    os.environ["HOME"] = home
    import projects as db
    import project_board as board
    import project_cli as cli

    db.ROOT.mkdir(parents=True)
    index = db.ROOT / "index.json"
    index.write_bytes(source)
    data = db.read()
    count = 0
    for p in data.values():
        assert db.lookup(data, p["sid"]) is p
        for task in p["tasks"]:
            count += 1
            assert db.find(p, task["id"]) is task
            window = task.get("window")
            if window:
                assert db.scope(dict(session_id=p["sid"], window_id=window)) == db.cache_id(task)
            expected = [t["name"] for t in p["tasks"] if t["id"] in task["after"]
                        and not t.get("ready") and t.get("finished") != "finished"]
            assert db.blockers(p, task) == expected
            claims = {t["id"]: t["name"] for t in p["tasks"]
                      if t.get("claimed_by") == task["id"] and not t.get("finished")}
            assert cli.outstanding(p, task) == claims
            phase = board.phase(p, dict(task=task, panes=[]))
            if task.get("claimed_by"):
                owner = db.find(p, task["claimed_by"])
                assert phase == ("Completed by " if task.get("finished") else "Claimed by ") + owner["name"]
            elif task.get("finished") or task.get("root"):
                assert phase == (task.get("finished") or "Closed")
            else:
                assert phase == ("Wait for " + ", ".join(expected) if expected else "Planned")
    assert index.read_bytes() == source and data == json.loads(source)
    print(f"Replayed {len(data)} projects and {count} tasks")


with tempfile.TemporaryDirectory() as folder:
    replay(Path(sys.argv[1]).read_bytes(), folder)
