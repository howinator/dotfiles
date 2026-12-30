"""Floating Rex session picker. Run with --rows for a noninteractive snapshot."""
import json
import os
import re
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
    "done": ("New result", 114), "working": ("Working", 111),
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


PR_URL = re.compile(r"https://github\.com/[\w.-]+/[\w.-]+/pull/[0-9]+")
BASIC_FIELDS = "number,state,isDraft,title,url,baseRefName,headRefName,createdAt"
FIELDS = BASIC_FIELDS + ",reviewDecision,latestReviews,reviewRequests,statusCheckRollup"
ERRORS = (OSError, subprocess.SubprocessError, ValueError)


def session_dir(sid):
    if not re.fullmatch(r"session:[\w-]+", sid):
        raise ValueError("Invalid Rex session")
    folder = Path.home() / ".local/state/rex-attention" / sid
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    return folder


def track(urls):
    if not BLOCK or not urls:
        return
    identity = json.loads(run("rex", "whoami", "--json"))
    if identity.get("block_id") != BLOCK:
        return
    folder = session_dir(identity["session_id"])
    for url in urls:
        if PR_URL.fullmatch(url):
            # One record per URL so simultaneous creates cannot overwrite one another.
            key = sha256(url.lower().encode()).hexdigest()
            (folder / (key + ".url")).write_text(url)


def post_tool(event):
    command = event.get("tool_input", {}).get("command", "")
    if not re.search(r"\bgh\s+(?:(?:-R|--repo)\s+\S+\s+)?pr\s+create\b", command):
        return
    response = event.get("tool_response")
    if isinstance(response, dict):
        response = response.get("stdout") or response.get("output")
    if isinstance(response, str):
        track([line.strip() for line in response.splitlines() if PR_URL.fullmatch(line.strip())])


def summarize_pr(pr):
    """Keep check outcomes and review decisions, without storing review bodies."""
    checks = pr.pop("statusCheckRollup", None)
    reviews = pr.pop("latestReviews", None)
    requests = pr.pop("reviewRequests", None)
    if pr.get("state") != "OPEN":
        return pr
    states = [(c.get("conclusion") or c.get("state") or c.get("status") or "UNKNOWN").upper()
              for c in checks or []]
    failures = {"FAILURE", "ERROR", "CANCELLED", "TIMED_OUT", "ACTION_REQUIRED",
                "STARTUP_FAILURE", "STALE"}
    finished = failures | {"SUCCESS", "NEUTRAL", "SKIPPED"}
    failed = sum(s in failures for s in states)
    complete = sum(s in finished for s in states)
    if failed:
        ci = f"CI failed {failed}/{len(states)}"
    elif complete < len(states):
        ci = f"CI pending {complete}/{len(states)}"
    elif "SUCCESS" in states:
        ci = f"CI passed {states.count('SUCCESS')}/{len(states)}"
    else:
        ci = "CI skipped" if states else "No checks" if checks is not None else "CI ?"
    decision = pr.get("reviewDecision")
    opinions = {r.get("state") for r in reviews or []}
    if decision == "CHANGES_REQUESTED" or not decision and "CHANGES_REQUESTED" in opinions:
        review = "Changes requested"
    elif decision == "APPROVED" or not decision and not requests and "APPROVED" in opinions:
        review = "Approved"
    elif requests or decision == "REVIEW_REQUIRED":
        review = "Awaiting review"
    else:
        review = "No review" if reviews is not None else "Review ?"
    pr.update(ci=ci, review=review, attention=bool(failed or review == "Changes requested"))
    return pr


def checks_label(pr):
    return "  ".join(pr[k] for k in ("ci", "review") if pr.get(k))


def cached(key, *args, cwd=None):
    cache = Path.home() / ".cache/rex-attention"
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = cache / sha256(("v4:" + key).encode()).hexdigest()
    if "--refresh" not in sys.argv and path.exists() and time.time() - path.stat().st_mtime < 60:
        return json.loads(path.read_text())
    try:
        result = json.loads(run("gh", "pr", *args, "--json", FIELDS, cwd=cwd))
    except subprocess.CalledProcessError:
        # Some tokens can read PRs but lack permission to read check runs.
        result = json.loads(run("gh", "pr", *args, "--json", BASIC_FIELDS, cwd=cwd))
    for pr in result if isinstance(result, list) else [result]:
        summarize_pr(pr)
    path.write_text(json.dumps(result))
    return result


