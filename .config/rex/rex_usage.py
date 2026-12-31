"""Local Rex control inventory and aggregate counters. No event log."""
import argparse
from contextlib import closing, contextmanager
from contextvars import ContextVar
from datetime import datetime, timezone
from pathlib import Path
import sqlite3
import time

ROOT = Path.home() / ".local/state/rex-usage"
active = False  # Only interactive entry points opt in, never imports or background scans.
source = ContextVar("usage_source", default="")
controls = {}


def inventory(view, **items):
    for action, binding in items.items():
        controls[view + "." + action] = binding


# Binding labels are static documentation. A leading dash means no reliable receipt.
inventory("leader", home="h", back_home="h", dashboard="a", attention="Tab", back="Tab",
          seen="m", worktree="g", finish="X", new="N", overview="O", back_overview="O",
          lazygit="G", newest="b", **{f"session_{i}": str(i) for i in range(1, 10)})
inventory("leader", send_prefix="-Ctrl-Space", new_tab="-c", next_tab="-n", previous_tab="-p",
          next_alt="-Ctrl-N", previous_alt="-Ctrl-P", last_tab="-l", rename_tab="-,",
          close_tab="-&", switch="-s", switch_alt="-w", rename_session="-$", previous="-(",
          next_session="-)", previous_alt_session="-L", find="-f", split_down='-"',
          split_right="-%", close="-x", zoom="-z", focus_next="-o", focus_previous="-;",
          break_pane="-!", balance="-Space", copy="-[", paste="-]", reload="-R",
          palette="-?", palette_alt="-:")
for direction in ("left", "right", "up", "down"):
    for action, modifier in (("focus", ""), ("resize", "Ctrl-"), ("large_resize", "Alt-")):
        inventory("leader", **{action + "_" + direction: "-" + modifier + direction})
inventory("home", repos="Tab/h/←", sessions="Tab/l/→", quit="q", refresh="r",
          search="/", select="Enter", start_picker="g", start="g Enter", launch="Enter",
          add_picker="a", add="a select", clone_picker="c", clone="c select",
          hidden="X", hide="x", restore="x", pin="*", unpin="*", fetch="f", pull="p",
          fetch_only="p", filter="/ sessions", clear_filter="Esc", expand="Space", collapse="Space")
for view in ("home", "dashboard"):
    inventory(view, jump="Enter", overview="Enter", preview="Ctrl-/", group="Ctrl-T",
              clear="Ctrl-U", refresh_checks="Ctrl-R", tags="Ctrl-G", add_tag="Enter",
              remove_tag="Enter", create_tag="Ctrl-Y", clear_tags="Enter", visibility="Ctrl-V",
              hide_tag="Enter", show_tag="Enter", reset_tags="Enter", move="j/k or arrows" if view == "home" else "arrows", next_row="Ctrl-N")
inventory("dashboard", close="Esc", search="-type")
inventory("home", visibility_alt="H")
inventory("overview", help="?", details="v", new="n", plan="a", launch_many="A", edit="E",
          open_task="Enter", start="Enter", restart="Enter", ready="R", cancel_plan="x",
          lead="L", promote="Enter", remove_lead="Enter", create_lead="Enter", agents="B",
          resume="Enter", set_agent="Enter", bring_menu="+", bring="Enter", detach="D",
          claim_menu="C", claim="C", release="C", complete="F", tags="t", create_tag="Enter",
          remove_tag="Enter", add_tag="Enter", visibility="H", show_tag="Enter", hide_tag="Enter",
          reset_tags="Enter", global_filters="Enter", refresh_checks="r", quit="q", back="Esc",
          scroll="←/→", move="j/k or arrows", brief="e", decision="c")
inventory("details", brief="e", decision="c", close="v/q/Esc", scroll="-j/k PgUp/Dn")
inventory("help", close="?/Esc", scroll="-j/k PgUp/Dn", refresh_checks="r", prs="P", details="v", quit="q")
for view in ("leader", "overview"):
    inventory(view, close_review="X" if view == "leader" else "x", close_only="c Enter",
              finish_task="y", ask_owner="a", claims="y", release_finish="r", complete_finish="f",
              advanced="/advanced", close_scroll="-j/k or arrows", cancel_close="-Esc/q")
inventory("leader", submit_task="Enter")
inventory("overview", new_prompt="n", plan_prompt="a", tag_move="arrows", tag_close="Esc", tag_clear="Ctrl-U")
inventory("resize", adjust="-arrows/hjkl", small="-Ctrl+arrows/hjkl", large="-Shift+arrows/hjkl",
          balance="-=", exit="-Enter/Esc")
inventory("home", typed_repo="-Ctrl-Y", typed_clone="-Ctrl-Y")

for view, binding, diff, follow in (
        ("home", "p", "d", "f"), ("home_ctrl", "Ctrl-P", "Ctrl-D", "Ctrl-F"),
        ("dashboard", "Ctrl-P", "Ctrl-D", "Ctrl-F"), ("overview", "p", "d", "f"), ("help", "p", "d", "f"),
        ("leader", "P", "d", None), ("fallback", "b stale", None, None)):
    inventory(view + "_prs", open=binding, browse="Enter", navigate="-fzf")
    if not diff:
        continue
    inventory(view + "_diff", open=diff,
              edit="Enter", scroll="-Ctrl-D/U", filter="-fzf")
    if follow:
        inventory(view + "_follow", open=follow,
                  presets="Tab", next_pane="Ctrl-N", confirm="Enter", send="y",
                  cancel="-Esc/n", move="-j/k Tab arrows", edit="-text editing",
                  fix_ci="Enter", comments="Enter", review="Enter", rebase="Enter", publish="Enter")
