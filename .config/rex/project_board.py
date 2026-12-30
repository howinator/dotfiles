"""Task board for one Rex project. Reuse Home's rendering and verified composer."""
import curses
import json
import time
import textwrap
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import agents
import attention as att
import home
import project_cli as cli
import project_lead
import projects as db
import review


def rows(p):
    sid = p["sid"]
    panes = project_lead.snapshot(sid)
    session = dict(session_id=sid, panes=panes, label=p["name"])
    try:
        agents.annotate([session])
        home.sync_tabs(p, panes)
    except att.ERRORS:
        pass
    return [home.task_row(session, t) for t in p["tasks"]]


def phase(p, row):
    t = row["task"]
    if t.get("finished"):
        return t["finished"]
    if row["panes"]:
        return att.STATES[row["state"]][0] + (" · Ready" if t.get("ready") else "")
    if t.get("root"):
        return "Closed"
    deps = db.blockers(p, t)
    return "Wait for " + ", ".join(deps) if deps else "Planned"


def unread(p, task):
    return task["seen"] < p["revision"] and not task.get("finished")


def describe(p, row):
    t = row["task"]
    bits = [t["name"], phase(p, row), row["pr"], t["branch"], t.get("status", "")]
    if not t.get("root") and not t.get("finished"):
        bits.append(t["prompt"])
    if unread(p, t):
        bits.insert(1, "unread decisions")
    return " · ".join(filter(None, bits))


def bring(pid):
    options = {}
    for s in home.sessions():
        if s.get("project"):
            continue
        for v in s.get("panes") or []:
            if v.get("codex"):
                options[s["label"] + "  " + v["window"]] = s, v
    selected = home.choose(list(options), "Add existing session")
    if selected:
        s, v = options[selected]
        cli.transfer(pid, s["session_id"], v["window"], None, v.get("title"))


def actions(p, row):
    """Group available shortcuts by purpose, keeping their original keys."""
    selected, planning = {}, {"a": "Plan a task for later"}
    project = {"v": "Project details", "b": "Bring a standalone session into this project"}
    project["L"] = "Choose, create or remove a project lead"
    if any(not t.get("root") and not t.get("finished") for t in p["tasks"]):
        planning["A"] = "Launch plans by name"
    if row:
        t = row["task"]
        if row["pr"] and row["pr"] != "PR ?":
            selected["p"] = "View pull requests"
        if not t.get("finished"):
            if row["panes"]:
                selected["Enter"] = "Open task"
                if any(pane.get("codex") for pane in row["panes"]):
                    selected["f"] = "Follow-up"
                if t.get("ready") or not any(t["id"] in other["after"] and not other.get("finished")
                                             for other in p["tasks"]):
                    selected["D"] = "Move this task to its own session"
                if (Path.home() / ".worktrees") in Path(t["root"]).parents:
                    selected["x"] = "Finish task and remove its worktree"
            elif not db.blockers(p, t):
                selected["Enter"] = "Restart task" if t.get("root") else "Start task"
            if t.get("root"):
                selected["d"] = "View changes"
                if not t.get("ready"):
                    selected["R"] = "Mark ready for dependent tasks"
            else:
                selected["E"] = "Edit planned prompt and Git base"
                selected["x"] = "Cancel plan"
    return {"Selected task": selected, "Planning": {"n": "New task", **planning},
            "Project": project, "Overview": {"r": "Refresh checks", "q": "Close Overview"}}


def details(p):
    path = db.ROOT / p["id"]
    yield "Brief", (path / "brief.md").read_text().strip() or "Press e to describe this project."
    yield "Decisions", (path / "decisions.md").read_text().strip() or "Press c to record a decision."
    if p.get("handoff"):
        yield "Project handoff", p["handoff"]
    for t in p["tasks"]:
        title = ("Lead · " if t["lead"] and not t.get("finished") else "") + t["name"]
        update = t.get("finished") or t.get("status") or t["prompt"]
        yield title, f"{Path(t['repo']).name} · {t['branch']}\n{update}"


