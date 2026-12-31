"""Task board for one Rex project. Reuse Home's rendering and verified composer."""
import curses
import secrets
import textwrap
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

import agents
import attention as att
import rex_usage as usage
import home
import project_cli as cli
import project_lead
import project_reviews as reviews
import projects as db
import review
import reviewer_chat


def rows(p):
    sid = p["sid"]
    panes = project_lead.snapshot(sid)
    session = dict(session_id=sid, panes=panes, label=p["name"])
    try:
        agents.annotate([session])
        db.remember_agents(p, panes)
        home.sync_tabs(p, panes)
    except att.ERRORS:
        pass
    try:
        session["primary"] = att.github_repo(p["repo"])
    except att.ERRORS:
        session["primary"] = None
    return [home.task_row(session, t) for t in p["tasks"]]


def reviewer_label(job):
    return "Codex after review" if job["state"] in reviews.ACTIVE else "Open reviewer in Codex"


def pr_color(pr, stale=False):
    return att.PR_COLORS[att.pr_status(pr, stale)]


def pr_parts(p, row):
    snapshot = row["snapshot"]
    if not snapshot["prs"]:
        return [(row["compact_pr"] or "—", 2)]
    primary = row.get("primary")
    local = (primary or Path(p["repo"]).name).lower()
    parts = [("~", 2)] if snapshot["stale"] else []
    for i, pr in enumerate(snapshot["prs"]):
        if i:
            parts.append((", ", 2))
        parts.append((f"#{pr['number']}", pr_color(pr, snapshot["stale"])))
        repo = "/".join(pr["url"].split("/")[3:5])
        if (repo if primary else repo.split("/")[-1]).lower() != local:
            parts.append((f" ({repo})", 2))
    return parts


def scroll_cell(ui, y, x, width, parts, chosen, offset):
    # Keep short cells pinned. Stop each longer cell at its own last character.
    size = sum(review.cells(text) for text, _ in parts)
    limit = max(0, size-width)
    skip = min(limit, offset) if chosen else 0
    clipped = size-skip > width
    remaining = width-int(clipped)
    for text, color in parts:
        if remaining <= 0:
            break
        start = 0
        while skip > 0 and start < len(text):
            skip -= review.cells(text[start])
            start += 1
        end, used = start, 0
        while end < len(text) and used + review.cells(text[end]) <= remaining:
            used += review.cells(text[end])
            end += 1
        if used:
            ui.put(y, x, text[start:end], used, color, chosen)
            x += used
            remaining -= used
    if clipped:
        ui.put(y, x+remaining, "…", 1, 2, chosen)
    return limit


def visible_rows(p, items):
    visible, hidden = [], []
    global_tags = home.hidden_tags()
    hide_project = db.matches(home.session_tags(p["sid"]), global_tags)
    for row in items:
        task = row["task"]
        hide = hide_project or db.hidden(p, task) or db.matches(task.get("labels", []), global_tags)
        (hidden if hide else visible).append(row)
    alerts = sum(row["alert"] or row["state"] in ("blocked", "error", "done")
                 for row in hidden)
    summary = f" · {len(hidden)} hidden" if hidden else ""
    if alerts:
        summary += f" · Attention {alerts}"
    return sorted(visible, key=inactive), summary


def filter_labels(p):
    choices = home.visibility_choices(db.labels(p), p.get("hidden_labels", []))
    options = [*choices, "Reset filters"] if choices else []
    if home.hidden_tags():
        options.insert(0, "Global filters…")
    choice = home.choose(options, "Project tag visibility")
    usage.hit("overview.visibility")
    if choice == "Global filters…":
        return home.filter_tags([dict(project=p, tags=home.session_tags(p["sid"]))], "overview", "global_filters")
    if not choice:
        return
    with db.edit() as data:
        project = data[p["id"]]
        current = {name.casefold(): name for name in project.get("hidden_labels", [])}
        if choice == "Reset filters":
            current.clear()
        elif choice.startswith("Show "):
            current.pop(choices[choice].casefold(), None)
        else:
            name = choices[choice]
            current[name.casefold()] = name
        project["hidden_labels"] = sorted(current.values(), key=str.casefold)
        result = "reset_tags" if choice == "Reset filters" else "show_tag" if choice.startswith("Show ") else "hide_tag"
    usage.hit("overview." + result)


def inactive(row):
    task = row["task"]
    return bool(task.get("finished") or (task.get("root") and not row["panes"]))


def phase(p, row):
    t = row["task"]
    if t.get("claimed_by"):
        return db.claim_label(p, t)
    if t.get("finished"):
        return t["finished"]
    if row["panes"]:
        if "main_agent" in t and not db.main_pane(t, row["panes"]):
            return "B · Set main agent"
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
    usage.hit("overview.bring_menu")
    if selected:
        s, v = options[selected]
        cli.transfer(pid, s["session_id"], v["window"], None, v.get("title"))
        usage.hit("overview.bring")