for view in ("preview", "prs"):
    inventory(view, open="Tab" if view == "preview" else "P", browse="Enter", task="t",
              owners="t multiple", confirm="M", review="v", merge_review="M y", cancel="X", report="i",
              chat="c", refresh_checks="r", move="j/k or arrows", close="Esc" if view == "preview" else "P/q/Esc")
inventory("preview", full="P", back="Tab", quit="q")
inventory("prs", history="Tab", active="Tab")
inventory("report", chat="c", close="i/q/Esc", scroll="-j/k PgUp/Dn")


# More actions accepts the same task commands as the board. Keep that entry
# point separate, including actions in the submenus it opens.
for name, binding in list(controls.items()):
    view, action = name.split(".")
    if view == "overview" and action not in {"help", "back", "scroll", "move"}:
        controls["help." + action] = binding


@contextmanager
def route(view):
    token = source.set(view)
    try:
        yield
    finally:
        source.reset(token)


def update(command, event=None):
    if command == "record" and (event not in controls or controls[event].startswith("-")):
        return
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    with closing(sqlite3.connect(ROOT / "counts.sqlite", timeout=.25)) as db, db:
        db.execute("BEGIN IMMEDIATE")
        db.execute("CREATE TABLE IF NOT EXISTS period(start INTEGER, paused INTEGER, excluded INTEGER)")
        db.execute("CREATE TABLE IF NOT EXISTS counts(action TEXT PRIMARY KEY, n INTEGER, last INTEGER)")
        now = int(time.time())
        start, paused, excluded = db.execute("SELECT * FROM period").fetchone() or (now, None, 0)
        if command == "record" and paused is not None:
            return
        if command == "disable" and paused is None:
            paused = now
        if command == "enable" and paused is not None:
            excluded += max(0, now - paused)
            paused = None
        if command == "clear":
            db.execute("PRAGMA secure_delete=ON")
            db.execute("DELETE FROM counts")
            start, excluded = now, 0
            if paused is not None:
                paused = now
        if command in ("enable", "disable", "clear"):
            db.execute("DELETE FROM period")
        db.execute("INSERT INTO period SELECT ?,?,? WHERE NOT EXISTS(SELECT 1 FROM period)",
                   (start, paused, excluded))
        if command == "record":
            db.execute("INSERT INTO counts VALUES(?,1,?) ON CONFLICT(action) DO UPDATE SET "
                       "n=n+1,last=excluded.last", (event, now))
            return
        counts = {key: (n, stamp) for key, n, stamp in db.execute("SELECT * FROM counts")}
        return start, paused, max(0, (paused if paused is not None else now) - start - excluded), counts


def hit(event):
    if active and event in controls:
        if source.get() == "help" and event.startswith("overview."):
            event = "help." + event.split(".")[1]
        try:
            update("record", event)
        except (OSError, sqlite3.Error):
            pass  # A busy or unavailable counter must never break the UI.


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%d %H:%M:%S")


def report(state):
    start, paused, elapsed, counts = state
    print("Tracking", "enabled" if paused is None else "disabled since " + stamp(paused))
    print(f"UTC {stamp(start)} to {stamp(int(time.time()))} · {elapsed}s enabled ({elapsed/86400:.2f} days)")
    print(f"{'Entry point and action':34} {'Binding':17} {'Uses':>9} {'/week':>9}  Last UTC")
    for key, binding in sorted(controls.items()):
        n, last = counts.get(key, (0, None))
        rate = f"{n*604800/elapsed:.2f}" if elapsed else "—"
        value = "untracked" if binding.startswith("-") else f"{n:9} {rate:>9}  {stamp(last) if last is not None else 'never'}"
        print(f"{key:34} {binding.lstrip('-'):17} {value}")
    print("Manual review only · no controls changed")
    if elapsed < 28*86400:
        print("Collect at least four enabled weeks before considering changes.")
        return
    def uses(key):
        return counts.get(key, (0,))[0]
    for menu in ("preview", "prs", "dashboard_prs", "home_prs", "home_ctrl_prs", "overview_prs", "leader_prs"):
        opened = uses(menu + ".open")
        if menu == "prs":
            opened += uses("help.prs") + uses("preview.full")
        if opened >= 10 and not uses(menu + ".browse"):
            print(f"Hide the browser hint in {menu}? {opened} opens, no browser launches.")
    for action in ("prs", "diff", "follow"):
        pair = [f"home_{action}.open", f"home_ctrl_{action}.open"]
        rare, common = sorted(pair, key=uses)
        if uses(common) >= 10 and uses(rare) <= 1:
            print(f"Consider {'removing' if not uses(rare) else 'simplifying'} the {rare} shortcut "
                  f"({uses(rare)} uses vs {uses(common)} for {common}). Check filtering workflows first.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", nargs="?", default="report", choices=["report", "enable", "disable", "clear"])
    command = parser.parse_args().command
    state = update(command)
    if command == "report":
        report(state)
    else:
        print(("Counts cleared. " if command == "clear" else "") + "Tracking",
              "enabled" if state[1] is None else "disabled")


if __name__ == "__main__":
    import sys
    if sys.argv[1:2] == ["--leader"]:
        active = True
        if len(sys.argv) == 3:
            hit(sys.argv[2])
    else:
        main()
