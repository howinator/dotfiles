"""Review the effects of closing a Rex tab before stopping any processes."""
import curses
import json
import os
import sys
from pathlib import Path

import attention as att
import home
import rex_core
import projects as db

ACCENT, KEEP, NOTE, ALERT = 1, 5, 3, 4


def identities(panes, wid):
    if rex_core.enabled:
        return rex_core.call("lifecycle", op="identities", panes=panes, window=wid)
    result = {}
    for pane in panes:
        if pane["window"] != wid:
            continue
        pid = pane.get("pid") if pane.get("codex") else None
        if pane.get("codex") and not pid:
            raise ValueError("Cannot verify the Codex process. Review the tab again.")
        # A new turn can start in an existing process while the review is open.
        busy = pane.get("state") not in ("idle", "done", "error")
        result[pane["id"]] = dict(pid=pid, busy=busy) if pid else None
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
        raise ValueError("Panes or Codex activity changed. Review the tab again.")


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


def pr_rows(key):
    try:
        history = att.pr_history(key)
        stale = history["stale"]
        entries = []
        for pr in history["prs"]:
            url = pr["url"]
            if not att.PR_URL.fullmatch(url):
                continue
            repo, number = url.removeprefix("https://github.com/").split("/pull/")
            icon = att.pr_icon(pr, stale=stale)
            state = att.pr_state(pr) if pr.get("state") not in (None, "?") else "Unknown"
            label = f"{icon} {state}" if icon else state
            details = att.checks_label(pr) if pr.get("state") == "OPEN" else ""
            parts = (f"{label}  {repo}#{number}", details, pr.get("title"))
            entries.append((0, "", " · ".join(filter(None, parts))))
    except (*att.ERRORS, KeyError, TypeError, AttributeError):
        return [(0, "", "Pull request history unavailable")]
    if not entries:
        return [(0, "", "Pull request status unavailable")] if stale else []
    heading = "PULL REQUESTS · " + ("STALE" if stale else "CACHED")
    return [(0, "", ""), (ACCENT, "", heading), *entries]


def review(label, project, root, branch, reason, closing, staying, last, task, *, sid=None):
    def short(path):
        return str(path).replace(str(Path.home()) + "/", "~/")

    rows = [(ACCENT, "CLOSE", f"Tab · {label}")]
    if project:
        scope = "Overview opens first" if last else "all other tabs"
        rows.append((KEEP, "KEEP", f"Project · {project['name']} · {scope}"))
    if task:
        if task["lead"]:
            rows.append((ACCENT, "REMOVE", "Project lead role"))
        for plan in project["tasks"]:
            if plan.get("root") or plan.get("finished"):
                continue
            if plan.get("claimed_by") == task["id"]:
                rows.append((ALERT, "CLAIM", "Unfinished claim on " + plan["name"]))
            if db.blockers(project, plan) == [task["name"]]:
                rows.append((ACCENT, "UNBLOCK", plan["name"]))
    rows.append((0, "", ""))
    if root:
        worktree = f"Worktree · {short(root)}"
        if reason:
            rows.append((KEEP, "KEEP", worktree))
            rows.append((NOTE, "", short(reason)))
        else:
            rows.append((ACCENT, "DELETE", worktree))
            rows.append((KEEP, "", "Only if clean and unused after closing the tab."))
        rows.append((KEEP, "KEEP", f"Branch · {branch}" if branch else "Detached HEAD"))
    else:
        rows.append((0, "", "No worktree assigned to this tab."))
    if task or (sid and not project):
        rows.extend(pr_rows(db.cache_id(task) if task else sid))
    rows.extend([(0, "", ""), (ACCENT, "", "PANES IN THIS TAB")])
    rows.extend((ACCENT, "STOP", item) for item in closing)
    if root:
        rows.extend([(0, "", ""), (ACCENT, "", "OTHER WORKTREE USERS")])
        rows.extend((KEEP, "KEEP", item) for item in staying)
        if not staying:
            rows.append((0, "", "No other Rex panes or tasks found."))
    return rows


def close_only_rows(rows):
    for color, tag, text in rows:
        if tag == "UNBLOCK":
            continue
        if tag in ("REMOVE", "DELETE", "CLAIM"):
            yield KEEP, "KEEP", text
        elif color != KEEP or tag:
            yield color, tag, text


def render(rows, width):
    for color, tag, value in rows:
        clean = "".join(c if c.isprintable() else " " for c in value)
        prefix = f"{tag:<8}" if tag or color in (KEEP, NOTE) else ""
        for line in home.wrap_lines(clean, max(1, width - len(prefix)))[0]:
            yield color, prefix, line
            prefix = " " * len(prefix)


def action_label(task, remove):
    action = "Finish task + close tab" if task else "Close tab"
    return action + (" + delete worktree" if remove else " + keep worktree")


