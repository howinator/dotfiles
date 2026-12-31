"""Review the effects of closing a Rex tab before stopping any processes."""
import curses
import json
import os
import sys
from pathlib import Path

import attention as att
import home

ACCENT, KEEP, NOTE = 1, 5, 3


def identities(panes, wid):
    result = {}
    for pane in panes:
        if pane["window"] != wid:
            continue
        pid = pane.get("pid") if pane.get("codex") else None
        if pane.get("codex") and not pid:
            raise ValueError("Cannot verify the Codex process. Review the tab again.")
        result[pane["id"]] = pid
    if not result:
        raise ValueError("No pane information for this tab")
    return result


def current_panes(sid):
    return json.loads(att.run("rex", "do", "-s", sid, str(Path(__file__).with_name("attention.lua")),
                              "sid=" + sid, "exclude=" + att.BLOCK, "--json"))


def revalidate(sid, wid, reviewed, tab):
    panes = current_panes(sid)
    # The floating review is itself a block. Any other unreviewed block
    # (including a non-terminal missing from the agent list) cancels closure.
    blocks = {b["block_id"] for layer in tab["layers"] for b in layer["blocks"]} - {att.BLOCK}
    if blocks != set(reviewed) or identities(panes, wid) != reviewed:
        raise ValueError("Panes or Codex processes changed. Review the tab again.")


def users(data, sid, wid, root, exclude):
    sessions = json.loads(att.run("rex", "do", str(Path(__file__).with_name("attention.lua")),
                                  "exclude=" + exclude, "--json"))
    target = next((s for s in sessions if s["session_id"] == sid), {})
    reviewed = identities(target.get("panes") or [], wid)
    closing, staying, seen = [], [], set()
    tasks = {(p["sid"], t["window"]): t for p in data.values() for t in p["tasks"]
             if t.get("window") and not t.get("finished")}
    labels = {}
    for session in sessions:
        for pane in session.get("panes") or []:
            key = session["session_id"], pane["window"]
            here = key == (sid, wid)
            paths = (pane.get("cwd"), tasks.get(key, {}).get("root"))
            if not here and not (root and any(p and Path(p).resolve().is_relative_to(root) for p in paths)):
                continue
            seen.add(key)
            if pane.get("codex"):
                name = pane.get("label") or pane.get("terminal") or pane["id"]
                detail = f'Codex   {name}  ·  {pane["state"]}'
            else:
                detail = "Terminal"
            if here:
                closing.append(detail)
            else:
                other = session["session_id"]
                if other not in labels:
                    info = json.loads(att.run("rex", "session", "inspect", other, "--json"))
                    labels[other] = {w["window_id"]: w.get("label") for w in info["windows"]}
                tab = labels[other].get(pane["window"]) or tasks.get(key, {}).get("name") or pane["window"]
                staying.append(f'{session["label"]}  /  {tab}  ·  {detail}')
    for project in data.values():
        for task in project["tasks"]:
            if task.get("finished") or (project["sid"], task.get("window")) in seen:
                continue
            if root and task.get("root") and Path(task["root"]).resolve().is_relative_to(root):
                staying.append(f'{project["name"]}  /  {task["name"]}  ·  registered task')
    return closing, staying, reviewed


def review(label, project, root, branch, reason, closing, staying, last, task):
    def short(path):
        return str(path).replace(str(Path.home()) + "/", "~/")

    rows = [(ACCENT, "CLOSE TAB", label)]
    if project:
        rows.append((KEEP, "KEEP OPEN", project + ("  ·  opens Overview first" if last else "  ·  all other tabs stay open")))
    if task:
        effect = "Finish task and release dependents"
        if task["lead"]:
            effect += " · remove lead role"
        rows.append((ACCENT, "TASK", effect))
    rows.append((0, "", ""))
    if root:
        rows.append((KEEP if reason else ACCENT, "KEEP FILES" if reason else "REMOVE", short(root)))
        rows.append((KEEP, "BRANCH", (branch or "Detached HEAD") + "  ·  kept"))
        if reason:
            rows.append((NOTE, "WHY", short(reason)))
        else:
            rows.append((KEEP, "CHECK", "Clean. Remove only if still unused after close."))
    else:
        rows.append((KEEP, "KEEP FILES", "No worktree assigned to this tab"))
    rows.extend([(0, "", ""), (ACCENT, "", "IN THIS TAB  ·  WILL STOP")])
    rows.extend((ACCENT, "×", item) for item in closing)
    if not root:
        return rows
    rows.extend([(0, "", ""), (ACCENT, "", "ALSO USING THIS WORKTREE  ·  STAY OPEN")])
    rows.extend((KEEP, "→", item) for item in staying)
    if not staying:
        rows.append((0, "", "No other Rex panes or tasks found."))
    return rows


