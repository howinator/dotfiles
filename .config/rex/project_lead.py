"""Notify original Codex threads of leadership and membership changes."""
import json
import re
import subprocess
import sys
import time
from pathlib import Path

import agents
import attention as att
import rex_usage as usage
import delivery
import home
import project_cli as cli
import projects as db
import review


def move_target(task, panes=None, sid=None):
    try:
        if panes is None:
            panes = snapshot(sid)
        agents.annotate([dict(panes=panes)])
        main = db.reconcile_agent(task, panes)
        if main is not None:
            task["main_agent"] = main
        return target(panes, task)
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
    binding = {"main_agent": t["main_agent"]} if "main_agent" in t else {}
    if change.startswith("leave-"):
        if t.get("detached") and not db.lookup(data, t["detached"]):
            return dict(sid=t["detached"], window=t["detached_window"], **binding)
    elif t.get("window") and not t.get("finished"):
        return dict(sid=p["sid"], window=t["window"], **binding)


def snapshot(sid):
    return json.loads(cli.rex("do", "-s", sid, str(att.HERE.with_suffix(".lua")),
                              "sid=" + sid, "--json"))


def target(panes, task):
    pane = db.main_pane(task, panes)
    if pane and pane.get("thread") and pane.get("pid"):
        return pane["id"], pane["pid"], pane["thread"]


def live_panes(p):
    panes = snapshot(p["sid"])
    agents.annotate([dict(panes=panes)])
    return panes


def choose_agent(p, task):
    old = task.get("main_agent")
    options = {}
    panes = live_panes(p)
    saved = (old or {}).get("thread")
    resume = f"Resume saved conversation {saved} in a new pane"
    if (saved and re.fullmatch(agents.UUID, saved) and not any(v.get("thread") == saved for v in panes)
            and not any(v.get("id") == old["block"] and v.get("codex") and not v.get("thread") for v in panes)):
        options[resume] = None
    for pane in panes:
        if pane.get("window") != task["window"] or not pane.get("codex") or not pane.get("thread") or not pane.get("pid"):
            continue
        block, thread = pane["id"], pane["thread"]
        current = old and (old.get("block"), old.get("thread")) == (block, thread)
        label = f"{'*' if current else '-'} {len(options)+1}. {block[-8:]} · {thread[-8:]} · {pane['title']}"
        options[label] = (block, pane["pid"], thread)
    if not options:
        raise ValueError("Start or resume a named Codex in this tab, then press B again.")
    choice = home.choose(list(options), "Main agent for " + task["name"])
    usage.hit("overview.agents")
    if not choice:
        return
    if choice == resume:
        if cli.ask(f"Resume {saved} in {task['name']}? [y/N] ") != "y":
            return "Cancelled"
        current = db.read()[p["id"]]
        fresh = live_panes(p)
        if (current["sid"] != p["sid"] or db.by_window(current, task["window"]) != task
                or any(v.get("thread") == saved or (v["id"] == old["block"] and v.get("codex")
                       and not v.get("thread")) for v in fresh)):
            raise ValueError("Task changed or conversation already open. Refresh Overview.")
        cli.rex("split", "-s", p["sid"], "-w", task["window"], "-c", task["root"],
                "--focus=false", "--shell=none", "--", "/bin/zsh", "-lic",
                r'codex resume -c "shell_environment_policy.set.REX_BLOCK=\"$REX_BLOCK\"" "$1"',
                "rex-project", saved)
        usage.hit("overview.resume")
        return "Resuming main conversation · check the task tab"
    block, pid, thread = options[choice]
    if old and (old.get("block"), old.get("thread")) == (block, thread):
        return "Already the main agent"
    if cli.ask(f"Set {choice.strip()} as main and invalidate pending reviews for this task? [y/N] ") != "y":
        return "Cancelled"
    main = dict(block=block, thread=thread, revision=db.uid())
    if target(live_panes(p), dict(task, main_agent=main)) != (block, pid, thread):
        raise ValueError("Selected agent changed. Press B and choose again.")
    with db.edit() as data:
        current = data[p["id"]]
        live = db.by_window(current, task["window"])
        if (not live or live["id"] != task["id"] or live.get("finished") or current["sid"] != p["sid"]
                or live.get("main_agent") != old):
            raise ValueError("Task or main agent changed. Refresh Overview.")
        live.update(main_agent=main, role_change=db.uid())
        live.pop("role_notice", None)
        db.record(current, task["name"] + " · Main agent set to " + choice.strip())
    usage.hit("overview.set_agent")
    return "Main agent updated · role applies on next prompt"


