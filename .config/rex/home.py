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
import review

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


def group_name(sid):
    try:
        return (STATE.parent / sid / "group").read_text().strip()
    except FileNotFoundError:
        return ""


def assign_group(task, tasks):
    sid = task["session_id"]
    if re.fullmatch(r"(?:\d+ · )?🚀", task["label"]):
        raise ValueError("The launcher stays outside session groups.")
    choices = ["Ungrouped", "Backburner"]
    choices += sorted({t["group"] for t in tasks if t["group"]} - set(choices))
    group = choose(choices, "Move " + task["label"] + " to", True,
                   "Enter move   Ctrl+Y create group")
    if not group:
        return
    group = group.strip()
    if not re.fullmatch(r"[\w][\w .-]{0,23}", group):
        raise ValueError("Use up to 24 letters, numbers, spaces, dots, underscores or hyphens.")
    group = next((name for name in choices if name.casefold() == group.casefold()), group)
    if group == "Ungrouped":
        group = ""
    path = att.session_dir(sid) / "group"
    temp = path.with_suffix(f".{os.getpid()}.tmp")
    temp.write_text(group)
    temp.replace(path)
    try:
        att.run("rex", "do", "-s", sid, str(ROOT / "session-index.lua"), "regroup=" + sid)
    except att.ERRORS:
        path.write_text(task["group"])
        raise ValueError("Group move failed. Refresh and try again.") from None
    task["group"] = group


def sessions(picker=False, sidebar=False):
    data = json.loads(att.run("rex", "do", str(ROOT / "attention.lua"),
                              "exclude=" + att.BLOCK, "picker=" + str(picker).lower(), "--json"))
    result = []
    for session in data:
        label = re.sub(r"[\x00-\x1f]", " ", session["label"].split("  ⟦")[0])
        if (sidebar or not picker) and re.fullmatch(r"(?:\d+ · )?🚀", label):
            continue
        state, stamp, pane = att.agent(session.get("panes") or [])
        cwd = pane.get("cwd")
        session.update(label=label, group=group_name(session["session_id"]), state=state, stamp=stamp, block=pane.get("id", "-"),
                       repo=primary(cwd) if cwd and not picker else None)
        result.append(session)
    for task in result:
        task["pr"], task["compact_pr"], task["alert"] = pr_label(task["session_id"])
    if sidebar:
        return result  # Keep group-relative numbers stable while status changes.
    return sorted(result, key=lambda s: (min(1.5 if s["alert"] else 99, list(att.STATES).index(s["state"])),
                                         s["stamp"] if s["state"] in ("blocked", "error") else -s["stamp"]))


def short(path):
    return re.sub("^" + re.escape(str(Path.home())) + "/", "~/", path)


def choose(items, prompt, allow_input=False, hint="Enter select   Ctrl-Y use typed path or URL"):
    args = ["fzf", "--layout=reverse", "--prompt", prompt + " › ", "--no-sort"]
    if allow_input:
        args += ["--print-query", "--header", hint,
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


def sync_main(repo, pull):
    if not (Path(repo) / ".git").exists():
        raise ValueError("Checkout no longer exists. Press r to refresh.")

    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args], text=True).strip()

    print(f"Fetching origin/main in {short(repo)}…", flush=True)
    git("fetch", "--no-tags", "origin", "refs/heads/main:refs/remotes/origin/main")
    if not pull:
        return "Fetched origin/main"
    if git("branch", "--show-current") != "main":
        return "Fetched only · primary checkout isn't on main"
    if git("status", "--porcelain"):
        return "Fetched only · main has local changes"
    before = git("rev-parse", "HEAD")
    target = git("rev-parse", "refs/remotes/origin/main")
    if before == target:
        return "Main is up to date"
    ahead, behind = map(int, git("rev-list", "--left-right", "--count", before + "..." + target).split())
    if ahead:
        return "Fetched only · main has diverged" if behind else "Fetched only · main is ahead"
    git("merge", "--ff-only", "--no-autostash", target)
    return f"Updated main by {behind} commit{'s' if behind != 1 else ''}"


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


