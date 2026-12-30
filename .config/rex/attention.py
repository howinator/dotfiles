"""Floating Rex session picker. Run with --rows for a noninteractive snapshot."""
import json
import os
import re
import shlex
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).resolve()
BLOCK = os.getenv("REX_BLOCK", "")
STATES = {
    "blocked": ("Needs input", 214), "error": ("Error", 203),
    "done": ("Finished", 114), "working": ("Working", 111),
    "idle": ("Idle", 245), "shell": ("Shell", 245), "unknown": ("Unknown", 245),
}


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=6,
                                   stderr=subprocess.DEVNULL).strip()


def agent(panes):
    candidates = []
    for pane in panes:
        for record in pane.get("records") or []:
            if (record.get("effective_app") or record.get("app")) != "codex":
                continue
            state = record.get("state")
            if state not in STATES:
                state = "idle"
            updated = datetime.fromisoformat(record["updated_at"].replace("Z", "+00:00"))
            candidates.append((list(STATES).index(state), updated.timestamp(), pane))
    if not candidates:
        return ("shell" if panes else "unknown"), 0, next(iter(panes), {})
    rank, stamp, pane = min(candidates, key=lambda c: c[:2])
    return list(STATES)[rank], stamp, pane


def pull_requests(cwd, branch):
    if branch in ("main", "master", "HEAD"):
        return "—"
    remote = run("git", "remote", "get-url", "origin", cwd=cwd)
    if not re.search(r"[/@]github\.com[:/]", remote):
        return "—"
    cache = Path.home() / ".cache/rex-attention"
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    key = sha256(f"{remote}\n{branch}".encode()).hexdigest()
    path = cache / key
    if "--refresh" not in sys.argv and path.exists() and time.time() - path.stat().st_mtime < 60:
        return path.read_text()
    prs = json.loads(run("gh", "pr", "list", "--head", branch, "--state", "all",
                         "--json", "number,state,isDraft", cwd=cwd))
    result = "  ".join(f"#{p['number']} " + ("Draft" if p["isDraft"] and p["state"] == "OPEN"
                       else p["state"].title()) for p in prs) or "—"
    path.write_text(result)
    return result


def describe(session):
    sid = session["session_id"]
    try:
        panes = json.loads(run("rex", "do", "-s", sid, str(HERE.with_suffix(".lua")),
                               "sid=" + sid, "exclude=" + BLOCK, "--json"))
    except (OSError, subprocess.SubprocessError, ValueError):
        panes = []
    state, stamp, pane = agent(panes)
    label = re.sub(r"[\x00-\x1f]", " ", session["label"])
    cwd = pane.get("cwd")
    prs = "—"
    if cwd:
        try:
            branch = run("git", "branch", "--show-current", cwd=cwd)
            if branch:
                common = run("git", "rev-parse", "--path-format=absolute", "--git-common-dir", cwd=cwd)
                project = Path(common).parent.name
                if "/" not in label and Path.home() / ".worktrees" in Path(cwd).parents:
                    label = re.sub(r"^(\d+ · )?", lambda m: (m[1] or "") + project + "/", label, count=1)
                prs = "PR ?"
                prs = pull_requests(cwd, branch)
        except (OSError, subprocess.SubprocessError, ValueError):
            pass
    age = max(0, int(time.time() - stamp))
    elapsed = ""
    if stamp:
        for unit, seconds in (("d", 86400), ("h", 3600), ("m", 60), ("s", 1)):
            if age >= seconds or seconds == 1:
                elapsed = f"{age // seconds}{unit}"
                break
    title, color = STATES[state]
    summary = f"\033[38;5;{color}m● {title:11}\033[0m {elapsed:>5}   {prs:<16}  {label}"
    # Longest waits first, most recent activity first for everything else.
    order = stamp if state in ("blocked", "error") else -stamp
    return list(STATES).index(state), order, "\t".join([sid, pane.get("id", "-"), summary])


def rows():
    sessions = json.loads(run("rex", "ls", "--json"))["sessions"]
    with ThreadPoolExecutor(max_workers=8) as pool:
        for _, _, row in sorted(pool.map(describe, sessions), key=lambda r: r[:2]):
            print(row)


def pick():
    script = shlex.join([sys.executable, str(HERE), "--rows"])
    result = subprocess.run([
        "fzf", "--ansi", "--layout=reverse", "--no-sort", "--delimiter=\t", "--with-nth=3..",
        "--prompt=Sessions › ", "--header=Enter jump   Ctrl-R refresh   Ctrl-/ preview   Esc close",
        "--bind=start:reload(" + script + "),ctrl-r:reload(" + script + " --refresh),ctrl-/:toggle-preview",
        "--preview-window=down,40%,wrap,follow",
        "--preview=rex capture -s {1} -b {2} --trim --unwrap 2>/dev/null | tail -40",
    ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
    if result.returncode:
        return
    sid, block, _ = result.stdout.split("\t", 2)
    clients = json.loads(run("rex", "client", "ls", "-s", BLOCK, "--json"))["clients"]
    apps = [c["client_id"] for c in clients if c.get("info", {}).get("kind") == "app"]
    client = os.getenv("REX_CLIENT") or (apps[0] if len(apps) == 1 else None)
    if not client:
        raise RuntimeError("Cannot identify a single Rex app for this session")
    subprocess.run(["rex", "-C", client, "do", "session.select", "session_id=" + sid], check=True)
    if block != "-":
        subprocess.run(["rex", "focus", "-s", sid, block], check=True)


if __name__ == "__main__":
    if "--rows" in sys.argv:
        rows()
    else:
        try:
            pick()
        except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
            input(f"{exc}\nPress Enter to close.")