def pull_requests(cwd, branch):
    if not branch or branch in ("main", "master", "HEAD"):
        return []
    remote = run("git", "remote", "get-url", "origin", cwd=cwd)
    if not re.search(r"[/@]github\.com[:/]", remote):
        return []
    return cached(f"{remote}\n{branch}", "list", "--head", branch, "--state", "all", cwd=cwd)


def pr_state(pr):
    return "Draft" if pr.get("isDraft") and pr["state"] == "OPEN" else pr["state"].title()


def session_prs(sid, cwd, branch):
    folder = session_dir(sid)
    snapshot = folder / "snapshot.json"
    try:
        previous = json.loads(snapshot.read_text())
    except ERRORS:
        previous = []
    merged = {p["url"].lower(): p for p in previous if p["state"] == "MERGED" and p.get("createdAt")}
    try:
        prs = {p["url"].lower(): p for p in pull_requests(cwd, branch)}
        missing = False
    except ERRORS:
        prs, missing = {}, True
    for record in folder.glob("*.url"):
        url = record.read_text()
        if url.lower() in prs or not PR_URL.fullmatch(url):
            continue
        if url.lower() in merged and "--refresh" not in sys.argv:
            prs[url.lower()] = merged[url.lower()]
            continue
        try:
            prs[url.lower()] = cached(url, "view", url)
        except ERRORS:
            prs[url.lower()] = dict(url=url, number=url.split("/")[-1], state="?", title="Unavailable")
    ordered = sorted(prs.values(), key=lambda p: p.get("createdAt", ""), reverse=True)
    pending = folder / f"snapshot-{os.getpid()}.tmp"
    pending.write_text(json.dumps(ordered))
    pending.replace(snapshot)
    if BLOCK and previous != ordered:
        try:
            run("rex", "do", "-s", sid, str(HERE.with_name("session-index.lua")), "badges=" + sid)
        except ERRORS:
            pass  # The regular index also reads the snapshot on the next Rex event.
    failure = folder / "lookup-failed"
    if missing:
        failure.touch()
    else:
        failure.unlink(missing_ok=True)
    if not prs:
        return "PR ?" if missing else "—"
    return pr_summary(prs, missing)


def pr_summary(prs, missing=False):
    if len(prs) == 1:
        pr = next(iter(prs.values()))
        summary = f"#{pr['number']} {pr_state(pr)}"
    else:
        states = [pr_state(pr) for pr in prs.values()]
        summary = "  ".join(f"{states.count(s)} {s}" for s in
                            ("Open", "Draft", "Merged", "Closed", "?") if s in states)
    live = [p for p in prs.values() if p.get("state") == "OPEN" and checks_label(p)]
    if live:
        focus = max(live, key=lambda p: bool(p.get("attention")))
        number = f"#{focus['number']} " if len(prs) > 1 else ""
        summary += "  " + number + checks_label(focus)
    elif len(prs) > 1:
        latest = max(prs.values(), key=lambda p: p.get("createdAt", ""))
        if latest.get("createdAt"):
            summary += f"  latest #{latest['number']}"
    return summary + ("  PR ?" if missing else "")


def open_pr(sid):
    prs = json.loads((session_dir(sid) / "snapshot.json").read_text())
    if not prs:
        input("No PRs found. Enter to return.")
        return
    lines = []
    for pr in prs:
        repo = "/".join(pr["url"].split("/")[3:5])
        title = re.sub(r"[\x00-\x1f]", " ", pr["title"])
        lines.append(f"{pr_state(pr):7} {repo}#{pr['number']}  {checks_label(pr)}  {title}")
    result = subprocess.run(["fzf", "--layout=reverse", "--prompt=Open PR › ", "--no-sort"],
                            text=True, input="\n".join(lines), stdout=subprocess.PIPE)
    if not result.returncode:
        url = prs[lines.index(result.stdout.rstrip("\n"))]["url"]
        if PR_URL.fullmatch(url):
            subprocess.run(["gh", "pr", "view", url, "--web"], check=True)