def ask_owner(p, task, claims, reviewed):
    panes = live_panes(p)
    db.remember_agents(p, panes)
    address = target(panes, task)
    if not address or (reviewed.get(address[0]) or {}).get("pid") != address[1]:
        raise ValueError("Cannot verify main agent. Use B in Overview. Tab kept open.")
    block, pid, thread = address
    pane = next(v for v in panes if v["id"] == block)
    message = "Review delivered work. Complete only fulfilled Rex claims. Report work left."
    attempt = delivery.Delivery(pane, message, None)

    def transition(phase):
        if phase != "submitted":
            current = db.lookup(db.read(), p["sid"])
            owner = current and db.by_window(current, task["window"])
            if (not owner or current["id"] != p["id"] or owner["id"] != task["id"]
                    or owner.get("main_agent") != task.get("main_agent")
                    or owner.get("finished") or cli.outstanding(current, owner) != claims):
                raise ValueError("Task or claims changed. Review the tab again.")
        attempt.transition(phase)

    try:
        review.deliver(p["sid"], block, pid, message, thread, transition=transition)
        if delivery.outcome(attempt.record, 11)["status"] == "verified received":
            return "✓ Owner received claim review request"
    except att.ERRORS as exc:
        if not attempt.attempted:
            raise ValueError(f"Review not sent. Tab kept open. {exc}") from exc
    return "Unconfirmed · rex-agent status " + attempt.key


def review_action(number):
    # Keep the follow-up on one composer line with a full file receipt ID.
    return f"Fix per DELIVERY_ID.md, test, push #{number} for re-review. No merge."


def request_review(p, pr, merge, confirm):
    lead = db.leader(p)
    if not lead or not lead.get("window"):
        raise ValueError("Choose a live project lead first.")
    if lead["name"] in pr["tasks"]:
        raise ValueError("Choose an independent lead to review this PR.")
    panes = live_panes(p)
    db.remember_agents(p, panes)
    address = target(panes, lead)
    if not address:
        count = sum(1 for v in panes if v.get("codex") and v["window"] == lead["window"])
        if count != 1:
            raise ValueError(f"Lead tab has {count} Codex panes. Select the lead task and press B to choose its main agent.")
        raise ValueError("Cannot verify the lead agent. Resume it or select the lead task and press B.")
    import project_reviews as reviews
    if not pr["tasks"] or pr["url"].split("/")[-1] != str(pr["number"]):
        raise ValueError("Cannot verify PR number or owner. Refresh checks.")
    target_pr = reviews.revision(reviews.github(pr["url"]))
    head, base, base_oid = target_pr
    if merge:
        if not confirm(pr, lead["name"], head, base + " @ " + base_oid[:12]):
            return "Cancelled", False
        if reviews.revision(reviews.github(pr["url"])) != target_pr:
            raise ValueError("PR changed. Check the target branch and head before confirming.")
    return reviews.start(p, lead, address[1], pr, merge, target_pr)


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
    usage.hit("overview.lead")
    if not choice:
        return ""
    new = options[choice]
    if new == "new":
        result = cli.ask_task(p, lead=True)
        if result:
            usage.hit("overview.create_lead")
        return result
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
            if (live.get("finished") or live.get("window") != task.get("window")
                    or live.get("main_agent") != task.get("main_agent")):
                raise ValueError("Task changed. Refresh Overview.")
            live.update(lead=task is new, role_change=db.uid())
            address = target(panes, live)
            live["role_notice"] = "queued" if address else "deferred"
            if address:
                jobs.append((live["id"], live["role_change"], *address))
            else:
                db.record(current, live["name"] + " · role available on next prompt")
        db.record(current, choice)
    att.refresh_badges(p["sid"])
    for job in jobs:
        try:
            subprocess.Popen([sys.executable, "-B", str(Path(__file__).resolve()), p["id"], *map(str, job)],
                             start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError:
            save_result(p["id"], job[0], job[1], "deferred", "Notifier unavailable · role on next prompt")
    usage.hit("overview.promote" if new else "overview.remove_lead")
    return choice


def notify(pid, key, change, block, process, thread):
    # Keep waiting after Overview closes. Never follow a replacement conversation.
    process = int(process)
    state = "deferred"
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