def wrap_lines(text, width, cursor=0):
    rows, start, cells, caret = [], 0, 0, 0
    for i, char in enumerate(text):
        size = 2 if unicodedata.east_asian_width(char) in "WF" else 1
        if cells + size > width:
            rows.append(text[start:i])
            start, cells = i, 0
        if i == cursor:
            caret = len(rows)
        cells += size
    return rows + [text[start:]], caret


def pr_label(sid):
    folder = att.session_dir(sid)
    missing = (folder / "lookup-failed").exists()
    try:
        prs = json.loads((folder / "snapshot.json").read_text())
    except att.ERRORS:
        return "", "", False
    if not prs:
        return ("PR ?", "PR ?", False) if missing else ("", "", False)
    summary = att.pr_summary({p["url"]: p for p in prs}, missing)
    alert = next((p for p in prs if p.get("attention")), None)
    if alert:
        compact = "Changes" if alert.get("review") == "Changes requested" else "CI fail"
    else:
        compact = f"{len(prs)} PRs" if len(prs) > 1 else f"#{prs[0]['number']}"
    return summary, compact, bool(alert)


def capture(target):
    sid, block = target
    try:
        output = att.run("rex", "capture", "-s", sid, "-b", block, "--trim", "--unwrap")
        return target, output.splitlines()[-100:] or ["No output yet"]
    except att.ERRORS:
        return target, ["Preview unavailable"]