def elapsed_time(stamp):
    age = max(0, int(time.time() - stamp))
    elapsed = ""
    if stamp:
        for unit, seconds in (("d", 86400), ("h", 3600), ("m", 60), ("s", 1)):
            if age >= seconds or seconds == 1:
                elapsed = f"{age // seconds}{unit}"
                break
    return elapsed


def describe(session):
    sid = session["session_id"]
    try:
        panes = json.loads(run("rex", "do", "-s", sid, str(HERE.with_suffix(".lua")),
                               "sid=" + sid, "exclude=" + BLOCK, "--json"))
    except (OSError, subprocess.SubprocessError, ValueError):
        panes = []
    state, stamp, pane = agent(panes)
    label = re.sub(r"[\x00-\x1f]", " ", session["label"])
    label = re.sub(r"  ⟦.*?⟧$", "", label)
    cwd = pane.get("cwd")
    branch = None
    if cwd:
        try:
            branch = run("git", "branch", "--show-current", cwd=cwd)
            if branch:
                common = run("git", "rev-parse", "--path-format=absolute", "--git-common-dir", cwd=cwd)
                project = Path(common).parent.name
                if not label.endswith("· 🚀") and "/" not in label and Path.home() / ".worktrees" in Path(cwd).parents:
                    label = re.sub(r"^(\d+ · )?", lambda m: (m[1] or "") + project + "/", label, count=1)
        except (OSError, subprocess.SubprocessError, ValueError):
            pass
    prs = session_prs(sid, cwd, branch)
    elapsed = elapsed_time(stamp)
    title, color = STATES[state]
    summary = f"\033[38;5;{color}m● {title:11}\033[0m {elapsed:>5}   {prs:<16}  {label}"
    # Longest waits first, most recent activity first for everything else.
    order = stamp if state in ("blocked", "error") else -stamp
    return list(STATES).index(state), order, "\t".join([sid, pane.get("id", "-"), summary])


def needs_refresh(sid):
    folder = session_dir(sid)
    try:
        prs = json.loads((folder / "snapshot.json").read_text())
    except ERRORS:
        prs = []
    if any(p["state"] in ("OPEN", "?") for p in prs):
        return True
    # A new hook record can arrive after the last open PR was merged.
    known = {p["url"].lower() for p in prs}
    return any(f.read_text().lower() not in known for f in folder.glob("*.url"))


def rows():
    sessions = json.loads(run("rex", "ls", "--json"))["sessions"]
    if "--open-only" in sys.argv:
        sessions = [s for s in sessions if needs_refresh(s["session_id"])]
    with ThreadPoolExecutor(max_workers=8) as pool:
        for _, _, row in sorted(pool.map(describe, sessions), key=lambda r: r[:2]):
            print(row)


def jump(sid, block="-", window=None):
    clients = json.loads(run("rex", "client", "ls", "-s", BLOCK, "--json"))["clients"]
    apps = [c["client_id"] for c in clients if c.get("info", {}).get("kind") == "app"]
    client = os.getenv("REX_CLIENT") or (apps[0] if len(apps) == 1 else None)
    if not client:
        raise RuntimeError("Cannot identify a single Rex app for this session")
    command = ["rex", "-C", client, "do", "session.select", "session_id=" + sid]
    if window:
        command.append("window_id=" + window)
    subprocess.run(command, check=True)
    if block != "-":
        subprocess.run(["rex", "focus", "-s", sid, block], check=True)
        subprocess.run(["rex", "do", "-s", sid, str(HERE.with_suffix(".lua")),
                        "visit=" + sid, "block=" + block], stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    if "--post-tool" in sys.argv:
        if BLOCK:
            post_tool(json.load(sys.stdin))
    elif "--open" in sys.argv:
        open_pr(sys.argv[2])
    elif "--track" in sys.argv:
        track(sys.argv[2:])
    elif "--rows" in sys.argv:
        rows()
    else:
        os.execv(sys.executable, [sys.executable, "-B", str(HERE.with_name("home.py")), "--attention"])
