"""Local Rex project registry. Never use a mutable session or tab label as identity."""
import fcntl
import json
import os
import re
import subprocess
import sys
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
    if lead and leader(p):
        raise ValueError("A lead already exists")
    check_base(p, repo, base)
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


def claim_label(p, task):
    if task.get("claimed_by"):
        prefix = "Completed by " if task.get("finished") else "Claimed by "
        return prefix + find(p, task["claimed_by"])["name"]
    return ""


def require_unclaimed(p, task):
    if task.get("claimed_by"):
        raise ValueError(task["name"] + " · " + claim_label(p, task))


def check_base(p, repo, base):
    for task in p["tasks"]:
        if task["repo"] == repo and task["branch"] == base:
            require_unclaimed(p, task)


def change_claim(p, plan, actor, action):
    """Call under edit(). Overview passes the owner selected in its snapshot."""
    if plan.get("root") or plan.get("window") or plan.get("finished") or plan["lead"]:
        raise ValueError("Choose an unstarted non-lead plan")
    if action == "claim":
        if not actor.get("root") or not actor.get("window") or actor.get("finished"):
            raise ValueError("Choose an open task")
        if plan.get("claimed_by") == actor["id"]:
            return
        require_unclaimed(p, plan)
        if blockers(p, plan):
            raise ValueError("Waiting for " + ", ".join(blockers(p, plan)))
        if any(t["repo"] == plan["repo"] and t["base"] == plan["branch"]
               and not t.get("finished") for t in p["tasks"]):
            raise ValueError("Change stacked plans to use an existing branch first")
        plan["claimed_by"] = actor["id"]
        verb = "claimed"
    elif plan.get("claimed_by") != actor["id"]:
        raise ValueError("Only the claiming task can " + action + " this plan")
    elif action == "release":
        del plan["claimed_by"]
        verb = "released"
    elif action == "complete":
        plan["finished"] = "finished"
        verb = "completed"
    else:
        raise ValueError("Unknown claim action")
    message = actor["name"] + " · " + verb + " " + plan["name"]
    record(p, message)
    p["claim_change"] = dict(id=uid(), message=message)


def release_claims(p, actor):
    for plan in p["tasks"]:
        if plan.get("claimed_by") == actor["id"] and not plan.get("finished"):
            change_claim(p, plan, actor, "release")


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


def leader(p):
    return next((t for t in p["tasks"] if t["lead"] and not t.get("finished")), None)


def owner(p):
    """A designated lead takes over from the original project task."""
    original = p["tasks"][0] if p["tasks"] else None
    lead = leader(p)
    if lead and lead.get("window"):
        return lead
    return original if original and not original.get("finished") else None


def context(p):
    path = ROOT / p["id"]
    parts = [p["name"], (path / "brief.md").read_text(), "Decisions", (path / "decisions.md").read_text()]
    if p.get("handoff"):
        parts.extend(["Project handoff", p["handoff"]])
    lead = leader(p)
    parts.extend(["Project lead: " + (lead["name"] if lead else "none"), "Tasks"])
    for t in p["tasks"]:
        parts.append(" · ".join(filter(None, [t["name"], claim_label(p, t), t["branch"],
                                              t.get("finished", t.get("status", t["prompt"]))])))
    return "\n".join(parts)


def notice(project, task):
    role = ("You are project lead. Keep your task and coordinate the project. Check rex-project status "
            "and rex-project brief. Use rex-project plan to propose tasks and dependencies. "
            "Wait for explicit approval before launching agents. " if task["lead"] else
            "You are not project lead. Continue your own task. ")
    return (f"You are working in Rex project {project['name']}, task {task['name']}. "
            f"{role}This session is shared. Keep the session name unchanged. "
            "Use the rex-project skill (~/.agents/skills/rex-project/SKILL.md) when you need "
            "shared context, sibling worktrees or coordination. Run rex-project status to "
            "find tasks and rex-project show TASK for a sibling's worktree path.")


def detached_task(data, sid, wid):
    for project in data.values():
        for task in project["tasks"]:
            if task.get("detached") == sid and task.get("detached_window") == wid:
                return project, task
    return None, None


def notice_change(task):
    # Each departure creates a fresh standalone session, even on a repeat move.
    if task.get("detached_window"):
        return "leave-" + task["detached"]
    return task.get("role_change", "")


def notified(project, task):
    marker = ROOT / project["id"] / (task["id"] + ".notified")
    window = task.get("window") or task.get("detached_window", "")
    return marker.exists() and marker.read_text() == window + notice_change(task)


def project_notice(here, joined=False):
    data = read()
    project = lookup(data, here["session_id"])
    task = project and by_window(project, here["window_id"])
    if joined and not project:
        project, task = detached_task(data, here["session_id"], here["window_id"])
    if not task:
        return
    change = project.get("claim_change")
    if change and not task.get("detached"):
        path = ROOT / project["id"] / (task["id"] + ".claims")
        if not joined or not path.exists() or path.read_text() != change["id"]:
            print("Project task update · " + change["message"] +
                  ". Check rex-project status for current claims.")
            path.write_text(change["id"])
    if joined:
        # Existing threads miss SessionStart when a tab is promoted or brought in.
        if not notice_change(task) and not task.get("adopted") and task is not project["tasks"][0]:
            return
        marker = ROOT / project["id"] / (task["id"] + ".notified")
        if notified(project, task):
            return
        marker.write_text(here["window_id"] + notice_change(task))
    if task.get("detached"):
        print(f"You left Rex project {project['name']}. This session is standalone. "
              "Project roles and coordination instructions no longer apply. Continue your task.")
    else:
        print(notice(project, task))


def joined_notice(block):
    if not block:
        return
    here = json.loads(subprocess.check_output(["rex", "whoami", "--json"], text=True, timeout=2))
    if here.get("block_id") == block:
        project_notice(here, joined=True)


def guard_rename(command, block):
    if not block or not re.search(r"\brex\s+(?:session\s+)?rename\b", command):
        return
    try:
        here = json.loads(subprocess.check_output(["rex", "whoami", "--json"], text=True, timeout=2))
        if here.get("block_id") != block:
            raise ValueError("Unverified Rex pane")
        project = lookup(read(), here["session_id"])
        if not project:
            return
        task = by_window(project, here["window_id"])
        if task and task is owner(project):
            return
    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
        pass
    print("Cannot rename a shared Rex session from this pane. Use rex window rename for your tab.",
          file=sys.stderr)
    sys.exit(2)


if __name__ == "__main__":
    if "--guard-rename" in sys.argv:
        guard_rename(json.load(sys.stdin).get("tool_input", {}).get("command", ""), os.getenv("REX_BLOCK"))
    elif "--joined" in sys.argv:
        joined_notice(os.getenv("REX_BLOCK"))
    elif "--notice" in sys.argv:
        project_notice(dict(session_id=sys.argv[2], window_id=sys.argv[3]))
