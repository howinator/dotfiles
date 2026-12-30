"""Local Rex project registry. Never use a mutable session or tab label as identity."""
import fcntl
import json
import os
import re
import tempfile
import time
import uuid
from contextlib import contextmanager
from pathlib import Path

ROOT = Path.home() / ".local/state/rex-projects"


def uid():
    return uuid.uuid4().hex[:12]


def read():
    try:
        return json.loads((ROOT / "index.json").read_text())
    except FileNotFoundError:
        return {}


@contextmanager
def edit():
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (ROOT / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        data = read()
        yield data
        with tempfile.NamedTemporaryFile(dir=ROOT, mode="w", delete=False) as tmp:
            json.dump(data, tmp, ensure_ascii=False, indent=2)
        os.replace(tmp.name, ROOT / "index.json")


def lookup(data, sid):
    return next((p for p in data.values() if p["sid"] == sid), None)


def by_window(project, window):
    return next((t for t in project["tasks"] if window and t.get("window") == window), None)


def cache_id(task):
    return "task:" + task["id"]


def scope(identity):
    sid = identity["session_id"]
    project = lookup(read(), sid)
    task = project and by_window(project, identity.get("window_id"))
    return cache_id(task) if task else sid


def find(project, name):
    for t in project["tasks"]:
        if name in (t["name"], t["id"]):
            return t
    raise ValueError("Unknown task " + name)


def record(project, message):
    event = dict(at=int(time.time()), message=message)
    project["events"] = (project.get("events", []) + [event])[-100:]
    with (ROOT / project["id"] / "events.jsonl").open("a") as out:
        print(json.dumps(event), file=out)


def create(data, sid, name, repo):
    if not re.fullmatch(r"[\w][\w./ -]{0,79}", name) or lookup(data, sid):
        raise ValueError("Choose a project name in an unassigned session")
    key = uid()
    directory = ROOT / key
    directory.mkdir(mode=0o700)
    (directory / "brief.md").touch()
    (directory / "decisions.md").touch()
    data[key] = p = dict(id=key, sid=sid, name=name, repo=repo, tasks=[], revision=0)
    record(p, "Created " + name)
    return p


def propose(p, name, prompt, repo, base, after=(), lead=False):
    if not re.fullmatch(r"[\w][\w.-]{0,59}", name) or not prompt.strip():
        raise ValueError("Use a short task slug and a nonempty prompt")
    if any(name in (t["name"], t["id"]) for t in p["tasks"]):
        raise ValueError("Task name already used")
    if lead and any(t["lead"] and not t.get("finished") for t in p["tasks"]):
        raise ValueError("A lead already exists")
    deps = [find(p, dep)["id"] for dep in after]
    key = uid()
    task = dict(id=key, name=name, prompt=prompt, repo=repo, base=base, after=deps,
                branch=name + "-" + key[:6], lead=lead, seen=0)
    p["tasks"].append(task)
    record(p, "Planned " + name)
    return task


def blockers(p, task):
    return [t["name"] for t in p["tasks"] if t["id"] in task["after"]
            and not (t.get("ready") or t.get("finished") == "finished")]


def mark_ready(p, task):
    if not task.get("root") or task.get("finished"):
        raise ValueError("Choose a started task")
    task["ready"] = True
    record(p, task["name"] + " ready")


def update(p, task, message):
    task["status"] = message
    path = ROOT / p["id"] / task["id"]
    path.mkdir(exist_ok=True)
    (path / "status.md").write_text(message + "\n")
    record(p, task["name"] + " · " + message)


def decide(p, message, author):
    p["revision"] += 1
    with (ROOT / p["id"] / "decisions.md").open("a") as out:
        print(f"- {message}", file=out)
    if author and author["seen"] == p["revision"] - 1:
        author["seen"] = p["revision"]
    record(p, "Decision · " + message)


def context(p):
    path = ROOT / p["id"]
    return "\n".join([p["name"], (path / "brief.md").read_text(), "Decisions",
                      (path / "decisions.md").read_text(), "Tasks"] +
                     [t["name"] + " · " + t["branch"] + " · " + t.get("finished", t.get("status", t["prompt"])) for t in p["tasks"]])
