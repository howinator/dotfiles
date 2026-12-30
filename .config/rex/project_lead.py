"""Change task leadership in place and notify only the original Codex threads."""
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


def snapshot(sid):
    return json.loads(cli.rex("do", "-s", sid, str(att.HERE.with_suffix(".lua")),
                              "sid=" + sid, "--json"))


def target(panes, task):
    matches = [v for v in panes if v.get("codex") and v["window"] == task.get("window")]
    if len(matches) == 1 and matches[0].get("thread") and matches[0].get("pid"):
        v = matches[0]
        return v["id"], v["pid"], v["thread"]


def notification_banner(p, selected):
    """Show unresolved role changes even after their events scroll away."""
    messages = {
        "draft": "Role message not sent · Check draft",
        "unknown": "Role message unconfirmed · Check chat",
        "deferred": "Role message not sent · Role applies on next prompt",
        "queued": "Role message pending",
    }
    pending = []
    for task in p["tasks"]:
        state = task.get("role_notice")
        if (state in messages and task.get("window") and not task.get("finished")
                and not db.notified(p, task)):
            pending.append(task)
    if not pending:
        return ""
    # Prioritize actionable warnings, then the selected task during a transfer.
    task = min(pending, key=lambda t: (t["role_notice"] in ("queued", "deferred"), t is not selected))
    extra = f" (+{len(pending)-1})" if len(pending) > 1 else ""
    return messages[task["role_notice"]] + extra + " · " + (task.get("tab") or task["name"])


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
            live["role_notice"] = "queued" if address else "deferred"
            if address:
                jobs.append((live["id"], live["role_change"], *address))
            else:
                db.record(current, live["name"] + " · role available on next prompt")
        db.record(current, choice)
    for job in jobs:
        try:
            subprocess.Popen([sys.executable, "-B", str(Path(__file__).resolve()), p["id"], *map(str, job)],
                             start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError:
            save_result(p["id"], job[0], job[1], "deferred", "Notifier unavailable · role on next prompt")
    return choice


def notify(pid, key, change, block, process, thread):
    # Keep waiting after Overview closes. Never follow a replacement conversation.
    process = int(process)
    state = "deferred"
    result = "Role available on next prompt"
    attempt = None
    try:
        while True:
            p = db.read()[pid]
            t = db.find(p, key)
            if not t.get("window") or t.get("finished") or t.get("role_change") != change:
                return
            if db.notified(p, t):
                return
            panes = snapshot(p["sid"])
            pane = next((v for v in panes if v["id"] == block and v["window"] == t["window"]
                         and v.get("pid") == process), None)
            if not pane:
                break
            if pane["state"] in ("working", "blocked"):
                time.sleep(5)
                continue
            agents.annotate([dict(panes=panes)])
            if pane["state"] not in ("idle", "done") or target(panes, t) != (block, process, thread):
                break
            message = ("You're project lead. Keep your task. Follow the rex-project skill." if t["lead"]
                       else "You're no longer project lead. Continue your own task.")
            attempt = delivery.Delivery(pane, message, None)

            def transition(phase):
                if phase != "submitted":
                    latest = db.find(db.read()[pid], key)
                    if (latest.get("role_change") != change or latest.get("window") != t["window"]
                            or db.notified(p, latest)):
                        raise ValueError("Role changed")
                attempt.transition(phase)

            state = "unknown"
            result = "Role message unconfirmed · rex-agent status " + attempt.key
            review.deliver(p["sid"], block, process, message, thread, transition=transition)
            status = delivery.outcome(attempt.record, 76)["status"]
            if status == "verified received":
                state = "received"
                result = "Role notification received"
            break
    except att.ERRORS as exc:
        if not attempt or not attempt.attempted:
            state = "deferred"
            result = "Role available on next prompt · " + str(exc)
        elif attempt.record["status"] == "draft_possible":
            state = "draft"
            result = "Role message not sent · Check draft · rex-agent status " + attempt.key
    save_result(pid, key, change, state, result)


def save_result(pid, key, change, state, result):
    with db.edit() as data:
        t = db.find(data[pid], key)
        if t.get("role_change") == change and not t.get("finished"):
            t["role_notice"] = state
            db.record(data[pid], t["name"] + " · " + result)


if __name__ == "__main__":
    notify(*sys.argv[1:])