ASK_OWNER = "[a] Ask agent to complete fulfilled claims · keep tab open"
CLAIM_OPTIONS = (ASK_OWNER, "[f] Complete all + finish",
                 "[r] Release all + finish", "[Esc] Cancel")


def choose(screen, rows, action, warning="", claims=False):
    curses.curs_set(0)
    curses.set_escdelay(35)
    has_claims = any(tag == "CLAIM" for _, tag, _ in rows)
    if curses.has_colors():
        curses.use_default_colors()
        for i, color, fallback in ((ACCENT, 111, curses.COLOR_CYAN),
                                   (KEEP, 114, curses.COLOR_GREEN),
                                   (NOTE, 214, curses.COLOR_YELLOW)):
            curses.init_pair(i, color if curses.COLORS >= 256 else fallback, -1)
        if has_claims:
            curses.init_pair(ALERT, 203 if curses.COLORS >= 256 else curses.COLOR_RED, -1)
    offset, choice = 0, ""
    while True:
        h, w = screen.getmaxyx()
        width = min(100, w - 4)
        left = (w - width) // 2
        offer_ask = has_claims and not claims and not choice
        page = max(1, h - (7 if claims else 5 + offer_ask))
        visible = close_only_rows(rows) if choice == "c" else rows
        lines = list(render(visible, width))
        offset = min(max(0, offset), max(0, len(lines) - page))
        screen.erase()

        def put(y, x, text, color=0, bold=False):
            if 0 <= y < h and 0 <= x < width:
                style = curses.color_pair(color) if curses.has_colors() else 0
                screen.addstr(y, left+x, home.clip(text, width-x), style | (curses.A_BOLD if bold else 0))

        if claims and (h < 8 or width < 25):
            put(0, 0, "Resize · Esc cancel")
            screen.refresh()
            if screen.get_wch() in ("\x1b", "q"):
                return ""
            continue

        scroll = f"   ↑↓  {offset+1}–{offset+page}/{len(lines)}" if len(lines) > page else ""
        alert = has_claims and choice != "c"
        title = "Close tab only" if choice == "c" else action
        if alert and not claims:
            title = "Unfinished claims · " + action
        put(0, 0, title + scroll, ALERT if alert else ACCENT, True)
        put(1, 0, "─" * width, ACCENT)
        for i, (color, prefix, line) in enumerate(lines[offset:offset+page], 2):
            put(i, 0, prefix, color, True)
            put(i, len(prefix), line, color if not prefix or color == ALERT else 0,
                color == ALERT or (color == ACCENT and not prefix) or prefix.strip() == "CLOSE")
        if claims:
            put(h-5, 0, "─" * width, ACCENT)
            for i, option in enumerate(CLAIM_OPTIONS):
                put(h-4+i, 0, option, KEEP if i in (0, 3) else ACCENT, True)
        else:
            put(h-3-offer_ask, 0, "─" * width, ACCENT)
            if offer_ask:
                put(h-3, 0, ASK_OWNER, KEEP, True)
            key_hint = "[Enter]" if choice else ("[y then Enter]" if warning else "[y]")
            detail = "Close tab only" if choice == "c" else action
            if alert:
                detail = "Review claims before finishing"
            if warning:
                detail = warning + " · " + detail
            put(h-2, 0, f"{key_hint} {detail}", NOTE if warning else ACCENT, True)
            put(h-1, 0, "[Esc] Cancel" + ("    [c] Close tab only" if not choice else ""), KEEP, True)
        screen.refresh()
        key = screen.get_wch()
        if key in ("\x1b", "q"):
            return ""
        if (offer_ask and key == "a") or (claims and key in ("a", "f", "r")):
            return key
        if claims and key not in ("j", curses.KEY_DOWN, "k", curses.KEY_UP):
            continue
        if key in ("\r", "\n", curses.KEY_ENTER):
            return choice
        if key in ("y", "Y") and choice != "c":
            if not warning:
                return "y"
            choice = "y"
        elif key == "c":
            choice = "c"
        elif key in ("j", curses.KEY_DOWN, "k", curses.KEY_UP):
            offset += 1 if key in ("j", curses.KEY_DOWN) else -1
            choice = ""


def confirm(rows, action, ask, *, screen=None, warning="", claims=False):
    if screen is not None:
        # Overview owns curses. A nested wrapper leaves it in cooked mode.
        return choose(screen, rows, action, warning, claims)
    if sys.stdin.isatty() and sys.stdout.isatty() and os.getenv("TERM", "dumb") != "dumb":
        return curses.wrapper(choose, rows, action, warning, claims)
    for _, tag, line in render(rows, 100):
        print(tag + line)
    if warning:
        print(warning)
    if claims:
        return ask("  ".join(CLAIM_OPTIONS) + "  ")
    if any(tag == "CLAIM" for _, tag, _ in rows):
        print(ASK_OWNER)
    return ask(f"[y] {action}   [c] Close tab only   [Enter] Cancel  ").lower()