def actions(p, row):
    """Group available shortcuts by purpose, keeping their original keys."""
    selected, planning = {}, {"a": "Plan a task for later"}
    project = {"P": "Project pull requests", "v": "Project details", "+": "Add existing session"}
    if db.labels(p) or home.hidden_tags():
        project["H"] = "Hide or show tasks by tag"
    project["L"] = "Choose, create or remove a project lead"
    if any(not t.get("root") and not t.get("claimed_by") and not t.get("finished") for t in p["tasks"]):
        planning["A"] = "Launch plans by name"
    if row:
        t = row["task"]
        selected["t"] = "Edit task tags"
        if row["pr"] and row["pr"] != "PR ?":
            selected["p"] = "Task pull requests"
        if not t.get("finished"):
            if t.get("claimed_by"):
                selected["C"] = "Release claim"
                selected["F"] = "Complete claimed plan"
            elif row["panes"]:
                selected["Enter"] = "Open task"
                if any(pane.get("codex") for pane in row["panes"]):
                    selected["f"] = "Follow-up"
                if "f" in selected or t.get("main_agent"):
                    selected["B"] = "Resume or change main agent"
                if t.get("ready") or not any(t["id"] in other["after"] and not other.get("finished")
                                             for other in p["tasks"]):
                    selected["D"] = "Move to own session"
                # Older CLIs only support destructive cleanup of managed worktrees.
                if (callable(getattr(cli, "confirm_close", None)) or
                        (Path.home() / ".worktrees").resolve() in Path(t["root"]).resolve().parents):
                    selected["x"] = "Review task closure"
            elif not db.blockers(p, t):
                selected["Enter"] = "Restart task" if t.get("root") else "Start task"
            if t.get("root"):
                selected["d"] = "View changes"
                if not t.get("ready"):
                    selected["R"] = "Mark ready for dependent tasks"
            elif not t.get("claimed_by"):
                if not t["lead"] and not db.blockers(p, t):
                    selected["C"] = "Claim for existing task"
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


def recent_activity(p):
    """Collapse adjacent launch steps for display only, newest first."""
    names = {t["name"]: t.get("tab") or t["name"] for t in p["tasks"]}
    launched = None
    for event in reversed(p["events"]):
        message = event["message"]
        if launched and message in ("Created worktree " + launched, "Planned " + launched):
            continue
        launched = message.removeprefix("Launched ") if message.startswith("Launched ") else None
        task, _, update = message.partition(" · ")
        if task in names and update:
            yield event["at"], names[task], update
            continue
        prefix, _, last = message.rpartition(" ")
        if last in names and prefix in ("Launched", "Created worktree", "Planned", "Finished",
                                         "Revised", "Cancelled", "Brought in", "Detached"):
            message = prefix + " " + names[last]
        elif prefix in names and last == "ready":
            message = names[prefix] + " · Ready"
        yield event["at"], message, ""


def pr_activity(prs):
    # Derive events from GitHub times. Refreshing the board never writes events.
    for pr in prs:
        for field, verb in (("createdAt", "Opened"), ("mergedAt", "Merged"), ("closedAt", "Closed")):
            if not pr.get(field) or (field == "closedAt" and pr["state"] == "MERGED"):
                continue
            try:
                stamp = datetime.fromisoformat(pr[field].replace("Z", "+00:00")).timestamp()
            except ValueError:
                continue
            yield stamp, f"{verb} #{pr['number']} · {pr['title']}", ", ".join(pr["owners"])


