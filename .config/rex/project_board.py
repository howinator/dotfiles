"""Task board for one Rex project. Reuse Home's rendering and verified composer."""
import curses
import subprocess
import time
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


class Board(home.Home):
    def shortcuts(self, h, width):
        groups = (
            "Enter open/start|L leadership menu|n new|j/k move|Esc back",
            "a plan|E revise|A launch|b bring|D detach|x finish/cancel|r refresh",
            "e brief|v notes|c decide|f follow-up|d diff|p PRs|R ready|q close",
        )
        gap = 2 if width < 90 else 3
        lines = []
        for group in groups:
            x = 0
            for action in group.split("|"):
                if not x or x + len(action) > width:
                    lines.append([])
                    x = 0
                lines[-1].append((x, *action.split(" ", 1)))
                x += len(action) + gap
        lines = lines[:max(1, h-6)]
        top = h - len(lines)
        for y, line in enumerate(lines, top):
            for x, key, label in line:
                self.put(y, 2+x, key, len(key), 6 if key == "L" else 1, bold=True)
                self.put(y, 3+x+len(key), label, width-x-len(key)-1)
        self.put(top-1, 2, self.notice or "─" * width, width, 3 if self.notice else 2)
        return top-1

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

    def paint(self, p, items, index):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = w - 4
        if h < 8 or width < 28:
            self.put(0, 0, "Resize · q close", w)
            self.screen.refresh()
            return
        bottom = self.shortcuts(h, width)
        path = db.ROOT / p["id"]
        brief = (path / "brief.md").read_text().strip()
        position = f"{index+1} / {len(items)}" if items else "0 tasks"
        self.put(0, 2, "◈  " + p["name"], width-len(position)-2, 1, bold=True)
        self.put(0, 2+width-len(position), position, len(position), 2)
        self.put(1, 2, brief.split("\n")[0] or "Press e to write a project brief", width, 2)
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
        if key == "v":
            return subprocess.run(["less", "-X"], input=db.context(p), text=True)
        if key == "+":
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
            text = cli.ask(f"Task [{t['prompt']}] › ").strip()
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
                self.paint(p, items, index)
                key = self.screen.get_wch()
                self.notice = ""
                if key == "\x1b":
                    att.run("rex", "-C", att.app_client(), "do", "client.navigate.back")
                    continue
                if key == "q":
                    return
                if key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                    index = (index + (1 if key in ("j", curses.KEY_DOWN) else -1)) % max(1, len(items))
                    continue
                if key == "r":
                    checks = -1
                elif key == "f" and items:
                    self.compose(items[index], pool)
                    self.screen.timeout(900)
                elif key in (*"naLAEe+cvpdDRx", "\n", "\r", curses.KEY_ENTER):
                    curses.endwin()
                    self.perform(p, items[index] if items else None, key)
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
