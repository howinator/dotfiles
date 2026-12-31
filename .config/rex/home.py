"""Rex launcher tab. Keep repository paths and preferences local to this machine."""
import curses
import fcntl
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
import rex_usage as usage
import projects
import review
import agents
import delivery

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


def read_tags(path):
    try:
        return path.read_text().splitlines()
    except FileNotFoundError:
        return []


def session_tags(sid):
    # session-index.lua reads just the first line for sidebar order and badges.
    return read_tags(STATE.parent / sid / "group")


def hidden_tags():
    return read_tags(STATE.parent / "hidden-tags")


def tag_names(tasks):
    names = ["Backburner", *hidden_tags()]
    for parent in tasks:
        names.extend(parent.get("tags", []))
        if parent.get("project"):
            names.extend(projects.labels(parent["project"]))
    return sorted(projects.unique_tags(names), key=str.casefold)


def change_tags(path, change, row=None):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (STATE.parent / "groups.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        names = change(read_tags(path))
        pending = path.with_suffix(".pending")
        pending.write_text("\n".join(names))
        pending.replace(path)
        if row is None:
            return
        sid = row["session_id"]
        row["tags"] = names
        row["group"] = names[0] if names else ""
        # A timeout may happen after the server moved the session. Retry the
        # same desired state, never undo another writer's assignment.
        for _ in range(2):
            try:
                att.run("rex", "do", "-s", sid, str(ROOT / "session-index.lua"), "regroup=" + sid)
                return
            except att.ERRORS:
                pass
        raise ValueError("Tags saved. Sidebar update unconfirmed.")


def visibility_choices(names, hidden):
    keys = {tag.casefold() for tag in hidden}
    return {("Show " if name.casefold() in keys else "Hide ") + name: name for name in names}


def filter_tags(tasks, view="home", menu="visibility"):
    choices = visibility_choices(tag_names(tasks), hidden_tags())
    choice = choose([*choices, "Reset filters"], "Global tag visibility")
    usage.hit(view + "." + menu)
    if not choice:
        return

    def change(current):
        if choice == "Reset filters":
            return []
        name = choices[choice]
        rest = [t for t in current if t.casefold() != name.casefold()]
        return rest if choice.startswith("Show ") else [*rest, name]

    change_tags(STATE.parent / "hidden-tags", change)
    action = "reset_tags" if choice == "Reset filters" else "show_tag" if choice.startswith("Show ") else "hide_tag"
    usage.hit(view + "." + action)


def assign_tags(row, tasks, view="home"):
    sid = row["session_id"]
    if re.fullmatch(r"(?:\d+ · )?🚀", row["label"]):
        raise ValueError("The launcher stays outside tags.")
    task = row.get("task")
    own = task.get("labels", []) if task else row.get("tags", [])
    known = tag_names(tasks)
    choices = {("− " if projects.matches([name], own) else "+ ") + name: name for name in known}
    choice = choose([*choices, "× Clear tags"], "Tags · " + row["label"], True,
                    "Enter add/remove   Ctrl+Y add typed tags (comma separated)")
    usage.hit(view + ".tags")
    if not choice:
        return

    def change(current):
        if choice == "× Clear tags":
            return []
        if choice in choices and choice.startswith("− "):
            return [t for t in current if t.casefold() != choices[choice].casefold()]
        names = projects.parse_tags(choices.get(choice, choice), [*known, *current])
        return projects.unique_tags(current + names)

    if task:
        with projects.edit() as data:
            project = projects.lookup(data, sid)
            if not project:
                raise ValueError("Project no longer exists")
            current = projects.task_by_id(project, task["id"])
            current["labels"] = change(current.get("labels", []))
            task["labels"] = current["labels"]
    else:
        change_tags(att.session_dir(sid) / "group", change, row)
    action = ("clear_tags" if choice == "× Clear tags" else "create_tag" if choice not in choices else
              "remove_tag" if choice.startswith("− ") else "add_tag")
    usage.hit(view + "." + action)


def sync_tabs(project, panes):
    # Keep references (branch, dependencies, CLI) independent of display titles.
    sid = project["sid"]
    pending = {}
    for task in project["tasks"]:
        window = task.get("window")
        main = projects.main_pane(task, panes)
        if main and main.get("title"):
            title = clip(main["title"], 48)
            if title != task.get("tab", task["name"]):
                pending[window] = (task, title)
    if not pending:
        return
    try:
        view = json.loads(att.run("rex", "session", "inspect", sid, "--json"))
        for tab in view["windows"]:
            wid = tab["window_id"]
            if wid not in pending:
                continue
            task, title = pending[wid]
            label = tab.get("label", "")
            # Keep the session index's thin-space prefix out of task metadata.
            number = re.match(r"^\d+\u2009· ", label)
            index = number[0] if number else ""
            label = label[len(index):]
            old = task.get("tab", task["name"])
            prefix = next((p for p in att.TAB_PREFIXES if label == p + old), None)
            if prefix is None:
                continue  # Keep manual renames.
            with projects.edit() as data:
                current = projects.by_window(data[project["id"]], wid)
                if current and current["id"] == task["id"] and current.get("tab") == task.get("tab"):
                    att.run("rex", "window", "rename", "-s", sid, "--", wid, index + prefix + title)
                    current["tab"] = title
    except att.ERRORS:
        pass  # A window may disappear during refresh.


def task_row(session, task):
    panes = [dict(pane, selected=False) for pane in session.get("panes") or []
             if pane["window"] == task.get("window")]
    if panes:
        selected = projects.main_pane(task, panes) or min(panes, key=lambda v: (v["rank"], v.get("updated_at") or "~"))
        selected["selected"] = True
    state, stamp, pane = att.agent(panes)
    key = projects.cache_id(task)
    snapshot = att.pr_history(key)
    pr, compact, alert = snapshot_label(snapshot)
    return dict(session, panes=panes, window=task.get("window"), state=state, stamp=stamp,
                block=pane.get("id", "-"), pid=pane.get("pid"), repo=task["repo"],
                key=key, task=task, label=session["label"] + " / " + task["name"],
                pr=pr, compact_pr=compact, alert=alert, snapshot=snapshot)


def sessions(picker=False):
    data = json.loads(att.run("rex", "do", str(ROOT / "attention.lua"),
                              "picker=" + str(picker).lower(), "--json"))
    try:
        agents.annotate(data, sync=True)
    except att.ERRORS:
        pass  # Keep navigation available if local writer inspection fails.
    try:
        delivery.expire()
    except att.ERRORS:
        pass
    result = []
    registry = projects.read()
    for session in data:
        label = re.sub(r"[\x00-\x1f]", " ", session["label"].split("  ⟦")[0])
        if not picker and re.fullmatch(r"(?:\d+ · )?🚀", label):
            continue
        # Remember ambiguous tabs before hiding the caller. A surviving
        # sibling must never become the owner just because Home saw it alone.
        project = projects.lookup(registry, session["session_id"])
        panes = session.get("panes") or []
        if project and panes:
            try:
                projects.remember_agents(project, panes)
            except att.ERRORS:
                pass  # A concurrent change will be picked up on refresh.
        visible = session["panes"] = [v for v in panes if v["id"] != att.BLOCK]
        if visible and len(visible) != len(panes) and not any(v.get("selected") for v in visible):
            min(visible, key=lambda v: (v["rank"], v.get("updated_at") or "~"))["selected"] = True
        state, stamp, pane = att.agent(visible)
        cwd = pane.get("cwd")
        session.update(label=label, tags=session_tags(session["session_id"]), state=state, stamp=stamp, block=pane.get("id", "-"),
                       window=pane.get("window"), pid=pane.get("pid"),
                       repo=primary(cwd) if cwd and not picker else None)
        session["group"] = session["tags"][0] if session["tags"] else ""
        if project:
            sync_tabs(project, visible)
            children = [task_row(session, t) for t in project["tasks"] if t.get("window")]
            children = [c for c in children if c["panes"]]
            session.update(project=project, children=children, repo=project["repo"],
                           alert=any(c["alert"] for c in children))
            session["pr"] = session["compact_pr"] = "PR alert" if session["alert"] else ""
        else:
            session["snapshot"] = att.pr_history(session["session_id"])
            session["pr"], session["compact_pr"], session["alert"] = snapshot_label(session["snapshot"])
        result.append(session)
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
        usage.hit("home.clone_picker")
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
        usage.hit("home.add_picker")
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


def snapshot_label(snapshot):
    prs, missing = snapshot["prs"], snapshot["stale"]
    if not prs:
        return ("PR ?", "PR ?", False) if missing else ("", "", False)
    summary = att.pr_summary({p["url"]: p for p in prs}, missing)
    alert = next((p for p in prs if p.get("attention")), None)
    if alert:
        compact = "Changes" if alert.get("review") == "Changes requested" else "CI fail"
    else:
        compact = f"{len(prs)} PRs" if len(prs) > 1 else f"#{prs[0]['number']}"
    return summary, ("~" if missing else "") + compact, bool(alert)


def capture(target):
    sid, block = target
    try:
        output = att.run("rex", "capture", "-s", sid, "-b", block, "--trim", "--unwrap")
        return target, output.splitlines()[-100:] or ["No output yet"]
    except att.ERRORS:
        return target, ["Preview unavailable"]


class Home:
    preview = False
    filtering = False
    show_hidden = False
    grouped = True
    hidden_count = hidden_alerts = 0
    picker = False
    query = ""
    expanded = frozenset()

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
        hidden = {} if self.picker else dict.fromkeys(self.prefs.setdefault("hidden", []))
        visible = [p for p in dict.fromkeys(paths) if p not in hidden]
        if self.show_hidden:
            visible = list(hidden) + visible
        self.repos = [p for p in visible if Path(p).is_dir()]
        self.names = Counter(Path(p).name for p in self.repos)
        self.ids = [self.repos, [s.get("key", s["session_id"]) for s in self.tasks]]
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
                    section = "Tag · " + self.tasks[i]["group"]
            elif item in self.prefs["hidden"]:
                section = "Hidden"
            elif item in self.prefs["pins"]:
                section = "Pinned"
            elif item in self.prefs["recent"]:
                section = "Recent"
            else:
                section = "Discovered"
            if panel and self.tasks[i].get("task") and not self.query and not self.picker and last:
                section = last
            if section != last:
                rows.append((None, section))
                last = section
            rows.append((i, item))
        return rows

    def draw_sessions(self, x, width, top, height, active):
        ids = self.ids[1]
        title = f"Rows   {len(ids)}" if any(t.get("task") for t in self.tasks) else f"Sessions   {len(ids)}"
        if self.hidden_count and not self.query:
            title += f"   {self.hidden_count} hidden"
            if self.hidden_alerts:
                title += f" · Attention {self.hidden_alerts}"
        if self.picker or self.filtering or self.query:
            title += "    › " + (self.query or "Type to filter")
        self.heading(x, width, top, title, active)
        if not ids:
            empty = "Ctrl+V to show hidden tags" if self.hidden_count else "No other sessions"
            self.put(top+2, x+2, "No matches" if self.query else empty, width-2, 2)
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
                snap = task.get("snapshot")
                status = att.aggregate_status(snap["prs"], snap["stale"]) if snap else "unknown"
                self.put(row, end, pr, len(pr), att.PR_COLORS[status], chosen)
            self.put(row, x, "● " + att.STATES[state][0], 14, color, chosen)
            label = task["label"]
            if not self.picker and not self.query:
                if task.get("project"):
                    label = ("▾ " if task["session_id"] in self.expanded else "▸ ") + label
                if task.get("task"):
                    label = "   ↳ " + task["task"]["name"] + projects.label_suffix(task["task"])
            self.put(row, x+14, label, end-x-15, 0, chosen)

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
        counts = Counter(c["repo"] for t in self.tasks if not t.get("task") for c in (t.get("children") or [t]))
        self.heading(x, width, top, f"Repositories   {len(self.repos)}", active)
        if not self.repos:
            hint = "X show hidden" if self.prefs["hidden"] and not self.show_hidden else "a add local   c clone"
            self.put(top+2, x+2, hint, width-2, 2)
        for row, index, key, chosen in self.visible(0, top, height, active):
            if index is None:
                self.put(row, x+2, key.upper(), width-2, 2, bold=True)
                continue
            pin = key in self.prefs["pins"]
            name = Path(key).name
            if self.names[name] > 1:
                name = short(key)
            number = str(counts[key]) if counts[key] else ""
            marker = "× " if key in self.prefs["hidden"] else "★ " if pin else "  "
            line = marker + clip(name, width-6).ljust(width-5) + number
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
        total = self.all_tasks
        need = sum(t["state"] in ("blocked", "error", "done") or t.get("alert", False) for t in total)
        self.put(0, 2, "🚀  Attention" if self.picker else "🚀  Home", 14, 1, bold=True)
        noun = "session" if len(total) == 1 else "sessions"
        self.put(0, 18, f"Needs attention  {need}     {len(total)} {noun}", w-19, 3 if need else 2)
        self.put(1, 1, "─" * (w-2), w-2, 2)
        height = h-6
        divider = None
        if self.picker or (self.panel and self.preview):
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
            detail = selected["label"] + "   " + selected["pr"]
        self.put(h-3, 2, "Refreshing pull requests…" if self.loading_prs else self.notice or detail, w-4, 1)
        if self.panel:
            first, second = self.session_help()
        else:
            action = "restore" if item in self.prefs["hidden"] else "hide"
            toggle = "normal view" if self.show_hidden else "show hidden"
            first = f"x {action}   X {toggle}  * pin  / search  Enter new task  Tab switch  j/k move"
            second = "f fetch   p pull main   g new task   a add   c clone   r refresh   q close"
        self.put(h-2, 2, first, w-4)
        self.put(h-1, 2, second, w-4, 2)

    def target(self):
        if self.selected[1]:
            task = self.tasks[self.ids[1].index(self.selected[1])]
            return task["session_id"], task["block"]

    def filter_tasks(self):
        rows = []
        hidden = hidden_tags()
        self.hidden_count = self.hidden_alerts = 0

        def display(row, tags, hide):
            if hide and not row.get("children"):
                self.hidden_count += 1
                self.hidden_alerts += int(row.get("alert", False) or row["state"] in ("blocked", "error", "done"))
            suffix = "  [" + ", ".join(tags) + "]" if tags else ""
            label = row["label"] + suffix + (" (hidden)" if hide else "")
            return dict(row, label=label, hidden=hide, tags=tags)

        for parent in self.all_tasks:
            tags = parent.get("tags", [])
            hide = projects.matches(tags, hidden)
            item = display(parent, tags, hide)
            children = []
            for child in parent.get("children", []):
                own = child["task"].get("labels", [])
                concealed = hide or projects.matches(own, hidden) or projects.hidden(parent["project"], child["task"])
                child = dict(child, group=parent["group"])
                children.append(display(child, projects.unique_tags(tags + own), concealed))
            if hide and not self.query:
                continue
            if parent.get("project"):
                count = sum(c["hidden"] for c in children)
                detail = f", {count} hidden" if count else ""
                item["label"] += f"  ({len(children)}{detail})"
            rows.append(item)
            if self.picker or self.query or parent["session_id"] in self.expanded:
                rows.extend(child for child in children if self.query or not child["hidden"])
        self.tasks = rows
        if self.query:
            # Preserve fzf's fuzzy matching and the attention order of the results.
            lines = [f"{i}\t{att.STATES[t['state']][0]} {t['label']} {t.get('group', '')} {t['pr']}"
                     for i, t in enumerate(rows)]
            result = subprocess.run(["fzf", "--no-sort", "--nth=2..", "--delimiter=\t",
                                     "--filter", self.query], input="\n".join(lines),
                                    text=True, capture_output=True)
            self.tasks = [rows[int(line.split("\t")[0])] for line in result.stdout.splitlines()]
        if self.grouped:
            self.tasks = sorted(self.tasks, key=lambda t: (t.get("group") == "Backburner", t.get("group", "")))
        self.update()

    # Plain letters remain available for filtering. Home also accepts the
    # original unmodified action keys outside its inline search.
    actions = {"f": "follow up", "d": "diff", "p": "PRs", "r": "refresh"}

    def session_help(self):
        shortcuts = "   ".join(f"^{k.upper()} {name}" for k, name in self.actions.items())
        mode = "status" if self.grouped else "tags"
        extra = "Esc close" if self.picker else "Esc clear" if self.filtering else "Space expand   / filter   Tab repos"
        return ("Enter jump   " + shortcuts,
                f"^G tags   ^V hide/show   ^T by {mode}   ^/ preview   ^U clear   {extra}")

    @property
    def usage_view(self):
        return "dashboard" if getattr(self, "picker", False) else "home"

    def session_key(self, key):
        if key == "\x1f":
            self.preview = not self.preview
            usage.hit(self.usage_view + ".preview")
            return None
        if key == "\x1b":
            if self.filtering or self.query:
                usage.hit("home.clear_filter")
            self.filtering, self.query = False, ""
            self.filter_tasks()
            return None
        if not (self.picker or self.filtering) and key == "/":
            self.filtering = True
            usage.hit("home.filter")
            return None
        for letter in self.actions:
            if key == chr(ord(letter)-96):
                return letter
        if key == "\x0e":
            return curses.KEY_DOWN
        if (self.picker or self.filtering or key == "\x15") and self.edit_query(key):
            return None
        if self.picker and key not in ("\n", "\r", curses.KEY_ENTER, curses.KEY_UP, curses.KEY_DOWN):
            return None
        return key

    def edit_query(self, key):
        if key in ("\x7f", "\b", curses.KEY_BACKSPACE):
            self.query = self.query[:-1]
        elif key == "\x15":
            if self.query:
                usage.hit(self.usage_view + ".clear")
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

    def compose(self, task, pool):
        project_task = task.get("task")
        if project_task and not projects.main_pane(project_task, task["panes"]):
            raise ValueError("Choose the main agent with B in Overview first.")
        targets = review.targets(task)
        sid = task["session_id"]
        index = next((i for i, (block, _, _) in enumerate(targets) if block == task["block"]), 0)
        draft, cursor = "", 0
        presets = list(review.PROMPTS)
        menu, confirm, error = None, False, ""
        pending, lines, due = None, [], 0
        self.screen.timeout(150)
        origin = (usage.source.get() or self.usage_view) + "_follow."
        usage.hit(origin + "open")
        while True:
            block, pid, thread = targets[index]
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
            pane += "   " + next((p["title"] for p in task["panes"] if p.get("thread") == thread and thread), "unverified")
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
                        if project_task:
                            current = projects.lookup(projects.read(), sid)
                            live = current and projects.by_window(current, project_task["window"])
                            if (not live or live["id"] != project_task["id"]
                                    or live.get("main_agent") != project_task.get("main_agent")):
                                raise ValueError("Task or main agent changed. Reopen follow-up.")
                        review.deliver(sid, block, pid, draft, thread, allow_working=True)
                    except att.ERRORS as exc:
                        error, confirm = str(exc), False
                        continue
                    self.notice = "Submitted to " + task["label"]
                    usage.hit(origin + "send")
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
                    usage.hit(origin + {"Fix failing CI": "fix_ci", "Address review comments": "comments",
                                        "Review changes": "review", "Rebase onto main": "rebase",
                                        "Commit, push and open PR": "publish"}.get(presets[menu], ""))
                    draft = " ".join(filter(None, (prompt, draft.strip())))
                    cursor, menu = len(draft), None
                continue
            if key == "\x1b":
                return
            if key == "\t":
                menu = 0
                usage.hit(origin + "presets")
            elif key == "\x0e" and len(targets) > 1:
                index = (index+1) % len(targets)
                usage.hit(origin + "next_pane")
                pending, lines, due = None, [], 0
            elif enter and draft.strip():
                if not lines or lines == ["Preview unavailable"]:
                    error = "Wait for a terminal preview before sending."
                    continue
                draft = draft.strip()
                cursor = min(cursor, len(draft))
                confirm = True
                usage.hit(origin + "confirm")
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
        if self.panel and key not in ("a", "c", "g"):
            return self.session_action(key)
        return self.repo_action(key)

    def session_action(self, key):
        sid = self.selected[1]
        if sid:
            task = self.tasks[self.ids[1].index(sid)]
            sid = task["session_id"]
            cache = task.get("key", sid)
            if task.get("project"):
                if key == "p":
                    return att.open_pr(sid, project=task["project"])
                if key == "d":
                    raise ValueError("Expand with Space and select a task")
                import project_cli
                project_cli.open_board(task["project"]["id"])
                return usage.hit(self.usage_view + ".overview")
            if key == "d":
                panes = json.loads(att.run("rex", "do", "-s", sid, str(ROOT / "attention.lua"),
                                           "sid=" + sid, "--json"))
                cwd = next((p.get("cwd") for p in panes if p["id"] == task["block"]), None)
                if not cwd:
                    raise ValueError("Pane directory unavailable. Refresh and try again.")
                review.diff_view(cwd, cache)
            elif key == "p":
                att.open_pr(cache)
            else:
                att.jump(sid, task["block"], task.get("window"))
                usage.hit(self.usage_view + ".jump")

    def repo_action(self, key):
        repo = self.selected[0]
        if key in ("f", "p"):
            if repo:
                try:
                    result = sync_main(repo, key == "p")
                    usage.hit("home.fetch" if key == "f" else
                              "home.fetch_only" if result.startswith("Fetched only") else "home.pull")
                except subprocess.CalledProcessError:
                    input("Git failed. Press Enter to return.")
                    result = "Git failed"
                self.notice = result + " · " + short(repo)
            return
        if key in ("a", "c"):
            repo = add_repo(key == "c")
            if repo:
                self.panel = 0
                if repo in self.prefs["hidden"]:
                    self.prefs["hidden"].remove(repo)
                self.remember(repo)
                self.notice = "Added " + short(repo) + "   Enter to launch"
                usage.hit("home.clone" if key == "c" else "home.add")
            return
        if key in ("g", "/"):
            picked = choose([short(p) for p in self.repos], "Select repository")
            usage.hit("home.search" if key == "/" else "home.start_picker")
            if not picked:
                return
            repo = str(Path(picked).expanduser())
            self.panel = 0
            self.selected[0] = repo
            if key == "/":
                return usage.hit("home.select")
        if repo:
            launch(repo)
            usage.hit("home.start" if key == "g" else "home.launch")
            self.remember(repo)

    def toggle_hidden(self, repo):
        hidden = self.prefs["hidden"]
        if repo in hidden:
            hidden.remove(repo)
            if repo not in self.discovered and repo not in self.prefs["pins"] and repo not in self.prefs["recent"]:
                self.prefs["recent"].append(repo)
        else:
            hidden.insert(0, repo)
            if not self.show_hidden and len(self.repos) > 1:
                index = self.repos.index(repo)
                repo = self.repos[index+1] if index+1 < len(self.repos) else self.repos[index-1]
        self.save(repo)

    def remember(self, repo):
        self.prefs["recent"] = [repo] + [x for x in self.prefs["recent"] if x != repo]
        self.save(repo)

    refresh_event = None

    def finish_refresh(self):
        if not self.loading_prs.returncode and self.refresh_event:
            usage.hit(self.refresh_event)
        self.refresh_event = None
        self.loading_prs = None

    def refresh_prs(self, force=False, open_only=False, session=None):
        # Keep network requests out of the navigation loop, including on Esc.
        if self.loading_prs is None:
            # Home and Overview can outlive a preview. Resolve the installed
            # writer on each poll so an old checkout cannot downgrade snapshots.
            writer = Path.home() / ".config/rex/attention.py"
            cmd = [sys.executable, "-B", str(writer if writer.is_file() else att.HERE), "--rows"]
            if session:
                cmd.extend(["--project-session", session])
            if force:
                cmd.append("--refresh")
            if open_only:
                cmd.append("--open-only")
            self.loading_prs = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return True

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
        if self.picker:
            usage.hit("leader.dashboard")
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
                self.finish_refresh()
                self.refresh = 0
            if not snapshot and time.monotonic() >= self.refresh:
                snapshot = pool.submit(sessions, self.picker)
                self.refresh = time.monotonic() + 5
            if self.panel and (self.preview or self.pending):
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
                usage.hit(self.usage_view + ".group")
                self.grouped = not self.grouped
                self.filter_tasks()
                continue
            visibility = key == "\x16" or (key == "H" and not self.picker and not self.filtering)
            if self.panel and (visibility or (key == "\x07" and current)):
                curses.endwin()
                try:
                    if visibility:
                        filter_tags(self.all_tasks, self.usage_view, "visibility_alt" if key == "H" else "visibility")
                    else:
                        row = self.tasks[ids.index(current)]
                        parent = next(t for t in self.all_tasks if t["session_id"] == row["session_id"])
                        assign_tags(row if row.get("task") else parent, self.all_tasks, self.usage_view)
                except (*att.ERRORS, KeyboardInterrupt) as exc:
                    self.notice = str(exc)
                finally:
                    self.filter_tasks()
                    self.screen.refresh()
                    self.refresh = 0
                continue
            origin = self.usage_view
            next_row = key == "\x0e"
            if self.panel:
                if key == "\x1b" and self.picker:
                    usage.hit("dashboard.close")
                    return
                if not self.picker and key in ("\x04", "\x06", "\x10", "\x12"):
                    origin = "home_ctrl"
                key = self.session_key(key)
                if key is None:
                    continue
                if key in ("\n", "\r", curses.KEY_ENTER) and not current:
                    continue
            if key == " " and self.panel and current:
                task = self.tasks[ids.index(current)]
                if task.get("project") or task.get("task"):
                    sid = task["session_id"]
                    self.expanded = self.expanded ^ {sid}
                    usage.hit("home.expand" if sid in self.expanded else "home.collapse")
                    self.selected[1] = sid
                    self.filter_tasks()
                continue
            if key == "q":
                return usage.hit("home.quit")
            if key in ("\t", "h", "l", curses.KEY_LEFT, curses.KEY_RIGHT):
                previous = self.panel
                self.panel = (1-self.panel if key == "\t" else int(key in ("l", curses.KEY_RIGHT)))
                if self.panel != previous:
                    usage.hit("home.sessions" if self.panel else "home.repos")
            elif ids and key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                step = 1 if key in ("j", curses.KEY_DOWN) else -1
                self.selected[self.panel] = ids[(ids.index(current)+step) % len(ids)]
                if len(ids) > 1:
                    usage.hit(origin + (".next_row" if next_row else ".move"))
            elif key == "X" and not self.panel:
                self.show_hidden = not self.show_hidden
                usage.hit("home.hidden")
                self.update()
                if self.show_hidden and self.repos and self.repos[0] in self.prefs["hidden"]:
                    self.selected[0] = self.repos[0]
            elif key == "x" and current and not self.panel:
                self.toggle_hidden(current)
                usage.hit("home.hide" if current in self.prefs["hidden"] else "home.restore")
            elif key == "*" and current and not self.panel:
                pins = self.prefs["pins"]
                if current in pins:
                    pins.remove(current)
                else:
                    pins.insert(0, current)
                self.save(current)
                usage.hit("home.pin" if current in pins else "home.unpin")
            elif key == "r":
                # Attach only to a newly started manual refresh.
                primary.cache_clear()
                discovery = None if self.picker else pool.submit(discover)
                if self.refresh_prs(force=True):
                    self.refresh_event = "home.refresh" if origin == "home" else self.usage_view + ".refresh_checks"
                self.refresh = 0
            elif key in ("g", "/", "a", "c", "f", "p", "\n", "\r", curses.KEY_ENTER) or key == "d" and self.panel:
                try:
                    if key == "f" and self.panel:
                        if not current:
                            continue
                        with usage.route(origin):
                            self.compose(self.tasks[ids.index(current)], pool)
                        continue
                    curses.endwin()
                    with usage.route(origin):
                        self.action(key)
                    if self.picker and key not in ("p", "d"):
                        return
                except (*att.ERRORS, RuntimeError, KeyboardInterrupt, EOFError) as exc:
                    self.notice = str(exc)
                finally:
                    self.screen.refresh()
                    self.refresh = 0


if __name__ == "__main__":
    usage.active = True
    # Wait until this tab exists in the app before requesting it by ID.
    if "--focus" in sys.argv:
        try:
            here = json.loads(att.run("rex", "whoami", "--json"))
            att.jump(here["session_id"], window=here["window_id"])
        except (*att.ERRORS, RuntimeError):
            pass  # Home remains usable when client remote control is unavailable.
    os.environ.setdefault("ESCDELAY", "30")
    with ThreadPoolExecutor(max_workers=2) as pool:
        curses.wrapper(lambda screen: Home(screen, "--attention" in sys.argv).loop(pool))
