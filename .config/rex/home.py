"""Rex launcher tab. Keep repository paths and preferences local to this machine."""
import curses
import json
import os
import re
import subprocess
import sys
import time
import unicodedata
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from pathlib import Path

import attention as att

STATE = Path.home() / ".local/state/rex-attention/home.json"
ROOT = Path(__file__).resolve().parent


@lru_cache(maxsize=512)
def primary(directory):
    path = Path(directory).expanduser().resolve()
    if path.is_dir():
        for root in (path, *path.parents):
            if (root / ".git").exists():
                try:
                    info = att.run("git", "-C", str(root), "worktree", "list", "--porcelain", "-z")
                    return info.split("\0", 1)[0].removeprefix("worktree ")
                except att.ERRORS:
                    return None


def discover():
    try:
        paths = att.run("zoxide", "query", "-l").splitlines()
    except att.ERRORS:
        return []
    return list(dict.fromkeys(repo for path in paths if (repo := primary(path))))


def sessions(refresh_prs=False):
    data = json.loads(att.run("rex", "do", str(ROOT / "attention.lua"),
                              "exclude=" + att.BLOCK, "--json"))
    result = []
    for session in data:
        label = session["label"].split("  ⟦")[0]
        if re.fullmatch(r"(?:\d+ · )?🚀", label):
            continue
        state, stamp, pane = att.agent(session.get("panes") or [])
        cwd = pane.get("cwd")
        session.update(label=label, state=state, stamp=stamp, block=pane.get("id", "-"),
                       repo=primary(cwd) if cwd else None)
        result.append(session)
    # Keep the five-second refresh local. GitHub is queried on explicit refresh.
    if refresh_prs:
        with ThreadPoolExecutor(max_workers=5) as workers:
            list(workers.map(att.describe, result))
    for task in result:
        task["pr"] = pr_label(task["session_id"])
    return sorted(result, key=lambda s: (list(att.STATES).index(s["state"]), -s["stamp"]))


def short(path):
    return re.sub("^" + re.escape(str(Path.home())) + "/", "~/", path)


def choose(items, prompt, allow_input=False):
    args = ["fzf", "--layout=reverse", "--prompt", prompt + " › ", "--no-sort"]
    if allow_input:
        args += ["--print-query", "--header", "Enter select   Ctrl-Y use typed path or URL",
                 "--bind", "ctrl-y:print-query"]
    result = subprocess.run(args, input="\n".join(items), text=True, stdout=subprocess.PIPE)
    lines = result.stdout.splitlines()
    if lines and result.returncode in (0, 1):
        return lines[-1]


def add_repo(clone):
    if clone:
        print("Loading GitHub repositories…", flush=True)
        try:
            repos = att.run("gh", "repo", "list", "--limit", "200", "--json",
                            "nameWithOwner", "-q", ".[].nameWithOwner").splitlines()
        except att.ERRORS:
            repos = []
        name = choose(repos, "GitHub owner/repo or URL", True)
        if not name:
            return
        if not re.fullmatch(r"(?:(?:https://github.com/|git@github.com:))?[\w.-]+/[\w.-]+", name):
            raise ValueError("Use a GitHub URL or owner/repo")
        default = Path.home() / name.split("/")[-1].removesuffix(".git")
        dest = input(f"Clone into [{default}] › ").strip()
        directory = Path(dest or default).expanduser().absolute()
        if directory.exists():
            raise ValueError("Destination exists. Use a to add a local repo.")
        subprocess.run(["gh", "repo", "clone", name, str(directory)], check=True)
    else:
        try:
            paths = att.run("zoxide", "query", "-l").splitlines()
        except att.ERRORS:
            paths = []
        directory = choose(paths, "Local directory", True)
        if not directory:
            return
    primary.cache_clear()
    repo = primary(directory)
    if not repo:
        raise ValueError("No Git checkout found at that path")
    return repo


def launch(repo):
    if not (Path(repo) / ".git").exists():
        raise ValueError("Checkout no longer exists. Press r to refresh.")
    sid = att.run("rex", "new", "-c", repo, "--shell=none", "--", "/bin/zsh", "-lic", "_rexwt_start")
    att.jump(sid)


def clip(text, width):
    clean = "".join(c if c.isprintable() else " " for c in text)
    used = 0
    for i, char in enumerate(clean):
        used += 2 if unicodedata.east_asian_width(char) in "WF" else 1
        if used > width:
            return clean[:max(0, i-1)] + "…"
    return clean


def pr_label(sid):
    try:
        prs = json.loads((att.session_dir(sid) / "snapshot.json").read_text())
    except att.ERRORS:
        return ""
    if len(prs) == 1:
        return f"#{prs[0]['number']} {att.pr_state(prs[0])}"
    return f"{len(prs)} PRs" if prs else ""


