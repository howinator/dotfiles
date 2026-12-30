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


def describe(p, row):
    t = row["task"]
    bits = [t["name"], phase(p, row), row["pr"], t["branch"], t.get("status", "")]
    if not t.get("root") and not t.get("finished"):
        bits.append(t["prompt"])
    if t["seen"] < p["revision"] and not t.get("finished"):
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
    def paint(self, p, items, index):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = w - 4
        self.put(0, 2, "◈  " + p["name"] + f"     {len(items)} tasks", width, 1, bold=True)
        path = db.ROOT / p["id"]
        brief = (path / "brief.md").read_text().strip()
        self.put(1, 2, brief.split("\n")[0] or "Press e to write a project brief", width, 2)
        count = max(1, h // 2 - 2)
        first = max(0, index - count + 1)
        for i, row in enumerate(items[first:first+count], first):
            t = row["task"]
            color = 4 if row["alert"] else 3 if row["state"] == "blocked" else 1 if row["panes"] else 2
            mark = "♛ " if t["lead"] and not t.get("finished") else "  "
            self.put(3+i-first, 2, mark + describe(p, row), width, color, i == index)
        y = count + 4
        if items:
            t = items[index]["task"]
            self.put(y, 2, f"{Path(t['repo']).name}   {t['base']} → {t['branch']}   {t['prompt']}", width, 6)
            self.put(y+1, 2, t.get("status", ""), width)
        decisions = (path / "decisions.md").read_text().splitlines()
        self.put(y+2, 2, "Latest decision  " + (decisions[-1] if decisions else "—"), width, 3)
        for i, event in enumerate(reversed(p["events"][-max(1, h-y-7):])):
            self.put(y+4+i, 2, f"{att.elapsed_time(event['at']):>4}  {event['message']}", width, 2)
        self.put(h-3, 2, self.notice or "Esc back  a plan  E revise  A launch  L leadership…  x finish  r refresh", width, 3)
        self.put(h-2, 2, "Enter open/start  n new  + Add existing session  D Move to own session", width, 1)
        self.put(h-1, 2, "e brief  v context  c decide  f follow-up  d diff  p PRs  R ready  q close", width, 2)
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