class Board(home.Home):
    def shortcuts(self, h, width, actions):
        lines = [[]]
        x = 0
        for key, label in actions.items():
            size = len(key) + 1 + len(label)
            if x and x + size > width:
                lines.append([])
                x = 0
            lines[-1].append((x, key, label))
            x += size + 2
        lines = lines[:max(1, h-6)]
        top = h - len(lines)
        for y, line in enumerate(lines, top):
            for x, key, label in line:
                self.put(y, 2+x, key, len(key), 1, bold=True)
                self.put(y, 3+x+len(key), label, width-x-len(key)-1)
        self.put(top-1, 2, self.notice or "─" * width, width, 3 if self.notice else 2)
        return top-1

    def draw_panel(self, p, groups, mode, offset):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = max(12, min(96, w-4))
        x = max(2, (w-width)//2)
        lines = []
        if mode == "v":
            title = "Project details"
            keys = {"e": "Edit brief", "c": "Record decision", "j/k": "Scroll", "Esc": "Back"}
            for heading, body in details(p):
                lines.append((heading, ""))
                for line in body.splitlines():
                    lines.extend(("", part) for part in home.wrap_lines(line, width)[0])
                lines.append(("", ""))
        else:
            title = "More actions"
            keys = {"j/k": "Scroll", "Esc": "Back to task list"}
            for heading, group in groups.items():
                if group:
                    lines.append((heading, ""))
                    for key, description in group.items():
                        parts = textwrap.wrap(description, width-7)
                        lines.append((key, parts[0]))
                        lines.extend(("", "       " + part) for part in parts[1:])
                    lines.append(("", ""))
        bottom = self.shortcuts(h, w-4, keys)
        height = max(1, bottom-2)
        limit = max(0, len(lines)-1-height)
        offset = min(max(0, offset), limit)
        self.put(0, x, title + "  ·  " + p["name"], width, 1, bold=True)
        if limit:
            self.put(1, x, f"{offset+1}–{offset+height} of {limit+height}", width, 2)
        for y, (label, text) in enumerate(lines[offset:offset+height], 2):
            if label:
                self.put(y, x, label, width, 1 if text else 6, bold=True)
            indent = 7 if label else 0
            self.put(y, x+indent, text, width-indent)
        self.screen.refresh()
        return offset

    def task_list(self, p, items, index, width, count):
        first = max(0, min(index - count//2, len(items)-count))
        pr = 10 if width >= 44 else 0
        repo = min(24, width//5) if width >= 72 else 0
        state = min(22, max(14, width//4))
        name = width - state - repo - pr
        self.put(3, 5, "TASK", name-3, 2, bold=True)
        self.put(3, 2+name, "STATUS", state, 2, bold=True)
        if repo:
            self.put(3, 2+name+state, "REPOSITORY", repo, 2, bold=True)
        if pr:
            self.put(3, 2+width-pr, "PR", pr, 2, bold=True)
        if not items:
            self.put(4, 2, "Press n to start your first task", width, 1)
        for i, row in enumerate(items[first:first+count], first):
            t = row["task"]
            y, chosen = 4+i-first, i == index
            if chosen:
                self.put(y, 2, "▸", width, 1, True)
            pending = unread(p, t)
            label = ("◆ " if pending else "") + ("Lead · " if t["lead"] else "") + (t.get("tab") or t["name"])
            self.put(y, 5, label, name-4, 3 if pending else 6 if t["lead"] else 0, chosen)
            status = phase(p, row)
            color = {"blocked": 3, "error": 4, "done": 5, "working": 1}.get(row["state"], 2)
            if status.startswith("Wait for "):
                status, color = "Waiting", 3
            elif t.get("ready") and row["panes"] and len(status)+3 > state:
                status = status.removesuffix(" · Ready") + " ✓"
            self.put(y, 2+name, "● " + status, state-1, color, chosen)
            if repo:
                self.put(y, 2+name+state, Path(t["repo"]).name, repo-2, 2, chosen)
            if pr:
                self.put(y, 2+width-pr, row["compact_pr"] or "—", pr, 4 if row["alert"] else 6, chosen)

    def paint(self, p, items, index, groups):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = w - 4
        if h < 8 or width < 28:
            self.put(0, 0, "Resize · q close", w)
            self.screen.refresh()
            return
        selected = groups["Selected task"]
        footer = {"Enter": selected["Enter"]} if "Enter" in selected else {}
        footer["n"] = "New task"
        if "f" in selected:
            footer["f"] = "Follow-up"
        bottom = self.shortcuts(h, width, {**footer, "v": "Project details", "?": "More", "Esc": "Back"})
        path = db.ROOT / p["id"]
        brief = (path / "brief.md").read_text().strip()
        position = f"{index+1} / {len(items)}" if items else "0 tasks"
        self.put(0, 2, "◈  " + p["name"], width-len(position)-2, 1, bold=True)
        self.put(0, 2+width-len(position), position, len(position), 2)
        self.put(1, 2, brief.split("\n")[0] or "Press v for project details", width, 2)
        count = min(max(1, len(items)), max(1, (bottom-5)//2))
        self.task_list(p, items, index, width, count)
        y = 5 + count
        split = width >= 100 and bottom-y >= 4
        detail = width * 3//5 if split else width
        if items and y < bottom:
            row = items[index]
            t = row["task"]
            fields = [("Task", t["name"], 1), ("Prompt", t["prompt"], 0),
                      ("Branch", f"{t['base']} → {t['branch']}", 6), ("Repo", Path(t["repo"]).name, 0),
                      ("PR", row["pr"], 4 if row["alert"] else 6)]
            if t.get("status"):
                fields.insert(2, ("Update", t["status"], 5))
            status = phase(p, row)
            if status.startswith("Wait for ") or t.get("ready"):
                fields.insert(1, ("Status", status, 3))
            if unread(p, t):
                fields.insert(1, ("◆", "Unread decisions", 3))
            for label, value, color in fields:
                if value and y < bottom:
                    self.put(y, 2, label, 8, 2)
                    self.put(y, 10, value, detail-8, color, bold=label == "Task")
                    y += 1
        x, y = (detail+5, 5+count) if split else (2, y+1)
        space = w-x-2
        decisions = (path / "decisions.md").read_text().strip()
        if decisions and y+1 < bottom:
            self.put(y, x, "Latest decision", space, 3, bold=True)
            self.put(y+1, x, decisions.splitlines()[-1], space)
            y += 3
        if p["events"] and y+1 < bottom:
            self.put(y, x, "Activity", space, 1, bold=True)
            for i, event in enumerate(reversed(p["events"][-(bottom-y-1):]), y+1):
                self.put(i, x, att.elapsed_time(event["at"]), 6, 2)
                self.put(i, x+7, event["message"], space-7)
        self.screen.refresh()

    def perform(self, p, row, key):
        pid, sid = p["id"], p["sid"]
        if key == "L":
            self.notice = project_lead.choose(p, row) or ""
            return
        if key in ("n", "a"):
            print("\033[2J\033[H", end="", flush=True)
            self.notice = cli.ask_task(p, key == "a") or ""
            return
        if key == "A":
            names = cli.ask("Launch tasks (space separated names) › ").split()
            for name in names:
                cli.launch(pid, name, False)
            return
        if key == "e":
            return cli.editor(pid)
        if key == "b":
            return bring(pid)
        if key == "c":
            message = cli.ask("Decision › ").strip()
            if message:
                with db.edit() as data:
                    db.decide(data[pid], message, None)
            return
        if not row:
            return
        t = row["task"]
        if key == "E":
            text = cli.ask(f"Planned prompt [{t['prompt']}] › ").strip()
            base = cli.ask(f"Git base [{t['base']}] › ").strip()
            return cli.revise(pid, t["id"], text or t["prompt"], base)
        if key == "p":
            return att.open_pr(row["key"])
        if t.get("finished"):
            raise ValueError("Task " + t["finished"])
        if key == "d" and t.get("root"):
            return review.diff_view(t["root"], row["key"])
        if key == "D" and cli.ask("Move " + t["name"] + " to its own session? [y/N] ") == "y":
            return cli.detach(pid, t["id"])
        if key == "R":
            with db.edit() as data:
                db.mark_ready(data[pid], db.find(data[pid], t["id"]))
        if key == "x":
            if not t.get("root"):
                if cli.ask("Cancel " + t["name"] + "? [y/N] ") != "y":
                    return
                with db.edit() as data:
                    current = db.find(data[pid], t["id"])
                    if any(t["id"] in other["after"] and not other.get("finished") for other in data[pid]["tasks"]):
                        raise ValueError("Other plans depend on this task")
                    if not current.get("root"):
                        current["finished"] = "cancelled"
                        db.record(data[pid], "Cancelled " + t["name"])
                return
            print(t["root"], t["branch"])
            print(cli.git(t["root"], "status", "--short", "--ignored"))
            print(cli.git(t["root"], "log", "--oneline", cli.git(t["repo"], "rev-parse", "HEAD") + "..HEAD"))
            if cli.ask("Close tab and remove checkout including local files and branch? [y/N] ") == "y":
                cli.finish(sid, t.get("window"), t["root"])
        if key in ("\n", "\r", curses.KEY_ENTER):
            if row["panes"]:
                return att.jump(sid, row["block"], t["window"])
            if cli.ask(f"Start {t['name']} with a fresh Codex thread? [Y/n] ").lower() != "n":
                cli.launch(pid, t["id"])

    def board(self, pid, pool):
        self.notice = ""
        index, due, checks = 0, 0, 0
        mode, offset = None, 0
        sid = db.read()[pid]["sid"]
        self.screen.timeout(900)
        while True:
            try:
                if self.loading_prs and self.loading_prs.poll() is not None:
                    self.loading_prs = None
                    due = 0
                if time.monotonic() >= checks:
                    self.refresh_prs(force=checks == -1, session=sid)
                    checks = time.monotonic() + 180
                if time.monotonic() >= due:
                    p = db.read()[pid]
                    items = rows(p)
                    due = time.monotonic() + 5
                index = min(index, max(0, len(items)-1))
                row = items[index] if items else None
                groups = actions(p, row)
                if mode:
                    offset = self.draw_panel(p, groups, mode, offset)
                else:
                    self.paint(p, items, index, groups)
                key = self.screen.get_wch()
                self.notice = ""
                if mode and (key in ("\x1b", mode) or (mode == "v" and key == "q")):
                    mode = None
                    continue
                if mode and key in (curses.KEY_NPAGE, curses.KEY_PPAGE):
                    step = max(1, self.screen.getmaxyx()[0]-6)
                    offset += step if key == curses.KEY_NPAGE else -step
                    continue
                if mode and key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                    offset += 1 if key in ("j", curses.KEY_DOWN) else -1
                    continue
                if mode == "v" and key not in ("e", "c"):
                    continue
                if key in ("?", "v"):
                    mode, offset = key, 0
                    continue
                if key == "\x1b":
                    att.run("rex", "-C", att.app_client(), "do", "client.navigate.back")
                    continue
                if key == "q":
                    return
                if key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                    index = (index + (1 if key in ("j", curses.KEY_DOWN) else -1)) % max(1, len(items))
                    continue
                action = "Enter" if key in ("\n", "\r", curses.KEY_ENTER) else key
                if key not in ("e", "c") and not any(action in group for group in groups.values()):
                    continue
                if mode == "?":
                    mode = None
                if key == "r":
                    checks = -1
                elif key == "f" and items:
                    self.compose(items[index], pool)
                    self.screen.timeout(900)
                else:
                    curses.endwin()
                    self.perform(p, row, key)
                due = 0
            except cli.Cancelled:
                due = 0
            except curses.error:
                continue
            except (*att.ERRORS, RuntimeError, KeyboardInterrupt, EOFError) as exc:
                self.notice = str(exc)
                self.put(1, 1, self.notice, self.screen.getmaxyx()[1]-2, 4)
                self.screen.refresh()
                time.sleep(1)
                due = 0
            finally:
                self.screen.refresh()


def start(pid):
    curses.set_escdelay(35)
    with ThreadPoolExecutor(max_workers=1) as pool:
        def run(screen):
            board = Board(screen)
            try:
                board.board(pid, pool)
            finally:
                if board.loading_prs:
                    board.loading_prs.terminate()
                    board.loading_prs.wait()
        curses.wrapper(run)