class Board(home.Home):
    pr_snapshot = {"prs": [], "stale": False}

    def confirm_merge(self, pr, lead, head, base):
        h, w = self.screen.getmaxyx()
        width = min(68, w-2)
        if width < 30:
            raise ValueError("Widen Overview to confirm.")
        repo = "/".join(pr["url"].split("/")[3:5])
        policy = "Authorize the lead’s fork to squash-merge if there are no blockers and tests and checks pass."
        inner = width-4
        body = []
        for line, color in [(f"{repo}#{pr['number']}", 1),
                            (f"{head[:12]} → {base}", 2), (f"Lead   {lead}", 0)]:
            body.extend((part, color) for part in home.wrap_lines(line, inner)[0])
        prompt = textwrap.wrap(policy, inner)
        spare = h - len(body) - len(prompt) - 4
        if spare < 0:
            raise ValueError("Enlarge Overview to confirm.")
        if spare and pr.get("title"):
            body.insert(0, (pr["title"], 0))
            spare -= 1
        if spare:
            body.append(("", 0))
        body.extend((line, 0) for line in prompt)
        if spare >= 2:
            body.insert(0, ("", 0))
        height = len(body)+4
        x, y = (w-width)//2, (h-height)//2
        self.screen.erase()
        self.frame(x, y, width, height, "Review & merge", 3)
        for i, (line, color) in enumerate(body, 1):
            self.put(y+i, x+2, line, inner, color, bold=line == pr.get("title"))
        confirm = "y Send request" if inner >= 30 else "y Send"
        self.put(y+height-2, x+2, confirm, len(confirm), 3, bold=True)
        self.put(y+height-2, x+width-16, "n / Esc Cancel", 14, 2)
        self.screen.refresh()
        usage.hit(usage.source.get() + ".confirm")
        self.screen.timeout(-1)
        try:
            return self.screen.get_wch() in ("y", "Y")
        finally:
            self.screen.timeout(900)

    jobs = {}

    def draw_prs(self, prs, history, index):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = min(130, w-4)
        x = (w-width)//2
        keys = {}
        if prs:
            keys = {"j/k": "Move", "Enter": "Open", "t": "Task tab"}
            job = self.jobs.get(prs[index]["url"].lower())
            if job:
                keys.update(i="Report", c=reviewer_label(job))
                if job["state"] in ("Starting", "Reviewing"):
                    keys["X"] = "Cancel review"
            if prs[index]["state"] == "OPEN":
                keys.update(v="Request review", M="Review & merge" if width >= 44 else "Merge…")
        keys.update(Tab="Active" if history else "History", r="Refresh", Esc="Back")
        bottom = self.shortcuts(h, width, keys, x)
        label = "History" if history else "Active"
        position = f"{index+1}/{len(prs)}" if prs else ""
        self.put(0, x, "Project PRs  ·  " + label, width-len(position)-1, 1, bold=True)
        self.put(0, x+width-len(position), position, len(position), 2)
        if prs and job:
            stale = "Stale · " if self.pr_snapshot.get("stale") else ""
            self.put(1, x, stale + reviews.describe(job), width, 1)
        elif self.pr_snapshot["stale"]:
            self.put(1, x, "Stale results · r to refresh", width, 2)
        elif self.loading_prs:
            self.put(1, x, "Refreshing checks…", width, 2)
        if not prs:
            empty = "No merged or closed PRs" if history else "No active PRs"
            self.put(3, x, empty, width, 2)
            self.screen.refresh()
            return

        # Keep the title and task aligned. Stack checks below them in narrow panes.
        wide = width >= 72
        height = 2 if wide else 3
        start = 3 if wide else 2
        count = max(1, (bottom-start)//height)
        first = max(0, min(index-count//2, len(prs)-count))
        number = max(8, max(len(str(pr["number"])) for pr in prs)+3)
        status = min(26, width//4) if wide else 0
        if wide:
            self.put(2, x+2, "PR", number, 2, bold=True)
            self.put(2, x+number+2, "TITLE / TASK", width-number-status-2, 2, bold=True)
            self.put(2, x+width-status, "CHECKS / REVIEW", status, 2, bold=True)
        for i, pr in enumerate(prs[first:first+count], first):
            y = start+(i-first)*height
            chosen = i == index
            state = att.pr_state(pr)
            color = pr_color(pr)
            repo = "/".join(pr["url"].split("/")[3:5])
            owners = ", ".join(pr["owners"])
            review_job = self.jobs.get(pr["url"].lower())
            if review_job:
                owners = review_job["state"] + " · " + owners
            marker = "▸ " if chosen else "  "
            if wide:
                left = number+2
                middle = width-left-status
                self.put(y, x, marker + f"#{pr['number']}", left, color, chosen)
                self.put(y+1, x, "  " + state, left, color, chosen)
                self.put(y, x+left, pr["title"], middle-1, 0, chosen, bold=True)
                self.put(y+1, x+left, owners + "  ·  " + repo, middle-1, 2, chosen)
                ci = pr.get("ci") or ("—" if history else "Checks unavailable")
                self.put(y, x+width-status-1, " " + ci, status+1, 0, chosen)
                review = pr.get("review") or pr.get("headRefName") or "—"
                if pr["stale"]:
                    review = "Stale · " + review
                self.put(y+1, x+width-status-1, " " + review, status+1, 2, chosen)
            else:
                self.put(y, x, marker + pr["title"], width, 0, chosen, bold=True)
                meta = f"  #{pr['number']}  {state}  {owners}  ·  {repo}"
                self.put(y+1, x, meta, width, color, chosen)
                info = att.checks_label(pr) or pr.get("headRefName") or repo
                if pr["stale"]:
                    info = "Stale · " + info
                self.put(y+2, x, "  " + info, width, 2, chosen)
        self.screen.refresh()

    def shortcuts(self, h, width, actions, left=2):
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
                self.put(y, left+x, key, len(key), 1, bold=True)
                self.put(y, left+1+x+len(key), label, width-x-len(key)-1)
        color = 5 if self.notice and self.notice.startswith("✓ ") else 3 if self.notice else 2
        self.put(top-1, left, self.notice or "─" * width, width, color)
        return top-1

    def draw_panel(self, p, groups, mode, offset):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = max(12, min(96, w-4))
        x = max(2, (w-width)//2)
        lines = []
        if mode == "i":
            title = "Review report"
            job = p["reviews"][self.report_id]
            keys = {"c": reviewer_label(job), "j/k": "Scroll", "Esc": "Back to PRs"}
            for line in reviews.report(job).splitlines():
                lines.extend(("", part) for part in home.wrap_lines(line, width)[0])
        elif mode == "v":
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

    horizontal = 0
    scroll_limit = 0

    def task_list(self, p, items, index, width, count, x, focused=True):
        first = max(0, min(index - count//2, len(items)-count))
        visible = items[first:first+count]
        prs = [pr_parts(p, row) for row in visible]
        longest = max((sum(review.cells(t) for t, _ in parts) for parts in prs), default=0)
        state = min(22, max(10, width//4))
        # Reserve the pointer, a gap and at least five cells for the task.
        pr = min(max(5, longest), width//3, width-state-9)
        name = width - state - pr
        self.put(3, x+3, "TASK", name-3, 2, bold=True)
        self.put(3, x+name, "STATUS", state, 2, bold=True)
        self.put(3, x+width-pr, "PRS", pr, 2, bold=True)
        self.scroll_limit = 0
        offset = self.horizontal
        if not items:
            self.put(4, x, "H to show hidden tasks" if p["tasks"] else "Press n to start your first task", width, 1)
        for i, row in enumerate(visible, first):
            t = row["task"]
            y, chosen = 4+i-first, focused and i == index
            if chosen:
                self.put(y, x, "▸", width, 1, True)
            needs_input = row["state"] == "blocked" and not t.get("finished")
            lead = t["lead"] and not t.get("finished")
            label = ("◆ " if needs_input else "") + ("Lead · " if lead else "") + (t.get("tab") or t["name"])
            label += db.label_suffix(t)
            dim = inactive(row)
            label_color = 3 if needs_input else 6 if lead else 0
            status = phase(p, row)
            color = {"blocked": 3, "error": 4, "done": 5, "working": 1}.get(row["state"], 2)
            if status.startswith("Wait for "):
                status, color = "Waiting", 2
            elif status == "Planned":
                color = 3
            cells = [(x+3, name-4, [(label, 2 if dim else label_color)]),
                     (x+name, state-1, [(("○ " if dim else "● ") + status, 2 if dim else color)]),
                     (x+width-pr, pr, prs[i-first])]
            for left, span, parts in cells:
                limit = scroll_cell(self, y, left, span, parts, chosen, offset)
                if chosen:
                    self.scroll_limit = max(self.scroll_limit, limit)
        self.horizontal = min(offset, self.scroll_limit)
        if self.scroll_limit:
            self.put(2, x+width-6, " ← → ", 5, 1, bold=True)

    def frame(self, x, y, width, height, title, color=1):
        self.put(y, x, "╭" + "─" * (width-2) + "╮", width, 2)
        self.put(y, x+2, " " + title + " ", width-4, color, bold=True)
        for line in range(y+1, y+height-1):
            self.put(line, x, "│", 1, 2)
            self.put(line, x+width-1, "│", 1, 2)
        self.put(y+height-1, x, "╰" + "─" * (width-2) + "╯", width, 2)

    def selection(self, p, row, x, y, width, available):
        t = row["task"]
        fields = [("Branch", f"{t['base']} → {t['branch']}", 6),
                  ("Repo", Path(t["repo"]).name, 0), ("PR", row["pr"], 4 if row["alert"] else 6),
                  ("Task key", t["name"], 2)]
        status = phase(p, row)
        if status.startswith("Wait for ") or t.get("ready"):
            fields.insert(0, ("Status", status, 3 if row["state"] == "blocked" else 0))
        if unread(p, t):
            fields.insert(0, ("Decision", "Unread · v Project details", 2))
        lines = [("", t.get("tab") or t["name"], 1)]
        if t.get("claimed_by"):
            lines.append(("Owner", db.find(p, t["claimed_by"])["name"], 6))
        for label, value in [("Prompt", t["prompt"]), ("Update", t.get("status"))]:
            if value:
                parts = textwrap.wrap(value, width-14, max_lines=3, placeholder="…")
                lines.extend((label if i == 0 else "", part, 0) for i, part in enumerate(parts))
        lines.extend(field for field in fields if field[1])
        if len(lines) > available-2:
            lines = [lines[0]] + [line for line in lines[1:] if line[0]]
        height = min(available, len(lines)+2)
        self.frame(x, y, width, height, "Selected task")
        for i, (label, value, color) in enumerate(lines[:height-2]):
            if label:
                self.put(y+i+1, x+2, label, 9, 2)
            inset = 12 if i else 2
            self.put(y+i+1, x+inset, value, width-inset-2, color, bold=not i)
        return y+height

    def pr_preview(self, prs, x, y, width, available, limit, index=None):
        if not prs and index is not None:
            self.frame(x, y, width, 3, "No open PRs · Tab tasks")
            return y+3
        if not prs or available < 3:
            return y
        # Reserve three lines for task details or activity when they fit.
        if available >= limit+5:
            available -= 3
        count = min(limit, available-2)
        # Use the existing newest-first snapshot. Keep owners visible even
        # when a long PR title has to be clipped.
        stacked = available >= 2*count+2 and width < 80
        height = count*(2 if stacked else 1)+2
        extra = f" · … {len(prs)-count} more" if len(prs) > count else ""
        stale = " · stale" if self.pr_snapshot["stale"] else ""
        first = 0
        if index is not None:
            first = max(0, min(index-count//2, len(prs)-count))
            extra = f" · {index+1}/{len(prs)}"
        else:
            extra += " · Tab select"
        self.frame(x, y, width, height, f"Open PRs{stale}{extra}", 2 if stale else 1)
        inner = width-4
        for i, pr in enumerate(prs[first:first+count]):
            chosen = first+i == index
            row = y+1+i*(2 if stacked else 1)
            owners = ", ".join(pr["owners"])
            if job := self.jobs.get(pr.get("url", "").lower()):
                owners = job["state"] + " · " + owners
            icon = att.pr_icon(pr)
            title = (icon + " " if icon else "") + f"#{pr['number']}  " + pr["title"]
            if chosen:
                self.put(row, x+1, "▸", 1, 1, True)
            color = pr_color(pr)
            if stacked:
                self.put(row, x+2, title, inner, color, chosen, bold=True)
                self.put(row+1, x+4, owners, inner-2, 6, chosen)
            else:
                owner_width = inner*2//5
                self.put(row, x+2, title, inner-owner_width-2, color, chosen)
                self.put(row, x+2+inner-owner_width, owners, owner_width, 6, chosen)
        return y+height

    def activity(self, p, x, y, width, available):
        lines = []
        decision = (db.ROOT / p["id"] / "decisions.md").read_text().strip()
        if decision:
            decision = decision.splitlines()[-1].removeprefix("- ")
            lines.append(("", "Latest decision", 6))
            lines.append(("", decision, 0))
            lines.append(("", "", 0))
        events = [*recent_activity(p), *pr_activity(self.pr_snapshot["prs"])]
        for at, message, update in sorted(events, key=lambda event: event[0], reverse=True):
            if len(lines) >= available-2:
                break
            if decision and message == "Decision · " + decision:
                continue
            lines.append((att.elapsed_time(at), message, 6 if update else 0))
            if update:
                parts = textwrap.wrap(update, width-11, max_lines=3, placeholder="…")
                lines.extend(("", part, 0) for part in parts)
        if not lines:
            return
        height = min(available, len(lines)+2)
        self.frame(x, y, width, height, "Project activity", 6)
        for i, (stamp, message, color) in enumerate(lines[:height-2], 1):
            self.put(y+i, x+2, stamp, 6, 2)
            self.put(y+i, x+9, message, width-11, color, bold=color != 0)

    hidden_summary = ""

    def open_prs(self):
        return [pr for pr in self.pr_snapshot["prs"] if pr["state"] == "OPEN"]

    def paint(self, p, items, index, groups, pr_index=None):
        self.screen.erase()
        h, w = self.screen.getmaxyx()
        width = min(w-4, 174)
        x = (w-width)//2
        selected = groups["Selected task"]
        footer = {"Enter": selected["Enter"]} if "Enter" in selected else {}
        footer["n"] = "New task"
        if "f" in selected:
            footer["f"] = "Follow-up"
        if "B" in selected:
            footer["B"] = "Main agent"
        if "C" in selected:
            footer["C"] = selected["C"]
        active = self.open_prs()
        if pr_index is None:
            if "t" in selected:
                footer["t"] = "Tags"
            if "H" in groups["Project"]:
                footer["H"] = "Hide/show"
            if active:
                footer["Tab"] = "Open PRs"
            footer.update({"P": f"PRs ({len(active)} open)", "v": "Project details", "?": "More", "Esc": "Back"})
        else:
            footer = {"Tab": "Tasks", "j/k": "Move", "Enter": "Open", "t": "Task tab", "v": "Request review",
                      "M": "Review & merge", "P": "All PRs", "r": "Refresh"}
            if active and (job := self.jobs.get(active[pr_index]["url"].lower())):
                footer = {"i": "Report", "c": reviewer_label(job), **footer}
                if job["state"] in ("Starting", "Reviewing"):
                    footer["X"] = "Cancel review"
        bottom = self.shortcuts(h, width, footer, x)
        self.put(0, x, "◈  " + p["name"], width, 1, bold=True)
        brief = (db.ROOT / p["id"] / "brief.md").read_text().strip()
        banner = project_lead.notification_banner(p, items[index]["task"] if items else None)
        if banner:
            self.put(1, x, banner, width, 3, bold=True)
        elif brief:
            self.put(1, x, brief.splitlines()[0], width, 2)
        split = width >= 120
        left = min(98, width*3//5+6) if split else width
        count = min(max(1, len(items)), max(1, (bottom-6)//2))
        # On short, single-column screens keep room for tasks and their details.
        limit = min(len(active), 10)
        if not split and (limit or pr_index is not None):
            if bottom < 9 and pr_index is not None:
                self.pr_preview(active, x, 2, width, bottom-2, limit, pr_index)
                self.screen.refresh()
                return
            count = min(count, max(1, (bottom-10)//2, bottom-10-limit))
            limit = min(limit, max(1, bottom-count-10))
        position = f"{index+1} of {len(items)}" if items else "0"
        self.frame(x, 2, left, count+3, "Tasks · " + position + self.hidden_summary)
        self.task_list(p, items, index, left-4, count, x+2, pr_index is None)
        y = count+5
        if not split:
            y = self.pr_preview(active, x, y, width, bottom-y, limit, pr_index)
        if items and bottom-y >= 3:
            y = self.selection(p, items[index], x, y, left, bottom-y)
        if split:
            right, space = x+left+2, width-left-2
            top = self.pr_preview(active, right, 2, space, bottom-2, limit, pr_index)
            if bottom-top >= 3:
                self.activity(p, right, top, space, bottom-top)
        elif bottom-y >= 3:
            self.activity(p, x, y, width, bottom-y)
        self.screen.refresh()

    def edit_tags(self, p, task):
        registry = db.read()
        parents = [dict(project=project) for project in registry.values()]
        parents.extend(dict(tags=home.read_tags(path)) for path in home.STATE.parent.glob("session:*/group"))
        known = home.tag_names(parents)
        own = db.task_by_id(registry[p["id"]], task["id"]).get("labels", [])
        query, index, error = "", 0, ""
        usage.hit("overview.tags")
        while True:
            term = query.strip().casefold()
            choices = [name for name in known if term in name.casefold()]
            choices.sort(key=lambda name: name.casefold() != term)
            create = bool(term and not db.matches(choices, [term]))
            if create:
                choices.append(query.strip())
            h, w = self.screen.getmaxyx()
            width = min(58, w-2)
            count = min(max(4, len(known)), 10, max(1, h-6))
            x, y = (w-width)//2, (h-count-5)//2
            for line in range(y, y+count+5):
                self.put(line, x, " "*width, width)
            self.frame(x, y, width, count+5, "Tags · " + (task.get("tab") or task["name"]))
            self.put(y+1, x+2, "› " + (query or "Type to find or create"), width-4, 1 if query else 2)
            start = max(0, index-count+1)
            for i, name in enumerate(choices[start:start+count], start):
                checked = db.matches(own, [name])
                prefix = "+ Create " if create and i == len(choices)-1 else "✓ " if checked else "· "
                self.put(y+2+i-start, x+2, prefix + name, width-4, 6 if checked else 0, i == index)
            self.put(y+count+2, x+2, error or "↑↓ move  Enter toggle  Esc done", width-4, 4 if error else 2)
            self.put(y+count+3, x+2, f"Ctrl+U clear search  ·  {index+1}/{len(choices)}", width-4, 2)
            self.screen.refresh()
            try:
                key, _ = self.read_action()
            except curses.error:
                continue
            error = ""
            if key == "\x1b":
                return usage.hit("overview.tag_close")
            if key in (curses.KEY_UP, curses.KEY_DOWN):
                if len(choices) > 1:
                    usage.hit("overview.tag_move")
                index = (index + (1 if key == curses.KEY_DOWN else -1)) % len(choices)
                continue
            if key in ("\n", "\r", curses.KEY_ENTER):
                adding = create and index == len(choices)-1
                name = choices[index]
                try:
                    with db.edit() as data:
                        project = data[p["id"]]
                        live = db.task_by_id(project, task["id"])
                        current = live.get("labels", [])
                        names = db.parse_tags(name, known)
                        if not adding and db.matches(current, names):
                            own = [tag for tag in current if not db.matches([tag], names)]
                        else:
                            own = db.unique_tags(current + names)
                        db.set_labels(project, task["id"], ",".join(own))
                except ValueError as exc:
                    error = str(exc)
                    continue
                usage.hit("overview.create_tag" if adding else
                          "overview.add_tag" if db.matches(own, names) else "overview.remove_tag")
                known = sorted(db.unique_tags(known + names + own), key=str.casefold)
                query, index = "", known.index(names[0])
                continue
            previous_query = query
            if key in (curses.KEY_BACKSPACE, "\x7f", "\b"):
                query = query[:-1]
            elif key == "\x15":
                if query:
                    usage.hit("overview.tag_clear")
                query = ""
            elif isinstance(key, str) and key.isprintable():
                query += key
            if query != previous_query:
                index = 0

    def perform(self, p, row, key):
        pid, sid = p["id"], p["sid"]
        if key == "H":
            return filter_labels(p)
        if key == "L":
            self.notice = project_lead.choose(p, row) or ""
            return
        if key in ("n", "a"):
            print("\033[2J\033[H", end="", flush=True)
            usage.hit("overview.plan_prompt" if key == "a" else "overview.new_prompt")
            self.notice = cli.ask_task(p, key == "a") or ""
            if self.notice:
                usage.hit("overview.plan" if key == "a" else "overview.new")
            return
        if key == "A":
            names = cli.ask("Launch tasks (space separated names) › ").split()
            for name in names:
                cli.launch(pid, name, False)
            if names:
                usage.hit("overview.launch_many")
            return
        if key == "e":
            cli.editor(pid)
            return usage.hit((usage.source.get() or "overview") + ".brief")
        if key == "+":
            return bring(pid)
        if key == "c":
            message = cli.ask("Decision › ").strip()
            if message:
                with db.edit() as data:
                    db.decide(data[pid], message, None)
                usage.hit((usage.source.get() or "overview") + ".decision")
            return
        if not row:
            return
        t = row["task"]
        if key in ("C", "F"):
            actor = t.get("claimed_by")
            if actor:
                action = "complete" if key == "F" else "release"
                name = db.find(p, actor)["name"]
                if cli.ask(f"{action.title()} {t['name']} claimed by {name}? [y/N] ") != "y":
                    return
            else:
                action = "claim"
                tabs = cli.windows(sid)
                options = {(a.get("tab") + " · " if a.get("tab") else "") + a["name"]: a["id"]
                           for a in p["tasks"] if a.get("window") in tabs and not a.get("finished")}
                if not options:
                    raise ValueError("Open a task first")
                choice = home.choose(list(options), "Claim " + t["name"] + " for")
                usage.hit("overview.claim_menu")
                if not choice:
                    return
                actor = options[choice]
            with db.edit() as data:
                current = data[pid]
                db.change_claim(current, db.find(current, t["id"]), db.find(current, actor), action)
            return usage.hit("overview." + action)
        if key == "E":
            text = cli.ask(f"Planned prompt [{t['prompt']}] › ").strip()
            base = cli.ask(f"Git base [{t['base']}] › ").strip()
            cli.revise(pid, t["id"], text or t["prompt"], base)
            return usage.hit("overview.edit")
        if key == "p":
            return att.open_pr(row["key"])
        if t.get("finished"):
            raise ValueError("Task " + t["finished"])
        if key == "B":
            self.notice = project_lead.choose_agent(p, t) or ""
            return
        if key == "d" and t.get("root"):
            return review.diff_view(t["root"], row["key"])
        if key == "D" and cli.ask("Move " + t["name"] + " to its own session? [y/N] ") == "y":
            cli.detach(pid, t["id"])
            return usage.hit("overview.detach")
        if key == "R":
            with db.edit() as data:
                db.mark_ready(data[pid], db.find(data[pid], t["id"]))
            usage.hit("overview.ready")
        if key == "x":
            if t.get("root") and callable(getattr(cli, "confirm_close", None)):
                self.screen.timeout(-1)
                try:
                    self.notice = cli.confirm_close(sid, t.get("window"), screen=self.screen) or ""
                    return
                finally:
                    self.screen.timeout(900)
                    self.screen.clearok(True)
            if not t.get("root"):
                if cli.ask("Cancel " + t["name"] + "? [y/N] ") != "y":
                    return
                with db.edit() as data:
                    current = db.find(data[pid], t["id"])
                    db.require_unclaimed(data[pid], current)
                    if any(t["id"] in other["after"] and not other.get("finished") for other in data[pid]["tasks"]):
                        raise ValueError("Other plans depend on this task")
                    if not current.get("root"):
                        current["finished"] = "cancelled"
                        db.record(data[pid], "Cancelled " + t["name"])
                    else:
                        return
                return usage.hit("overview.cancel_plan")
            print(t["root"], t["branch"])
            print(cli.git(t["root"], "status", "--short", "--ignored"))
            print(cli.git(t["root"], "log", "--oneline", cli.git(t["repo"], "rev-parse", "HEAD") + "..HEAD"))
            if cli.ask("Close tab and remove checkout including local files and branch? [y/N] ") == "y":
                cli.finish(sid, t.get("window"), t["root"])
        if key in ("\n", "\r", curses.KEY_ENTER):
            if row["panes"]:
                cli.select_window(sid, t["window"])
                att.visit_block(sid, row["block"], t["window"])
                view = usage.source.get()
                return usage.hit(view + ".task" if view in ("preview", "prs") else "overview.open_task")
            if t.get("root") and cli.ask(f"Start {t['name']} with a fresh Codex thread? [Y/n] ").lower() == "n":
                return
            cli.launch(pid, t["id"])
            usage.hit("overview.restart" if t.get("root") else "overview.start")

    def open_pr_tab(self, p, items, pr, client):
        owners = {row["task"]["name"]: row for row in items
                  if row["task"]["name"] in pr["tasks"] and row["panes"] and not row["task"].get("finished")}
        if not owners:
            self.notice = "No open task tab for this PR"
            return
        if len(owners) > 1:
            curses.endwin()
            name = home.choose(list(owners), f"Task tab for #{pr['number']}")
            usage.hit(usage.source.get() + ".owners")
            if not name:
                return
        else:
            name = next(iter(owners))
        route = cli.board_client.set(client)
        try:
            self.perform(p, owners[name], "\n")
        finally:
            cli.board_client.reset(route)

    def input_mode(self, mode):
        # Publish only while the board owns input, including across repaints.
        # Nested prompts, fzf and the composer must receive ordinary keys.
        if mode == self.input_owner:
            return
        if mode:
            self.input_path.write_text(self.input_token + "\n" + mode + "\n")
        else:
            self.input_path.unlink(missing_ok=True)
        self.input_owner = mode

    def read_action(self):
        key = self.screen.get_wch()
        if key != "\x1d":
            return key, ""
        # A random tag prevents ordinary pasted text naming another app.
        frame = ""
        while len(frame) < 128:
            char = self.screen.get_wch()
            if char == "\x1d":
                break
            if not isinstance(char, str):
                raise cli.Cancelled
            frame += char
        else:
            raise cli.Cancelled
        fields = frame.split()
        keys = {"enter": "\n", "n": "n", "shift+l": "L", "t": "t", "c": "c"}
        if (len(fields) != 3 or fields[0] != self.input_token
                or not fields[1].startswith("client:") or fields[2] not in keys):
            raise cli.Cancelled
        return keys[fields[2]], fields[1]

    def board(self, pid, pool):
        self.input_token = secrets.token_hex(12)
        self.input_path = db.ROOT / ("input-" + att.BLOCK)
        self.input_owner = None
        try:
            self.board_loop(pid, pool)
        finally:
            self.input_mode(None)

    def board_loop(self, pid, pool):
        self.notice = ""
        index, due, checks = 0, 0, 0
        manual_scroll = False
        items = []
        mode, offset = None, 0
        history, selected_url = False, None
        review_received = False
        opening = refresh_origin = None
        sid = db.read()[pid]["sid"]
        self.screen.timeout(900)
        while True:
            try:
                if opening and opening.done():
                    finished, opening = opening, None
                    self.notice = ""
                    finished.result()
                # Clear the routing marker before nested prompts.
                if mode in ("P", "preview"):
                    self.input_mode("pr")
                else:
                    self.input_mode(None if mode == "v" else mode or "main")
                if self.loading_prs and self.loading_prs.poll() is not None:
                    self.finish_refresh()
                    due = 0
                if time.monotonic() >= checks:
                    if self.refresh_prs(force=checks == -1, session=sid) and refresh_origin:
                        self.refresh_event = refresh_origin + ".refresh_checks"
                    refresh_origin = None
                    checks = time.monotonic() + 180
                if time.monotonic() >= due:
                    p = db.read()[pid]
                    if any(j["state"] in reviews.ACTIVE for j in p.get("reviews", {}).values()):
                        with db.edit() as data:
                            p = data[pid]
                            reviews.recover(p)
                    self.jobs = {j["url"].lower(): j for j in p.get("reviews", {}).values()}
                    self.pr_snapshot = att.project_snapshot(p)
                    selected = items[index]["task"]["id"] if items else None
                    all_items = rows(p)
                    items, self.hidden_summary = visible_rows(p, all_items)
                    index = next((i for i, item in enumerate(items) if item["task"]["id"] == selected), index)
                    due = time.monotonic() + 5
                index = min(index, max(0, len(items)-1))
                row = items[index] if items else None
                h, w = self.screen.getmaxyx()
                if h < 11 or w < 32:
                    self.screen.erase()
                    self.put(0, 0, "Resize · q close", w)
                    self.screen.refresh()
                    self.input_mode("main")
                    key, client = self.read_action()
                    if key not in ("q", "\x1b"):
                        continue
                    mode = None
                else:
                    groups = actions(p, row)
                    if mode in ("P", "preview"):
                        if mode == "preview":
                            prs = self.open_prs()
                        else:
                            prs = [pr for pr in self.pr_snapshot["prs"]
                                   if (pr["state"] in ("MERGED", "CLOSED")) == history]
                        offset = next((i for i, pr in enumerate(prs) if pr["url"] == selected_url),
                                      min(max(0, offset), max(0, len(prs)-1)))
                        selected_url = prs[offset]["url"] if prs else None
                        if mode == "preview":
                            self.paint(p, items, index, groups, offset)
                        else:
                            self.draw_prs(prs, history, offset)
                    elif mode:
                        offset = self.draw_panel(p, groups, mode, offset)
                    else:
                        self.paint(p, items, index, groups)
                    animate = not mode and self.scroll_limit and not manual_scroll
                    showing_receipt = review_received
                    if showing_receipt:
                        self.screen.timeout(1200)
                    elif animate:
                        # Hold both ends long enough to read before moving or restarting.
                        edge = self.horizontal in (0, self.scroll_limit)
                        self.screen.timeout(1200 if edge else 180)
                    try:
                        key, client = self.read_action()
                    except curses.error:
                        if review_received:
                            mode, self.notice, review_received = None, "", False
                        elif animate:
                            self.horizontal = (self.horizontal + 1) % (self.scroll_limit + 1)
                        continue
                    finally:
                        if showing_receipt or animate:
                            self.screen.timeout(900)
                self.notice, review_received = "", False
                view = {"P": "prs", "preview": "preview", "i": "report", "v": "details", "?": "help"}.get(mode, "overview")
                if key == "c" and mode in ("P", "preview", "i"):
                    job = p["reviews"][self.report_id] if mode == "i" else self.jobs.get((selected_url or "").lower())
                    # The worker can finish between board refreshes.
                    if job and job["state"] in reviews.ACTIVE:
                        job = db.read()[pid]["reviews"][job["id"]]
                        due = 0
                    if not job:
                        self.notice = "No reviewer yet. Request a review with v."
                    elif job["state"] in reviews.ACTIVE:
                        self.notice = "Review in progress · Press c when finished"
                    elif opening:
                        self.notice = "Opening Codex…"
                    else:
                        self.notice = "Opening Codex at " + job["head"][:12] + "…"
                        opening = pool.submit(reviewer_chat.open_chat, pid, job["id"], client)
                        opening.add_done_callback(lambda result, origin=view: usage.hit(origin + ".chat")
                                                  if not result.cancelled() and not result.exception() else None)
                    continue
                if mode == "i" and key in ("i", "q", "\x1b"):
                    mode, offset = report_return
                    usage.hit("report.close")
                    continue
                if mode and (key in ("\x1b", mode) or (mode in ("v", "P") and key == "q")):
                    usage.hit(view + ".close")
                    mode = None
                    continue
                if not mode and key == "\t" and self.open_prs():
                    mode, offset, selected_url, history = "preview", 0, None, False
                    usage.hit("preview.open")
                    continue
                if mode in ("P", "preview"):
                    if mode == "preview" and key in ("\t", "P"):
                        mode = "P" if key == "P" else None
                        usage.hit("preview.full" if mode else "preview.back")
                    elif key == "q":
                        return usage.hit("preview.quit")
                    elif key == "\t":
                        history, offset, selected_url = not history, 0, None
                        usage.hit("prs.history" if history else "prs.active")
                    elif key == "r":
                        checks, refresh_origin = -1, view
                    elif key == "t" and prs:
                        self.input_mode(None)
                        with usage.route(view):
                            self.open_pr_tab(p, all_items, prs[offset], client)
                    elif key in ("i", "X") and selected_url and selected_url.lower() in self.jobs:
                        job = self.jobs[selected_url.lower()]
                        if key == "i":
                            report_return = mode, offset
                            self.report_id, mode, offset = job["id"], "i", 0
                            usage.hit(view + ".report")
                        else:
                            self.notice = reviews.cancel(pid, job["id"])
                            usage.hit(view + ".cancel")
                            due = 0
                    elif key in ("v", "M") and prs and prs[offset]["state"] == "OPEN":
                        self.input_mode(None)
                        try:
                            with usage.route(view):
                                self.notice, review_received = project_lead.request_review(
                                    p, prs[offset], key == "M", self.confirm_merge)
                        except (*att.ERRORS, RuntimeError) as exc:
                            self.notice, review_received = str(exc), False
                        if review_received:
                            usage.hit(view + (".merge_review" if key == "M" else ".review"))
                            p = db.read()[pid]
                            self.jobs = {j["url"].lower(): j for j in p.get("reviews", {}).values()}
                    elif key in ("\n", "\r", curses.KEY_ENTER) and selected_url:
                        if att.browse_pr(selected_url):
                            usage.hit(view + ".browse")
                    elif key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                        offset += 1 if key in ("j", curses.KEY_DOWN) else -1
                        if 0 <= offset < len(prs):
                            usage.hit(view + ".move")
                        selected_url = None
                    continue
                if mode and key in (curses.KEY_NPAGE, curses.KEY_PPAGE):
                    step = max(1, self.screen.getmaxyx()[0]-6)
                    offset += step if key == curses.KEY_NPAGE else -step
                    continue
                if mode and key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                    offset += 1 if key in ("j", curses.KEY_DOWN) else -1
                    continue
                if mode == "i":
                    continue
                if mode == "v" and key not in ("e", "c"):
                    continue
                if key == "P":
                    mode, offset, selected_url = "P", 0, None
                    usage.hit("help.prs" if view == "help" else "prs.open")
                    history = bool(self.pr_snapshot["prs"]) and all(
                        pr["state"] in ("MERGED", "CLOSED") for pr in self.pr_snapshot["prs"])
                    continue
                if key in ("?", "v"):
                    mode, offset = key, 0
                    usage.hit("overview.help" if key == "?" else view + ".details")
                    continue
                if key == "\x1b":
                    self.notice = "Use Leader+O to go back on this device"
                    continue
                if key == "q":
                    return usage.hit(view + ".quit")
                if not mode and key in (curses.KEY_LEFT, curses.KEY_RIGHT):
                    manual_scroll = True
                    step = 3 if key == curses.KEY_RIGHT else -3
                    previous = self.horizontal
                    self.horizontal = max(0, min(self.scroll_limit, self.horizontal + step))
                    if previous != self.horizontal:
                        usage.hit("overview.scroll")
                    continue
                if key in ("j", "k", curses.KEY_DOWN, curses.KEY_UP):
                    manual_scroll = False
                    self.horizontal = 0
                    index = (index + (1 if key in ("j", curses.KEY_DOWN) else -1)) % max(1, len(items))
                    if len(items) > 1:
                        usage.hit("overview.move")
                    continue
                action = "Enter" if key in ("\n", "\r", curses.KEY_ENTER) else key
                if key not in ("e", "c") and not any(action in group for group in groups.values()):
                    continue
                if mode == "?":
                    mode = None
                self.input_mode(None)
                if key == "r":
                    checks, refresh_origin = -1, view
                elif key == "t" and row:
                    with usage.route(view):
                        self.edit_tags(p, row["task"])
                elif key == "f" and items:
                    with usage.route(view):
                        self.compose(items[index], pool)
                    self.screen.timeout(900)
                else:
                    curses.endwin()
                    route = cli.board_client.set(client)
                    try:
                        with usage.route(view):
                            self.perform(p, row, key)
                    finally:
                        cli.board_client.reset(route)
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
