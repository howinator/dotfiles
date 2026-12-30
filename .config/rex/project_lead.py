"""Notify original Codex threads of leadership and membership changes."""
import json
import subprocess
import sys
import time
from pathlib import Path

import agents
import attention as att
import delivery
import home
import project_cli as cli
import projects as db
import review


def move_target(wid, panes=None, sid=None):
    try:
        if panes is None:
            panes = snapshot(sid)
        agents.annotate([dict(panes=panes)])
        return target(panes, {"window": wid})
    except att.ERRORS:
        return None


def start_move(p, t, address):
    if address:
        try:
            job = [p["id"], t["id"], db.notice_change(t), *map(str, address)]
            subprocess.Popen([sys.executable, "-B", str(Path(__file__).resolve()), *job],
                             start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return
        except OSError:
            pass
    with db.edit() as data:
        current = data[p["id"]]
        if db.notice_change(db.find(current, t["id"])) == db.notice_change(t):
            db.record(current, t["name"] + " · Session move notice deferred to next prompt")


def destination(data, pid, key, change):
    p = data[pid]
    t = db.find(p, key)
    if db.notice_change(t) != change or db.notified(p, t):
        return
    if change.startswith("leave-"):
        if t.get("detached") and not db.lookup(data, t["detached"]):
            return dict(sid=t["detached"], window=t["detached_window"])
    elif t.get("window") and not t.get("finished"):
        return dict(sid=p["sid"], window=t["window"])


def snapshot(sid):
    return json.loads(cli.rex("do", "-s", sid, str(att.HERE.with_suffix(".lua")),
                              "sid=" + sid, "--json"))


def target(panes, task):
    matches = [v for v in panes if v.get("codex") and v["window"] == task.get("window")]
    if len(matches) == 1 and matches[0].get("thread") and matches[0].get("pid"):
        v = matches[0]
        return v["id"], v["pid"], v["thread"]


def choose(p, row):
    old = db.leader(p)
    selected = row and row["task"]
    options = {}
    if selected and selected != old and not selected.get("finished") and row["panes"]:
        label = "Make " + selected["name"] + " lead"
        if old:
            label += " (replace " + old["name"] + ")"
        options[label] = selected
    if old:
        options["Remove " + old["name"] + " as lead"] = None
    else:
        options["Start a new lead agent in a new worktree"] = "new"
    choice = home.choose(list(options), "Project leadership")
    if not choice:
        return ""
    new = options[choice]
    if new == "new":
        return cli.ask_task(p, lead=True)
    try:
        panes = snapshot(p["sid"])
        agents.annotate([dict(panes=panes)])
    except att.ERRORS:
        if new:
            raise
        panes = []
    expected = new and target(row["panes"], new)
    if new and (not expected or expected != target(panes, new)):
        raise ValueError("Select a task with one verified Codex conversation and refresh")
    jobs = []
    with db.edit() as data:
        current = data[p["id"]]
        if current["sid"] != p["sid"] or db.leader(current) != old:
            raise ValueError("Project leadership changed. Refresh Overview.")
        for task in (old, new):
            if not task:
                continue
            live = db.find(current, task["id"])
            if live.get("finished") or live.get("window") != task.get("window"):
                raise ValueError("Task changed. Refresh Overview.")
            live.update(lead=task is new, role_change=db.uid())
            address = target(panes, live)
            if address:
                jobs.append((live["id"], live["role_change"], *address))
            else:
                db.record(current, live["name"] + " · role available on next prompt")
        db.record(current, choice)
    for job in jobs:
        subprocess.Popen([sys.executable, "-B", str(Path(__file__).resolve()), p["id"], *map(str, job)],
                         start_new_session=True, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return choice + (" · notifying when idle" if jobs else " · role available on next prompt")


def notify(pid, key, change, block, process, thread):
    # Keep waiting after Overview closes. Never follow a replacement conversation.
    process = int(process)
    result = "Role available on next prompt"
    attempt = None
    try:
        while True:
            data = db.read()
            p = destination(data, pid, key, change)
            if not p:
                return
            panes = snapshot(p["sid"])
            pane = next((v for v in panes if v["id"] == block and v["window"] == p["window"]
                         and v.get("pid") == process), None)
            if not pane:
                break
            if pane["state"] in ("working", "blocked"):
                time.sleep(5)
                continue
            agents.annotate([dict(panes=panes)])
            if pane["state"] not in ("idle", "done") or target(panes, p) != (block, process, thread):
                break
            t = db.find(data[pid], key)
            message = ("You're project lead. Keep your task. Follow the rex-project skill." if t["lead"]
                       else "You're no longer project lead. Continue your own task.")
            if change.startswith("join-"):
                message = "You joined a Rex project. Use the rex-project skill for coordination."
            elif change.startswith("leave-"):
                message = "You left the Rex project. Continue independently in this session."
            attempt = delivery.Delivery(pane, message, None)

            def transition(phase):
                if phase == "draft_possible" and change.startswith(("join-", "leave-")):
                    with db.edit() as current:
                        if destination(current, pid, key, change) != p:
                            raise ValueError("Session changed")
                        db.record(current[pid], t["name"] + " · Check move notice with rex-agent status " + attempt.key)
                elif phase != "submitted" and destination(db.read(), pid, key, change) != p:
                    raise ValueError("Role or session changed")
                attempt.transition(phase)

            result = "Check role notification with rex-agent status " + attempt.key
            review.deliver(p["sid"], block, process, message, thread, transition=transition)
            status = delivery.outcome(attempt.record, 76)["status"]
            if status == "verified received":
                result = "Role notification received"
            break
    except att.ERRORS as exc:
        if not attempt or not attempt.attempted:
            result = "Role available on next prompt · " + str(exc)
    with db.edit() as data:
        t = db.find(data[pid], key)
        if t.get("role_change") == change and not t.get("finished"):
            db.record(data[pid], t["name"] + " · " + result)


if __name__ == "__main__":
    notify(*sys.argv[1:])