class Home:
    grouped = True
    picker = False
    query = ""

    def __init__(self, screen, picker=False):
        self.picker = picker
        self.preview = picker
        self.pending = self.preview_key = None
        self.preview_due = 0
        self.all_tasks = []
        self.screen = screen
        self.prefs = json.loads(STATE.read_text()) if not picker and STATE.exists() else {"pins": [], "recent": []}
        self.panel = int(picker)
        self.loading_prs = None
        self.repos, self.tasks, self.discovered = [], [], []
        self.selected = [None, None]
        self.notice = "Loading sessions…" if picker else "Discovering repositories…"
        self.refresh = 0
        curses.curs_set(0)
        curses.use_default_colors()
        for i, color in enumerate([111, 245, 214, 203, 114, 183], 1):
            curses.init_pair(i, color if curses.COLORS >= 256 else i, -1)
            if curses.COLORS >= 256:
                curses.init_pair(i+7, color if i != 2 else 250, 237)
        if curses.COLORS >= 256:
            curses.init_pair(7, 255, 237)

    def save(self, repo):
        self.selected[0] = repo
        STATE.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        STATE.write_text(json.dumps(self.prefs))
        self.update()

    def update(self):
        active = [s["repo"] for s in self.tasks if s["repo"]]
        paths = [] if self.picker else self.prefs["pins"] + self.prefs["recent"] + self.discovered + active
        self.repos = [p for p in dict.fromkeys(paths) if Path(p).is_dir()]
        self.names = Counter(Path(p).name for p in self.repos)
        self.ids = [self.repos, [s["session_id"] for s in self.tasks]]
        for index, ids in enumerate(self.ids):
            if self.selected[index] not in ids:
                self.selected[index] = ids[0] if ids else None

    def put(self, y, x, text, width, color=0, selected=False, bold=False):
        style = curses.color_pair(color) | (curses.A_BOLD if bold else 0)
        if selected:
            style = curses.color_pair(color + 7) if getattr(curses, "COLORS", 0) >= 256 else style | curses.A_REVERSE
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
                if self.tasks[i].get("alert"):
                    section = "Needs attention"
                if self.grouped and self.tasks[i].get("group"):
                    section = "Group · " + self.tasks[i]["group"]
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

    def draw_sessions(self, x, width, top, height, active):
        ids = self.ids[1]
        title = f"Sessions   {len(ids)}"
        if self.picker:
            title += f"/{len(self.all_tasks)}    › " + (self.query or "Type to filter")
        self.heading(x, width, top, title, active)
        if not ids:
            self.put(top+2, x+2, "No matches" if self.query else "No other sessions", width-2, 2)
        for row, index, key, chosen in self.visible(1, top, height, active):
            if index is None:
                self.put(row, x+2, key.upper(), width-2, 2, bold=True)
                continue
            task = self.tasks[index]
            state = task["state"]
            color = {"blocked": 3, "error": 4, "done": 5, "working": 1}.get(state, 2)
            elapsed = att.elapsed_time(task["stamp"]) if width >= 52 else ""
            pr = task["pr"]
            if len(pr) > width-27:
                pr = task["compact_pr"]
            end = x + width
            if chosen:
                self.put(row, x, "", width, selected=True)
            if elapsed:
                end -= 7
                self.put(row, end, elapsed.rjust(7), 7, 2, chosen)
            if pr:
                end -= len(pr)
                self.put(row, end, pr, len(pr), 4 if task.get("alert") else 6, chosen)
            self.put(row, x, "● " + att.STATES[state][0], 14, color, chosen)
            self.put(row, x+14, task["label"], end-x-15, 0, chosen)

    def heading(self, x, width, top, title, active):
        self.put(top, x, ("▸ " if active else "  ") + title, width, 1 if active else 2, bold=True)

    def visible(self, panel, top, height, active):
        rows = self.sections(panel)
        cursor = next((i for i, (idx, k) in enumerate(rows)
                       if idx is not None and k == self.selected[panel]), 0)
        size = height-1
        start = max(0, min(cursor-size//2, len(rows)-size))
        for row, (index, key) in enumerate(rows[start:start+size], top+1):
            yield row, index, key, active and key == self.selected[panel]

    def draw_repos(self, x, width, top, height):
        active = not self.panel
        counts = Counter(t["repo"] for t in self.tasks)
        self.heading(x, width, top, f"Repositories   {len(self.repos)}", active)
        if not self.repos:
            self.put(top+2, x+2, "a add local   c clone", width-2, 2)
        for row, index, key, chosen in self.visible(0, top, height, active):
            if index is None:
                self.put(row, x+2, key.upper(), width-2, 2, bold=True)
                continue
            pin = key in self.prefs["pins"]
            name = Path(key).name
            if self.names[name] > 1:
                name = short(key)
            number = str(counts[key]) if counts[key] else ""
            line = ("★ " if pin else "  ") + clip(name, width-6).ljust(width-5) + number
            self.put(row, x, line, width, 3 if pin else 0, chosen)

    def draw_preview(self, x, width, top, height):
        self.heading(x, width, top, "Terminal preview", False)
        if not self.tasks:
            return
        lines = self.preview_lines if self.preview_key == self.target() else ["Loading…"]
        for y, line in enumerate(lines[-(height-1):], top+1):
            self.put(y, x, line[:width].expandtabs(4), width)

    def draw(self):
        h, w = self.screen.getmaxyx()
        self.screen.erase()
        if h < 9 or w < 38:
            self.put(0, 0, "Enlarge to 38 × 9", w)
            return
        total = self.all_tasks if self.picker else self.tasks
        need = sum(t["state"] in ("blocked", "error", "done") or t.get("alert", False) for t in total)
        self.put(0, 2, "🚀  Attention" if self.picker else "🚀  Home", 14, 1, bold=True)
        noun = "session" if len(total) == 1 else "sessions"
        self.put(0, 18, f"Needs attention  {need}     {len(total)} {noun}", w-19, 3 if need else 2)
        self.put(1, 1, "─" * (w-2), w-2, 2)
        height = h-6
        divider = None
        if self.picker:
            width = w-4
            if self.preview and w >= 120:
                divider = min(100, w*55//100)
                width = divider-4
                self.draw_preview(divider+2, w-divider-4, 2, height)
            elif self.preview and h >= 17:
                bottom = max(4, height*2//5)
                height -= bottom+1
                self.put(height+2, 1, "─" * (w-2), w-2, 2)
                self.draw_preview(2, w-4, height+3, bottom)
            self.draw_sessions(2, width, 2, height, True)
        elif w >= 83:
            divider = min(42, w//3)
            self.draw_repos(2, divider-4, 2, height)
            self.draw_sessions(divider+2, w-divider-4, 2, height, self.panel == 1)
        elif self.panel:
            self.draw_sessions(2, w-4, 2, height, True)
        else:
            self.draw_repos(2, w-4, 2, height)
        if divider:
            for y in range(2, h-4):
                self.put(y, divider, "│", 1, 2)
        self.put(h-4, 1, "─" * (w-2), w-2, 2)
        item = self.selected[self.panel]
        detail = short(item or "")
        if self.panel and item:
            selected = self.tasks[self.ids[1].index(item)]
            group = selected.get("group")
            detail = (f"[{group}] " if group else "") + selected["label"] + "   " + selected["pr"]
        self.put(h-3, 2, "Refreshing pull requests…" if self.loading_prs else self.notice or detail, w-4, 1)
        first = "Tab switch   j/k move   Enter " + ("jump   p PRs" if self.panel else "new task   * pin") + "   / search"
        second = "f fetch   p pull main   g new task   a add   c clone   r refresh   q close"
        if self.panel:
            mode = "status" if self.grouped else "groups"
            if self.picker:
                first = "Enter jump   ^F follow up   ^D diff   ^P PRs   ^R refresh"
                second = f"^G move group   ^T by {mode}   ^/ preview   ^U clear   Esc close"
            else:
                second = f"f follow up   d diff   ^G move group   ^T by {mode}   r refresh   q close"
        self.put(h-2, 2, first, w-4)
        self.put(h-1, 2, second, w-4, 2)

    def target(self):
        if self.selected[1]:
            task = self.tasks[self.ids[1].index(self.selected[1])]
            return task["session_id"], task["block"]

    def filter_tasks(self):
        self.tasks = self.all_tasks
        if self.query:
            # Preserve fzf's fuzzy matching and the attention order of the results.
            lines = [f"{i}\t{att.STATES[t['state']][0]} {t['label']} {t.get('group', '')} {t['pr']}"
                     for i, t in enumerate(self.all_tasks)]
            result = subprocess.run(["fzf", "--no-sort", "--nth=2..", "--delimiter=\t",
                                     "--filter", self.query], input="\n".join(lines),
                                    text=True, capture_output=True)
            self.tasks = [self.all_tasks[int(line.split("\t")[0])] for line in result.stdout.splitlines()]
        if self.grouped:
            self.tasks = sorted(self.tasks, key=lambda t: (t.get("group") == "Backburner", t.get("group", "")))
        self.update()

    def edit_query(self, key):
        if key in ("\x7f", "\b", curses.KEY_BACKSPACE):
            self.query = self.query[:-1]
        elif key == "\x15":
            self.query = ""
        elif isinstance(key, str) and key.isprintable():
            self.query += key
        else:
            return False
        self.selected[1] = None
        self.filter_tasks()
        return True

    def poll_preview(self, pool):
        if self.pending and self.pending.done():
            self.preview_key, self.preview_lines = self.pending.result()
            self.pending = None
        target = self.target()
        if self.preview and target and not self.pending and (
                target != self.preview_key or time.monotonic() >= self.preview_due):
            self.pending = pool.submit(capture, target)
            self.preview_due = time.monotonic() + 5

    def workspaces(self):
        self.notice = ""
        current = json.loads(att.run("rex", "whoami", "--json"))["session_id"]
        groups = {}
        active, cursor = None, 0
        for task in sessions(picker=True, sidebar=True):
            name = task["group"]
            members = groups.setdefault(name, [])
            if task["session_id"] == current:
                active, cursor = name, len(members)
            members.append(task)
        if not groups:
            self.screen.erase()
            self.put(1, 1, "No sessions outside Home", 30, 2)
            self.put(3, 1, "Press any key to close", 30)
            self.screen.get_wch()
            return
        names = list(groups)
        active = active if active is not None else names[0]
        while True:
            h, w = self.screen.getmaxyx()
            self.screen.erase()
            self.put(0, 1, "WORKSPACES", w-2, 1, bold=True)
            self.put(1, 1, "─" * max(0, w-2), w-2, 2)
            rows = []
            for name, members in groups.items():
                expanded = name == active
                title = ("▾ " if expanded else "▸ ") + (name or "Ungrouped")
                needs = sum(t["state"] in ("blocked", "error", "done") or t["alert"] for t in members)
                count = str(len(members)) + (f"  !{needs}" if needs else "")
                rows.append((title, count, 1 if expanded else 2, False))
                if expanded:
                    for i, task in enumerate(members):
                        label = re.sub(r"^\d+ · ", "", task["label"])
                        mark = {"blocked": "?", "error": "!", "done": "✓", "working": "•"}.get(task["state"], "")
                        if task["alert"]:
                            mark = "!"
                        color = {"?": 3, "!": 4, "✓": 5, "•": 1}.get(mark, 0)
                        here = "›" if task["session_id"] == current else " "
                        rows.append((f"{here}{i+1:2}  {label}", mark, color, i == cursor))
            selected = next(i for i, row in enumerate(rows) if row[3])
            height = max(1, h-6)
            start = max(0, min(selected-height//2, len(rows)-height))
            for y, (label, suffix, color, chosen) in enumerate(rows[start:start+height], 2):
                self.put(y, 1, label, w-len(suffix)-3, color, chosen)
                self.put(y, w-len(suffix)-1, suffix, len(suffix), color, chosen)
            members = groups[active]
            task = members[cursor]
            detail = self.notice or (att.STATES[task["state"]][0] + "  " + task["pr"])
            self.put(h-4, 1, detail, w-2, 3)
            self.put(h-3, 1, "─" * max(0, w-2), w-2, 2)
            self.put(h-2, 1, "Tab group   ↑↓ session", w-2)
            self.put(h-1, 1, "1–9 / Enter jump   Esc close", w-2, 2)
            key = self.screen.get_wch()
            self.notice = ""
            if key in ("q", "\x1b"):
                return
            if key in ("\t", curses.KEY_BTAB, curses.KEY_LEFT, curses.KEY_RIGHT):
                step = -1 if key in (curses.KEY_BTAB, curses.KEY_LEFT) else 1
                active = names[(names.index(active)+step) % len(names)]
                cursor = 0
            elif key in ("j", "k", curses.KEY_UP, curses.KEY_DOWN):
                cursor = (cursor + (1 if key in ("j", curses.KEY_DOWN) else -1)) % len(members)
            elif key in ("\n", "\r", curses.KEY_ENTER) or (isinstance(key, str) and key in "123456789"):
                index = int(key)-1 if isinstance(key, str) and key.isdigit() else cursor
                if index < len(members):
                    sid = members[index]["session_id"]
                    if sid != current:
                        try:
                            att.jump(sid)
                        except (*att.ERRORS, RuntimeError):
                            self.notice = "Can't switch · reopen drawer"
                            continue
                    return

    def compose(self, task, pool):
        targets = review.targets(task)
        sid = task["session_id"]
        index = next((i for i, (block, _) in enumerate(targets) if block == task["block"]), 0)
        draft, cursor = "", 0
        presets = list(review.PROMPTS)
        menu, confirm, error = None, False, ""
        pending, lines, due = None, [], 0
        self.screen.timeout(150)
        while True:
            block, pid = targets[index]
            if pending and pending.done():
                _, lines = pending.result()
                pending = None
            if not pending and time.monotonic() >= due:
                pending = pool.submit(capture, (sid, block))
                due = time.monotonic() + 1
            h, w = self.screen.getmaxyx()
            width = max(1, w-4)
            self.screen.erase()
            self.put(0, 2, "Follow up   " + task["label"], width, 1, bold=True)
            pane = f"Pane {index+1}/{len(targets)}  {block[-8:]}"
            if len(targets) > 1:
                pane += "   Ctrl-N next pane"
            self.put(1, 2, pane, width, 2)
            text = draft if confirm else draft[:cursor] + "▏" + draft[cursor:]
            rows, caret = wrap_lines("› " + text, width, cursor+2)
            count = min(len(rows), max(1, h//3))
            start = max(0, min(caret-count//2, len(rows)-count))
            top = h-2-count
            for y, row in enumerate(rows[start:start+count], top):
                self.put(y, 2, row, width, 0, True)
            help_text = "Tab presets   Enter review   Esc cancel"
            if menu is not None:
                help_text = "↑↓ choose   Enter insert   Esc back"
                top -= len(presets)
                for i, name in enumerate(presets):
                    self.put(top+i, 2, name, width, 1, i == menu)
            elif confirm:
                help_text = "Send to this pane?   y send   Esc edit"
            self.put(h-1, 2, help_text, width, 3 if confirm else 1)
            self.put(top-1, 2, error or "─" * width, width, 4 if error else 2)
            available = max(0, top-3)
            if available:
                preview = []
                for line in reversed(lines or ["Loading terminal…"]):
                    preview.extend(reversed(wrap_lines(line.expandtabs(4), width)[0]))
                    if len(preview) >= available:
                        break
                for y, line in enumerate(reversed(preview[:available]), 2):
                    self.put(y, 2, line, width)
            if w < 38 or h < 12:
                self.screen.erase()
                self.put(0, 0, "Enlarge to 38 × 12 or Esc to cancel", w)
            try:
                key = self.screen.get_wch()
            except curses.error:
                continue
            enter = key in ("\n", "\r", curses.KEY_ENTER)
            if w < 38 or h < 12:
                if key == "\x1b":
                    return
                continue
            error = ""
            if confirm:
                if key in ("y", "Y"):
                    try:
                        review.deliver(sid, block, pid, draft)
                    except att.ERRORS as exc:
                        error, confirm = str(exc), False
                        continue
                    self.notice = "Sent to " + task["label"]
                    return
                if key in ("\x1b", "n", "N"):
                    confirm = False
                continue
            if menu is not None:
                if key in (curses.KEY_DOWN, "j", "\t"):
                    menu = (menu+1) % len(presets)
                elif key in (curses.KEY_UP, "k", curses.KEY_BTAB):
                    menu = (menu-1) % len(presets)
                elif key == "\x1b":
                    menu = None
                elif enter:
                    prompt = review.PROMPTS[presets[menu]]
                    draft = " ".join(filter(None, (prompt, draft.strip())))
                    cursor, menu = len(draft), None
                continue
            if key == "\x1b":
                return
            if key == "\t":
                menu = 0
            elif key == "\x0e" and len(targets) > 1:
                index = (index+1) % len(targets)
                pending, lines, due = None, [], 0
            elif enter and draft.strip():
                if not lines or lines == ["Preview unavailable"]:
                    error = "Wait for a terminal preview before sending."
                    continue
                draft = draft.strip()
                cursor = min(cursor, len(draft))
                confirm = True
            elif key in (curses.KEY_LEFT, curses.KEY_RIGHT):
                cursor = max(0, min(len(draft), cursor + (1 if key == curses.KEY_RIGHT else -1)))
            elif key in ("\x01", curses.KEY_HOME):
                cursor = 0
            elif key in ("\x05", curses.KEY_END):
                cursor = len(draft)
            elif key == "\x15":
                draft, cursor = "", 0
            elif key in ("\x7f", "\b", curses.KEY_BACKSPACE) and cursor:
                draft = draft[:cursor-1] + draft[cursor:]
                cursor -= 1
            elif key == curses.KEY_DC:
                draft = draft[:cursor] + draft[cursor+1:]
            elif isinstance(key, str) and key.isprintable():
                draft = draft[:cursor] + key + draft[cursor:]
                cursor += 1

    def action(self, key):
        repo = self.selected[0]
        if not self.panel and key in ("f", "p"):
            if repo:
                try:
                    result = sync_main(repo, key == "p")
                except subprocess.CalledProcessError:
                    input("Git failed. Press Enter to return.")
                    result = "Git failed"
                self.notice = result + " · " + short(repo)
            return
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
                labels = [s["label"] + ("   " + s["group"] if s.get("group") else "") for s in self.tasks]
                label = choose(labels, "Find session")
                if label:
                    self.selected[1] = self.ids[1][labels.index(label)]
                return
            sid = self.selected[1]
            if sid:
                task = self.tasks[self.ids[1].index(sid)]
                if key == "d":
                    panes = json.loads(att.run("rex", "do", "-s", sid, str(ROOT / "attention.lua"),
                                               "sid=" + sid, "--json"))
                    cwd = next((p.get("cwd") for p in panes if p["id"] == task["block"]), None)
                    if not cwd:
                        raise ValueError("Pane directory unavailable. Refresh and try again.")
                    review.diff_view(cwd, sid)
                elif key == "p":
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

    def refresh_prs(self, force=False, open_only=False):
        # Keep network requests out of the navigation loop, including on Esc.
        if self.loading_prs is None:
            cmd = [sys.executable, "-B", str(att.HERE), "--rows"]
            if force:
                cmd.append("--refresh")
            if open_only:
                cmd.append("--open-only")
            self.loading_prs = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def loop(self, pool):
        try:
            self.run(pool)
        finally:
            if self.loading_prs is not None:
                self.loading_prs.terminate()
                self.loading_prs.wait()

    def run(self, pool):
        self.update()
        discovery = None if self.picker else pool.submit(discover)
        snapshot = None
        initial = self.picker
        next_checks = time.monotonic() + 180
        if not self.picker:
            self.refresh_prs()
        while True:
            if not self.picker and time.monotonic() >= next_checks:
                self.refresh_prs(open_only=True)
                next_checks = time.monotonic() + 180
            if discovery and discovery.done():
                self.discovered = discovery.result()
                discovery = None
                self.notice = ""
                self.update()
            if snapshot and snapshot.done():
                try:
                    self.all_tasks = snapshot.result()
                    self.filter_tasks()
                    if self.notice == "Loading sessions…":
                        self.notice = ""
                except att.ERRORS as exc:
                    self.notice = str(exc)
                snapshot = None
            if self.loading_prs is not None and self.loading_prs.poll() is not None:
                if self.loading_prs.returncode:
                    self.notice = "PR refresh failed"
                self.loading_prs = None
                self.refresh = 0
            if not snapshot and time.monotonic() >= self.refresh:
                snapshot = pool.submit(sessions, self.picker)
                self.refresh = time.monotonic() + 5
            if self.picker:
                self.poll_preview(pool)
            # Paint the first local snapshot before starting the GitHub refresh.
            delay = 250 if snapshot or discovery or self.loading_prs else 1200
            self.screen.timeout(16 if initial else 80 if self.pending else delay)
            self.draw()
            if initial and snapshot is None:
                self.screen.refresh()
                self.refresh_prs()
                initial = False
            try:
                key = self.screen.get_wch()
            except curses.error:
                continue
            self.notice = ""
            ids = self.ids[self.panel]
            current = self.selected[self.panel]
            if self.panel and key == "\x14":
                self.grouped = not self.grouped
                self.filter_tasks()
                continue
            if self.panel and key == "\x07" and current:
                curses.endwin()
                try:
                    assign_group(self.tasks[ids.index(current)], self.all_tasks)
                    self.filter_tasks()
                except (*att.ERRORS, KeyboardInterrupt) as exc:
                    self.notice = str(exc)
                finally:
                    self.screen.refresh()
                    self.refresh = 0
                continue
            if self.picker:
                if key == "\x1b":
                    return
                if key == "\x1f":
                    self.preview = not self.preview
                    continue
                if self.edit_query(key):
                    continue
                if key in ("\n", "\r", curses.KEY_ENTER) and not current:
                    continue
                key = {"\x06": "f", "\x04": "d", "\x10": "p", "\x12": "r", "\x0e": curses.KEY_DOWN}.get(key, key)
                if key not in ("p", "d", "f", "r", "\n", "\r", curses.KEY_ENTER, curses.KEY_UP, curses.KEY_DOWN):
                    continue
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
                discovery = None if self.picker else pool.submit(discover)
                self.refresh_prs(force=True)
                self.refresh = 0
            elif key in ("g", "/", "a", "c", "f", "p", "\n", "\r", curses.KEY_ENTER) or key == "d" and self.panel:
                try:
                    if key == "f" and self.panel:
                        if not current:
                            continue
                        self.compose(self.tasks[ids.index(current)], pool)
                        continue
                    curses.endwin()
                    self.action(key)
                    if self.picker and key not in ("p", "d"):
                        return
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
    if "--workspaces" in sys.argv:
        curses.wrapper(lambda screen: Home(screen, True).workspaces())
        sys.exit(0)
    with ThreadPoolExecutor(max_workers=2) as pool:
        curses.wrapper(lambda screen: Home(screen, "--attention" in sys.argv).loop(pool))