def render(rows, width):
    for color, tag, value in rows:
        clean = "".join(c if c.isprintable() else " " for c in value)
        prefix = f"{tag:<11}" if tag else ""
        for line in home.wrap_lines(clean, max(1, width - len(prefix)))[0]:
            yield color, prefix, line
            prefix = " " * len(prefix)


def action_label(rows, remove):
    action = "Finish task + close tab" if any(tag == "TASK" for _, tag, _ in rows) else "Close tab"
    return action + (" + remove worktree" if remove else " + keep files")


def choose(screen, rows, remove):
    curses.curs_set(0)
    curses.set_escdelay(35)
    if curses.has_colors():
        curses.use_default_colors()
        for i, color, fallback in ((ACCENT, 111, curses.COLOR_CYAN),
                                   (KEEP, 114, curses.COLOR_GREEN),
                                   (NOTE, 214, curses.COLOR_YELLOW)):
            curses.init_pair(i, color if curses.COLORS >= 256 else fallback, -1)
    action = action_label(rows, remove)
    offset, choice = 0, ""
    while True:
        h, w = screen.getmaxyx()
        width = min(100, w - 4)
        left = (w - width) // 2
        page = max(1, h - 5)
        visible = rows
        if choice == "c":
            visible = []
            for color, tag, text in rows:
                if tag == "TASK":
                    visible.append((KEEP, tag, "Keep task open, including role and dependencies"))
                elif tag == "REMOVE":
                    visible.append((KEEP, "KEEP FILES", text))
                elif tag != "CHECK":
                    visible.append((color, tag, text))
        lines = list(render(visible, width))
        offset = min(max(0, offset), max(0, len(lines) - page))
        screen.erase()

        def put(y, x, text, color=0, bold=False):
            if 0 <= y < h and 0 <= x < width:
                style = curses.color_pair(color) if curses.has_colors() else 0
                screen.addstr(y, left+x, home.clip(text, width-x), style | (curses.A_BOLD if bold else 0))

        scroll = f"   ↑↓  {offset+1}–{offset+page}/{len(lines)}" if len(lines) > page else ""
        put(0, 0, ("Close tab only" if choice == "c" else action) + scroll, ACCENT, True)
        put(1, 0, "─" * width, ACCENT)
        for i, (color, prefix, line) in enumerate(lines[offset:offset+page], 2):
            put(i, 0, prefix, color, True)
            put(i, len(prefix), line, color if not prefix else 0, (color == ACCENT and not prefix) or prefix.strip() == "CLOSE TAB")
        put(h-3, 0, "─" * width, ACCENT)
        if choice:
            put(h-2, 0, "[Enter] " + (action if choice == "y" else "Close tab only"), ACCENT, True)
        else:
            put(h-2, 0, "[y] " + action, ACCENT, True)
        put(h-1, 0, "[Esc] Cancel" + ("    [c] Close tab only" if not choice else ""), KEEP, True)
        screen.refresh()
        key = screen.get_wch()
        if key in ("\x1b", "q"):
            return ""
        if key in ("\r", "\n", curses.KEY_ENTER):
            return choice
        if key in ("y", "Y"):
            choice = "y"
        elif key == "c":
            choice = "c"
        elif key in ("j", curses.KEY_DOWN, "k", curses.KEY_UP):
            offset += 1 if key in ("j", curses.KEY_DOWN) else -1
            choice = ""


def confirm(rows, remove, ask, *, screen=None):
    if screen is not None:
        # Overview owns curses. A nested wrapper leaves it in cooked mode.
        return choose(screen, rows, remove)
    if sys.stdin.isatty() and sys.stdout.isatty() and os.getenv("TERM", "dumb") != "dumb":
        return curses.wrapper(choose, rows, remove)
    for _, tag, line in render(rows, 100):
        print(tag + line)
    return ask(f"[y] {action_label(rows, remove)}   [c] Close tab only   [Enter] Cancel  ").lower()