class Home:
    def __init__(self, screen):
        self.screen = screen
        self.prefs = json.loads(STATE.read_text()) if STATE.exists() else {"pins": [], "recent": []}
        self.panel = 0
        self.loading_prs = False
        self.repos, self.tasks, self.discovered = [], [], []
        self.selected = [None, None]
        self.notice = "Discovering repositories…"
        self.refresh = 0
        curses.curs_set(0)
        curses.use_default_colors()
        for i, color in enumerate([111, 245, 214, 203, 114, 183], 1):
            curses.init_pair(i, color if curses.COLORS >= 256 else i, -1)

    def save(self, repo):
        self.selected[0] = repo
        STATE.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        STATE.write_text(json.dumps(self.prefs))
        self.update()

    def update(self):
        active = [s["repo"] for s in self.tasks if s["repo"]]
        paths = self.prefs["pins"] + self.prefs["recent"] + self.discovered + active
        self.repos = [p for p in dict.fromkeys(paths) if Path(p).is_dir()]
        self.names = Counter(Path(p).name for p in self.repos)
        self.ids = [self.repos, [s["session_id"] for s in self.tasks]]
        for index, ids in enumerate(self.ids):
            if self.selected[index] not in ids:
                self.selected[index] = ids[0] if ids else None

    def put(self, y, x, text, width, color=0, selected=False, bold=False):
        style = curses.color_pair(color) | (curses.A_BOLD if bold else 0)
        if selected:
            style |= curses.A_REVERSE
        try:
            if width > 0:
                if selected:
                    self.screen.addstr(y, x, " " * width, style)
                self.screen.addstr(y, x, clip(text, width), style)
        except curses.error:
            pass  # A resize can interrupt a frame.

    def sections(self, panel):
        rows = []
        last = None
        for i, item in enumerate(self.ids[panel]):
            if panel:
                state = self.tasks[i]["state"]
                section = {"blocked": "Needs attention", "error": "Needs attention",
                           "done": "New results", "working": "In progress"}.get(state, "Other sessions")
            elif item in self.prefs["pins"]:
                section = "Pinned"
            elif item in self.prefs["recent"]:
                section = "Recent"
            else:
                section = "Discovered"
            if section != last:
                rows.append((None, section))
                last = section
            rows.append((i, item))
        return rows

    def draw(self):
        h, w = self.screen.getmaxyx()
        self.screen.erase()
        if h < 9 or w < 38:
            self.put(0, 0, "Enlarge Home to 38 × 9", w)
            return
        left = max(24, min(42, w // 3))
        counts = Counter(t["repo"] for t in self.tasks)
        need = sum(t["state"] in ("blocked", "error", "done") for t in self.tasks)
        self.put(0, 2, "🚀  Home", 14, 1, bold=True)
        self.put(0, 16, f"{need} need attention   {len(self.tasks)} sessions", w-17, 3 if need else 2)
        self.put(1, 1, "─" * (w-2), w-2, 2)
        for panel, ids in enumerate(self.ids):
            if w < 83 and panel != self.panel:
                continue
            x, width = (2, w-4) if w < 83 else ((2, left-4) if panel == 0 else (left+2, w-left-4))
            active = self.panel == panel
            title = ["Repositories", "Sessions"][panel]
            self.put(2, x, ("▸ " if active else "  ") + f"{title}   {len(ids)}", width, 1 if active else 2, bold=True)
            rows = self.sections(panel)
            if not rows:
                message = "No other sessions" if panel else "a add local   c clone"
                self.put(4, x, message, width, 2)
            cursor = next((i for i, (idx, k) in enumerate(rows)
                           if idx is not None and k == self.selected[panel]), 0)
            size = h-7
            start = max(0, min(cursor-size//2, len(rows)-size))
            for row, (index, key) in enumerate(rows[start:start+size], 3):
                if index is None:
                    self.put(row, x, "  " + key.upper(), width, 2, bold=True)
                    continue
                chosen = active and key == self.selected[panel]
                if panel == 0:
                    pin = key in self.prefs["pins"]
                    name = Path(key).name
                    if self.names[name] > 1:
                        name = short(key)
                    number = str(counts[key]) if counts[key] else ""
                    line = ("★ " if pin else "  ") + clip(name, width-6).ljust(width-5) + number
                    self.put(row, x, line, width, 3 if pin else 0, chosen)
                else:
                    task = self.tasks[index]
                    state = task["state"]
                    color = {"blocked": 3, "error": 4, "done": 5, "working": 1}.get(state, 2)
                    pr = task["pr"]
                    span = min(width, 100)
                    elapsed = att.elapsed_time(task["stamp"]) if span >= 52 else ""
                    space = span-14-(7 if elapsed else 0)-len(pr)
                    self.put(row, x, "● " + att.STATES[state][0].ljust(12), 14, color, chosen)
                    self.put(row, x+14, task["label"], space-1, 0, chosen)
                    self.put(row, x+14+space, pr, len(pr), 6, chosen)
                    if elapsed:
                        self.put(row, x+span-7, elapsed.rjust(7), 7, 2, chosen)
        if w >= 83:
            for y in range(2, h-4):
                self.put(y, left, "│", 1, 2)
        self.put(h-4, 1, "─" * (w-2), w-2, 2)
        item = self.selected[self.panel]
        detail = next((t["label"] for t in self.tasks if t["session_id"] == item), "") if self.panel else short(item or "")
        self.put(h-3, 2, "Refreshing pull requests…" if self.loading_prs else self.notice or detail, w-4, 1)
        self.put(h-2, 2, "Tab switch   j/k move   Enter " + ("jump   p PRs" if self.panel else "new task   * pin") + "   / search", w-4)
        self.put(h-1, 2, "g new task   a add   c clone   r refresh   q close Home", w-4, 2)

    def action(self, key):
        repo = self.selected[0]
        if key in ("a", "c"):
            repo = add_repo(key == "c")
            if repo:
                self.panel = 0
                self.remember(repo)
                self.notice = "Added " + short(repo) + "   Enter to launch"
            return
        if key == "g" or key == "/" and not self.panel:
            picked = choose([short(p) for p in self.repos], "Select repository")
            if not picked:
                return
            repo = str(Path(picked).expanduser())
            self.panel = 0
            self.selected[0] = repo
            if key == "/":
                return
        elif self.panel:
            if key == "/":
                labels = [s["label"] for s in self.tasks]
                label = choose(labels, "Find session")
                if label:
                    self.selected[1] = self.ids[1][labels.index(label)]
                return
            sid = self.selected[1]
            if sid:
                task = self.tasks[self.ids[1].index(sid)]
                if key == "p":
                    att.describe(task)
                    att.open_pr(sid)
                else:
                    att.jump(sid, task["block"])
            return
        if repo:
            launch(repo)
            self.remember(repo)

    def remember(self, repo):
        self.prefs["recent"] = [repo] + [x for x in self.prefs["recent"] if x != repo]
        self.save(repo)

    def loop(self, pool):
        self.update()
        discovery = pool.submit(discover)
        snapshot = None
        refresh_prs = False
        while True:
            if discovery and discovery.done():
                self.discovered = discovery.result()
                discovery = None
                self.notice = ""
                self.update()
            if snapshot and snapshot.done():
                try:
                    self.tasks = snapshot.result()
                    self.update()
                except att.ERRORS as exc:
                    self.notice = str(exc)
                snapshot = None
                self.loading_prs = False
            if not snapshot and time.monotonic() >= self.refresh:
                snapshot = pool.submit(sessions, refresh_prs)
                self.loading_prs, refresh_prs = refresh_prs, False
                self.refresh = time.monotonic() + 5
            self.screen.timeout(250 if snapshot or discovery else 1200)
            self.draw()
            try:
                key = self.screen.get_wch()
            except curses.error:
                continue
            self.notice = ""
            ids = self.ids[self.panel]
            current = self.selected[self.panel]
            if key == "q":
                return
            if key in ("\t", "h", "l", curses.KEY_LEFT, curses.KEY_RIGHT):
                self.panel = (1-self.panel if key == "\t" else int(key in ("l", curses.KEY_RIGHT)))
            elif ids and key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                step = 1 if key in ("j", curses.KEY_DOWN) else -1
                self.selected[self.panel] = ids[(ids.index(current)+step) % len(ids)]
            elif key == "*" and current and not self.panel:
                pins = self.prefs["pins"]
                if current in pins:
                    pins.remove(current)
                else:
                    pins.insert(0, current)
                self.save(current)
            elif key == "r":
                primary.cache_clear()
                discovery = pool.submit(discover)
                refresh_prs = True
                self.refresh = 0
            elif key in ("g", "/", "a", "c", "\n", "\r", curses.KEY_ENTER) or key == "p" and self.panel:
                curses.endwin()
                try:
                    self.action(key)
                except (*att.ERRORS, RuntimeError, KeyboardInterrupt, EOFError) as exc:
                    self.notice = str(exc)
                finally:
                    self.screen.refresh()
                    self.refresh = 0


if __name__ == "__main__":
    # Wait until this tab exists in the app before requesting it by ID.
    if "--focus" in sys.argv:
        try:
            here = json.loads(att.run("rex", "whoami", "--json"))
            att.jump(here["session_id"], window=here["window_id"])
        except (*att.ERRORS, RuntimeError):
            pass  # Home remains usable when client remote control is unavailable.
    os.environ.setdefault("ESCDELAY", "30")
    with ThreadPoolExecutor(max_workers=2) as pool:
        curses.wrapper(lambda screen: Home(screen).loop(pool))
