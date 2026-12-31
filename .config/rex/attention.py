"""Floating Rex session picker. Run with --rows for a noninteractive snapshot."""
import fcntl
import json
import os
import re
import subprocess
import sys
import termios
import time
import tty
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from hashlib import sha256
from pathlib import Path

import projects
import rex_core

HERE = Path(__file__).resolve()
BLOCK = os.getenv("REX_BLOCK", "")
STATES = {
    "blocked": ("Needs input", 214), "error": ("Error", 203),
    "done": ("New result", 114), "working": ("Working", 111),
    "idle": ("Idle", 245), "shell": ("Shell", 245), "unknown": ("Unknown", 245),
}


# Each row names a glyph and the glyphs allowed after it on a managed tab.
# Includes old labels so the index can migrate them without touching manual names.
_ICON_ROWS = [line.split() for line in HERE.with_name("status-icons.txt").read_text().splitlines()]
ICONS = {key: glyph for key, glyph, *_ in _ICON_ROWS}
TAB_PREFIXES = {""} | {glyph + " " for key, glyph, *_ in _ICON_ROWS if key != "closed"} | {
    glyph + " " + ICONS[other] + " " for _, glyph, *following in _ICON_ROWS for other in following
}
PR_COLORS = {"ready": 5, "blocked": 3, "draft": 0, "merged": 6, "closed": 2, "unknown": 2}


def pr_status(pr, stale=False):
    status = _pr_status(pr, stale)
    return "blocked" if status == "calculating" else status


def _pr_status(pr, stale=False):
    """Classify structured evidence only. A missing check result cannot certify readiness."""
    if rex_core.enabled:
        return rex_core.call("pulls", op="status", pr=pr, stale=stale)
    if stale or pr.get("stale") or pr.get("incomplete"):
        return "unknown"
    state = pr.get("state")
    if state != "OPEN":
        return {"MERGED": "merged", "CLOSED": "closed"}.get(state, "unknown")
    if pr.get("isDraft"):
        return "draft"
    merge = pr.get("mergeStateStatus")
    if (pr.get("attention") or pr.get("mergeable") == "CONFLICTING"
            or merge in ("BLOCKED", "BEHIND", "DIRTY", "UNSTABLE", "HAS_HOOKS")
            or pr.get("reviewDecision") in ("CHANGES_REQUESTED", "REVIEW_REQUIRED")
            or pr.get("reviewPending") or pr.get("checksState") in ("FAILED", "PENDING")):
        return "blocked"
    if (pr.get("checksState") == "PASSED" and pr.get("reviewPending") is False
            and pr.get("isDraft") is False):
        mergeable = pr.get("mergeable")
        if merge == "CLEAN" and mergeable == "MERGEABLE":
            return "ready"
        # GitHub returns explicit UNKNOWN values while recalculating after a push.
        if merge and mergeable and "UNKNOWN" in (merge, mergeable):
            return "calculating"
    return "unknown"


def pr_icon(pr, stale=False):
    return ICONS.get(pr_status(pr, stale), "")


def aggregate_status(prs, stale=False):
    if rex_core.enabled:
        return rex_core.call("pulls", op="aggregate", prs=list(prs), stale=stale)
    statuses = {pr_status(pr, stale) for pr in prs}
    if "unknown" not in statuses:
        for status in ("blocked", "draft", "ready"):
            if status in statuses:
                return status
        if statuses == {"merged"}:
            return "merged"
    return "unknown"


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=6,
                                   stderr=subprocess.DEVNULL).strip()


def agent(panes):
    pane = next((p for p in panes if p.get("selected")), {})
    stamp = pane.get("updated_at")
    updated = datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp() if stamp else 0
    return pane.get("state", "unknown"), updated, pane


PR_URL = re.compile(r"https://github\.com/[\w.-]+/[\w.-]+/pull/[0-9]+")
ERRORS = (OSError, subprocess.SubprocessError, ValueError)


def session_dir(sid):
    if not re.fullmatch(r"(?:session|task|tab):[\w-]+", sid):
        raise ValueError("Invalid Rex session")
    folder = Path.home() / ".local/state/rex-attention" / sid
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    return folder


def tab_id(identity):
    return "tab:" + identity["window_id"].split(":")[-1]


def track(urls):
    if not BLOCK or not urls:
        return
    identity = json.loads(run("rex", "whoami", "--json"))
    if identity.get("block_id") != BLOCK:
        return
    scope = projects.scope(identity)
    folders = [session_dir(scope)]
    # Keep the dashboard's session history while isolating ordinary tabs.
    if scope == identity["session_id"] and identity.get("window_id"):
        folders.append(session_dir(tab_id(identity)))
    for url in urls:
        if PR_URL.fullmatch(url):
            # One record per URL so simultaneous creates cannot overwrite one another.
            key = sha256(url.lower().encode()).hexdigest()
            for folder in folders:
                (folder / (key + ".url")).write_text(url)
    if scope.startswith("task:") and sync_pending(scope):
        refresh_badges(identity["session_id"])


def refresh_badges(sid):
    try:
        run("rex", "do", "-s", sid, str(HERE.with_name("session-index.lua")), "badges=" + sid)
    except ERRORS:
        pass  # The regular index also reads the snapshot on the next Rex event.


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
    if rex_core.enabled:
        result = rex_core.call("pulls", op="summarize", pr=pr)
        pr.clear()
        pr.update(result)
        return pr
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
    pr["checksState"] = ("UNKNOWN" if checks is None else "FAILED" if failed
                         else "PENDING" if complete < len(states) else "PASSED")
    # Keep the evidence separate from the text used in the picker.
    if requests is not None and reviews is not None:
        pr["reviewPending"] = bool(requests or decision in ("REVIEW_REQUIRED", "CHANGES_REQUESTED")
                                   or not decision and "CHANGES_REQUESTED" in opinions)
    pr.update(ci=ci, review=review, attention=bool(failed or review == "Changes requested"))
    pr["readyToMerge"] = pr_status(pr) == "ready"
    return pr


def checks_label(pr):
    return "  ".join(pr[k] for k in ("ci", "review") if pr.get(k))


# A key is (owner/repo, branch name or integer PR number). Only request the
# fields used by the dashboard, never review bodies or individual check logs.
BATCH_SIZE = 8
BASIC_FIELDS = "number state isDraft title url baseRefName headRefName createdAt mergedAt closedAt"
PR_FIELDS = BASIC_FIELDS + """
  reviewDecision mergeable mergeStateStatus
  latestReviews(first:100) { nodes { state } }
  reviewRequests(first:1) { totalCount }
  commits(last:1) { nodes { commit { statusCheckRollup {
    contexts(first:100) { totalCount nodes {
      ... on CheckRun { status conclusion }
      ... on StatusContext { state }
    } }
  } } } }
"""


def query_for(keys):
    if rex_core.enabled:
        return rex_core.call("github", op="query", keys=keys, details=PR_FIELDS, basic=BASIC_FIELDS)
    fields = []
    for i, (repo, ref) in enumerate(keys):
        owner, name = repo.split("/")
        if isinstance(ref, int):
            selection = f"pullRequest(number:{ref}) {{ {PR_FIELDS} }}"
        else:
            selection = (f"pullRequests(first:30,headRefName:{json.dumps(ref)},"
                         "orderBy:{field:CREATED_AT,direction:DESC}) { nodes { " + BASIC_FIELDS + " } }")
        fields.append(f"r{i}:repository(owner:{json.dumps(owner)},name:{json.dumps(name)}) "
                      + "{ result:" + selection + " }")
    return "query { rateLimit { cost remaining resetAt } " + " ".join(fields) + " }"


def parse_pr(pr):
    pr["latestReviews"] = (pr.pop("latestReviews", None) or {}).get("nodes")
    pr["reviewRequests"] = (pr.pop("reviewRequests", None) or {}).get("totalCount")
    commits = (pr.pop("commits", None) or {}).get("nodes") or []
    if commits:
        rollup = commits[0]["commit"].get("statusCheckRollup")
        contexts = (rollup or {}).get("contexts") or {}
        checks = contexts.get("nodes") or []
        if contexts.get("totalCount", 0) > len(checks):
            # Don't claim success when not all checks fit in the response.
            checks = [*checks, {}]
        pr["statusCheckRollup"] = checks
    return summarize_pr(pr)


def github_batch(keys, pause):
    proc = subprocess.run(["gh", "api", "--hostname", "github.com", "graphql", "--input", "-"],
                          input=json.dumps({"query": query_for(keys)}), text=True,
                          capture_output=True, timeout=20)
    payload = json.loads(proc.stdout or "{}")
    data = payload.get("data") or {}
    quota = data.get("rateLimit") or {}
    errors = payload.get("errors") or []
    low = quota.get("remaining", 100) < 50
    if low or re.search(r"rate[ _-]?limit", proc.stderr + str(errors), re.I):
        until = time.time() + 300
        if low and quota.get("resetAt"):
            until = datetime.fromisoformat(quota["resetAt"].replace("Z", "+00:00")).timestamp()
        pause.write_text(str(until))
    elif proc.returncode and not data:
        pause.write_text(str(time.time() + 60))
    if rex_core.enabled:
        batch = rex_core.call("github", op="batch", keys=keys, data=data, errors=errors)
        return {key: result for key, result in zip(keys, batch) if result is not None}
    results = {}
    for i, key in enumerate(keys):
        item = (data.get(f"r{i}") or {}).get("result")
        if item is None:
            continue
        nodes = [item] if isinstance(key[1], int) else item.get("nodes")
        if nodes is None:
            continue
        if not isinstance(key[1], int):
            results[key] = [pr for pr in nodes if pr]
            continue
        results[key] = [parse_pr(pr) for pr in nodes if pr]
        # Partial GraphQL responses may omit protected check data.
        if any((e.get("path") or [None])[0] == f"r{i}" for e in errors):
            for pr in results[key]:
                pr["incomplete"] = True
                pr["readyToMerge"] = False
                if pr.get("ci") == "No checks":
                    pr["ci"] = "CI ?"
    return results


def lookup(keys, cache, force):
    results, pending = {}, {}
    for key in dict.fromkeys(keys):
        # Older queries can lack the merge and review evidence needed for badges.
        fields = PR_FIELDS if isinstance(key[1], int) else BASIC_FIELDS
        path = cache / sha256(json.dumps((key, fields)).encode()).hexdigest()
        try:
            if not force and time.time() - path.stat().st_mtime < 60:
                cached = json.loads(path.read_text())
                if cached is not None:
                    results[key] = cached
                continue
        except ERRORS:
            pass
        pending[key] = path
    pause = cache / "retry-after"
    fresh = fetch_batches(list(pending), pause)
    # A base push can invalidate a whole batch at once. Give GitHub one
    # chance to finish before caching or publishing any intermediate yellow.
    retry = [key for key, prs in fresh.items()
             if prs and any(_pr_status(p) == "calculating" for p in prs)]
    if retry:
        # A failed or rate-limited recheck leaves the snapshot stale.
        checked = fetch_batches(retry, pause, delay=2)
        fresh.update((key, checked.get(key)) for key in retry)
    for key, prs in fresh.items():
        tmp = pending[key].with_suffix(".tmp")
        tmp.write_text(json.dumps(prs))
        tmp.replace(pending[key])
        if prs is not None:
            results[key] = prs
    return results


def fetch_batches(todo, pause, delay=0):
    results = {}
    for start in range(0, len(todo), BATCH_SIZE):
        try:
            if time.time() < float(pause.read_text()):
                break
        except (FileNotFoundError, ValueError):
            pass
        try:
            if delay and start == 0:
                time.sleep(delay)
            batch = github_batch(todo[start:start+BATCH_SIZE], pause)
        except ERRORS:
            pause.write_text(str(time.time() + 60))
            break
        for key in todo[start:start+BATCH_SIZE]:
            # Cache failed aliases too, avoiding immediate retries.
            results[key] = batch.get(key)
    return results


def branch_key(cwd, branch):
    if not branch or branch in ("main", "master", "HEAD"):
        return None
    repo = github_repo(cwd)
    return (repo, branch) if repo else None


def github_repo(cwd):
    remote = run("git", "remote", "get-url", "origin", cwd=cwd)
    match = re.search(r"[/@]github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$", remote, re.I)
    return match[1].lower() if match else None


def pr_state(pr):
    return "Draft" if pr.get("isDraft") and pr["state"] == "OPEN" else pr["state"].title()


def read_snapshot(sid):
    folder = session_dir(sid)
    try:
        data = json.loads((folder / "snapshot.json").read_text())
    except FileNotFoundError:
        return {"prs": [], "stale": False}
    except ERRORS:
        return {"prs": [], "stale": True}
    if isinstance(data, list):  # Previous installs used a separate failure marker.
        return {"prs": data, "stale": (folder / "lookup-failed").exists()}
    if not isinstance(data, dict) or not isinstance(data.get("prs"), list) or "stale" not in data:
        return {"prs": [], "stale": True}
    return data


def plan(sid, cwd, branch, unknown=False):
    try:
        key = False if unknown else branch_key(cwd, branch)
    except ERRORS:
        key = False
    return dict(sid=sid, key=key)


def load_history(p):
    # Read after taking the lock so a queued refresh cannot restore older data.
    snapshot = read_snapshot(p["sid"])
    # A project task can change branches or outlive its checkout.
    tracked = {pr["url"].lower() for pr in snapshot["prs"]
               if p["sid"].startswith("task:") and PR_URL.fullmatch(pr["url"])}
    for record in session_dir(p["sid"]).glob("*.url"):
        url = record.read_text()
        if PR_URL.fullmatch(url):
            tracked.add(url.lower())
    return dict(p, previous=snapshot["prs"], tracked=tracked, snapshot=snapshot)


def pr_history(key):
    """Read local history including tracked URLs that have no snapshot entry yet."""
    history = load_history({"sid": key})
    snapshot = history["snapshot"]
    known = {pr["url"].lower(): pr for pr in snapshot["prs"]}
    for url in sorted(history["tracked"] - known.keys()):
        known[url] = dict(url=url, number=url.split("/")[-1], state="?", title="Awaiting refresh")
    return dict(snapshot, prs=list(known.values()))


def sync_pending(sid):
    # Lua can check one file without spawning a process to enumerate URLs.
    # Serialize only local reads and marker updates, never GitHub lookups.
    folder = session_dir(sid)
    marker = folder / "pending"
    with (folder / "pending.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        history = load_history({"sid": sid})
        known = {pr["url"].lower() for pr in history["previous"]}
        if history["tracked"] - known:
            marker.touch()
            return True
        marker.unlink(missing_ok=True)
        return False


def refresh_plans(plans):
    # Share a lock and cache across Home, the floating dashboard and PR pickers.
    cache = Path.home() / ".cache/rex-attention/graphql"
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (cache / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        plans = [load_history(p) for p in plans]
        force = "--refresh" in sys.argv
        branches = lookup((p["key"] for p in plans if p["key"]), cache, force)
        known = {pr["url"].lower(): pr for prs in branches.values() for pr in prs}
        for p in plans:
            for pr in p["previous"]:
                if pr["state"] == "MERGED" and pr.get("createdAt"):
                    known.setdefault(pr["url"].lower(), pr)
        # Fetch expensive checks and reviews only for open or undiscovered PRs.
        wanted = {url for url, pr in known.items() if pr["state"] == "OPEN"}
        wanted.update(url for p in plans for url in p["tracked"] if url not in known)
        keys = {}
        for url in sorted(wanted):
            parts = url.split("/")
            keys[url] = ("/".join(parts[3:5]), int(parts[-1]))
        details = lookup(keys.values(), cache, force)
        for url, key in keys.items():
            if details.get(key):
                known[url] = details[key][0]
            else:
                known.pop(url, None)
        return [save_snapshot(p, branches, known) for p in plans]


def save_snapshot(p, branches, known):
    sid, key, previous = p["sid"], p["key"], p["previous"]
    folder = session_dir(sid)
    snapshot = folder / "snapshot.json"
    missing = key is not None and key not in branches
    now = time.time()
    before = p["snapshot"]
    if rex_core.enabled:
        result = rex_core.call("pulls", op="snapshot", previous=previous, found=branches.get(key, []),
                               tracked=list(p["tracked"]), known=known, missing=missing,
                               now=now, refreshed=before.get("refreshed_at"))
        payload, summary = result["snapshot"], result["summary"]
    else:
        payload, summary = legacy_snapshot(p, branches, known, missing, now)
    pending = folder / f"snapshot-{os.getpid()}.tmp"
    pending.write_text(json.dumps(payload))
    ordered, missing = payload["prs"], payload["stale"]
    pending.replace(snapshot)
    if sid.startswith("task:"):
        sync_pending(sid)
    elif BLOCK and sid.startswith("session:") and (previous != ordered or missing != before["stale"]):
        refresh_badges(sid)
    return summary


def legacy_snapshot(p, branches, known, missing, now):
    key, previous, before = p["key"], p["previous"], p["snapshot"]
    prior = {pr["url"].lower(): pr for pr in previous}
    found = {pr["url"].lower(): pr for pr in branches.get(key, [])}
    urls = p["tracked"] | (prior.keys() if missing else found.keys())
    prs = {}
    for url in sorted(urls):
        if url in known:
            prs[url] = known[url]
        elif url in prior or url in found:
            prs[url], missing = prior.get(url) or found[url], True
        else:
            missing = True
            prs[url] = dict(url=url, number=url.split("/")[-1], state="?", title="Unavailable")
    ordered = sorted(prs.values(), key=lambda p: p.get("createdAt", ""), reverse=True)
    ordered = [dict(pr, status=pr_status(pr, missing)) for pr in ordered]
    payload = dict(prs=ordered, status=aggregate_status(ordered, missing), stale=missing,
                   attempted_at=now, refreshed_at=before.get("refreshed_at") if missing else now)
    return payload, pr_summary(prs, missing) if prs else ("PR ?" if missing else "—")


def session_prs(sid, cwd, branch):
    return refresh_plans([plan(sid, cwd, branch)])[0]


def pr_summary(prs, missing=False):
    if rex_core.enabled:
        return rex_core.call("pulls", op="summary", prs=list(prs.values()), missing=missing)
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
    return ("Stale · " if missing else "") + summary


def project_snapshot(project):
    """Combine task caches, keeping one entry per URL and all owners."""
    if rex_core.enabled:
        tasks = [dict(name=t["name"], owner=t.get("tab") or t["name"], snapshot=pr_history(projects.cache_id(t)))
                 for t in project["tasks"] if t.get("root") or t.get("finished")]
        return rex_core.call("github", op="project", tasks=tasks)
    entries = {}
    stale = False
    for task in project["tasks"]:
        if not task.get("root") and not task.get("finished"):
            continue
        snapshot = pr_history(projects.cache_id(task))
        stale |= snapshot["stale"]
        for pr in snapshot["prs"]:
            url = pr["url"].lower()
            old = entries.get(url)
            owners = old["owners"] if old else []
            tasks = old["tasks"] if old else []
            tasks.append(task["name"])
            owners.append(task.get("tab") or task["name"])
            stamp = snapshot.get("refreshed_at") or 0
            rank = (pr["state"] != "?", not snapshot["stale"], stamp)
            if not old or rank > old["rank"]:
                entries[url] = dict(pr, owners=owners, tasks=tasks, rank=rank, stale=snapshot["stale"])
    prs = sorted(entries.values(), key=lambda pr: pr.get("createdAt", ""), reverse=True)
    prs.sort(key=lambda pr: pr["state"] in ("MERGED", "CLOSED"))
    return dict(prs=prs, stale=stale)


def open_pr(sid, project=None):
    snapshot = project_snapshot(project) if project else read_snapshot(sid)
    if not snapshot["prs"]:
        raise ValueError("No cached PRs. Refresh checks and try again.")
    pick_pr(snapshot["prs"], snapshot["stale"])


def browse_pr(url):
    if PR_URL.fullmatch(url):
        subprocess.run(["gh", "pr", "view", url, "--web"], check=True)


def pick_pr(prs, stale):
    lines = []
    for pr in prs:
        repo = "/".join(pr["url"].split("/")[3:5])
        owners = ", ".join(pr.get("owners", []))
        title = re.sub(r"[\x00-\x1f]", " ", pr["title"] + (" · " + owners if owners else ""))
        lines.append(f"{pr_state(pr):7} {repo}#{pr['number']}  {checks_label(pr)}  {title}")
    prompt = "Stale · Open PR › " if stale else "Open PR › "
    result = subprocess.run(["fzf", "--layout=reverse", "--prompt", prompt, "--no-sort"],
                            text=True, input="\n".join(lines), stdout=subprocess.PIPE)
    if not result.returncode:
        url = prs[lines.index(result.stdout.rstrip("\n"))]["url"]
        browse_pr(url)


def dismiss_pr_message(error):
    if not sys.stdin.isatty():
        print(error, file=sys.stderr)
        return
    fd = sys.stdin.fileno()
    original = termios.tcgetattr(fd)
    try:
        tty.setcbreak(fd, termios.TCSANOW)
        print(f"{error} Press Esc or Enter to close.", flush=True)
        while os.read(fd, 1) not in (b"", b"\x1b", b"\r", b"\n"):
            pass
    finally:
        termios.tcsetattr(fd, termios.TCSAFLUSH, original)


def tab_prs(latest):
    identity = json.loads(run("rex", "whoami", "--json"))
    project = projects.lookup(projects.read(), identity["session_id"])
    task = project and projects.by_window(project, identity["window_id"])
    print("Checking open PRs…", flush=True)
    if project and project.get("overview") == identity["window_id"]:
        plans = task_plans(dict(project=project))
        refresh_plans([request for request, _ in plans])
        snapshot = project_snapshot(project)
    else:
        if project and (not task or not task.get("root") or task.get("finished")):
            raise ValueError("Switch to a project task or Overview to view PRs.")
        key = projects.cache_id(task) if task else tab_id(identity)
        cwd = task["root"] if task else os.getcwd()
        try:
            branch = run("git", "branch", "--show-current", cwd=cwd)
        except ERRORS:
            branch = None
        refresh_plans([plan(key, cwd, branch, unknown=branch is None)])
        snapshot = read_snapshot(key)
    prs = [pr for pr in snapshot["prs"] if pr["state"] == "OPEN"]
    if not prs:
        raise ValueError("Could not verify open PRs." if snapshot["stale"] else "No open PRs here.")
    if latest and not snapshot["stale"]:
        browse_pr(prs[0]["url"])  # Snapshots are newest first.
    else:
        pick_pr(prs, snapshot["stale"])


def elapsed_time(stamp):
    age = max(0, int(time.time() - stamp))
    elapsed = ""
    if stamp:
        for unit, seconds in (("d", 86400), ("h", 3600), ("m", 60), ("s", 1)):
            if age >= seconds or seconds == 1:
                elapsed = f"{age // seconds}{unit}"
                break
    return elapsed


def inspect_session(session):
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
    return plan(sid, cwd, branch, unknown=branch is None), (sid, pane, label, state, stamp)


def describe(session):
    request, info = inspect_session(session)
    return format_row(info, refresh_plans([request])[0])


def format_row(info, prs):
    sid, pane, label, state, stamp = info
    elapsed = elapsed_time(stamp)
    title, color = STATES[state]
    summary = f"\033[38;5;{color}m● {title:11}\033[0m {elapsed:>5}   {prs:<16}  {label}"
    # Longest waits first, most recent activity first for everything else.
    order = stamp if state in ("blocked", "error") else -stamp
    return list(STATES).index(state), order, "\t".join([sid, pane.get("id", "-"), summary])


def needs_refresh(sid):
    folder = session_dir(sid)
    snapshot = read_snapshot(sid)
    if snapshot["stale"]:
        return True
    prs = snapshot["prs"]
    if any(p["state"] in ("OPEN", "?") for p in prs):
        return True
    # A new hook record can arrive after the last open PR was merged.
    known = {p["url"].lower() for p in prs}
    return any(f.read_text().lower() not in known for f in folder.glob("*.url"))


def task_plans(session):
    p = session.get("project")
    if not p:
        return [inspect_session(session)]
    result = []
    for t in p["tasks"]:
        key = projects.cache_id(t)
        if t.get("finished"):
            # Refresh tracked URLs without probing a removed or reused directory.
            if needs_refresh(key):
                result.append((plan(key, None, None), (p["sid"], {}, t["name"], "unknown", 0)))
            continue
        if not t.get("root"):
            continue
        if "--open-only" in sys.argv and not needs_refresh(key):
            continue
        try:
            branch = run("git", "branch", "--show-current", cwd=t["root"])
        except ERRORS:
            branch = None
        result.append((plan(key, t["root"], branch, unknown=not branch),
                       (p["sid"], {}, p["name"] + "/" + t["name"], "unknown", 0)))
    return result


def rows():
    sessions = json.loads(run("rex", "ls", "--json"))["sessions"]
    if "--project-session" in sys.argv:
        sid = sys.argv[sys.argv.index("--project-session")+1]
        sessions = [s for s in sessions if s["session_id"] == sid]
    data = projects.read()
    for s in sessions:
        s["project"] = projects.lookup(data, s["session_id"])
    if "--open-only" in sys.argv:
        sessions = [s for s in sessions if s["project"] or needs_refresh(s["session_id"])]
    with ThreadPoolExecutor(max_workers=8) as pool:
        inspected = [item for batch in pool.map(task_plans, sessions) for item in batch]
    summaries = refresh_plans([request for request, _ in inspected])
    for session in sessions:
        if session["project"] and BLOCK:
            refresh_badges(session["session_id"])
    for _, _, row in sorted(format_row(info, summary) for (_, info), summary in zip(inspected, summaries)):
        print(row)


def app_client():
    clients = json.loads(run("rex", "client", "ls", "-s", BLOCK, "--json"))["clients"]
    apps = [c["client_id"] for c in clients if c.get("info", {}).get("kind") == "app"]
    client = os.getenv("REX_CLIENT") or (apps[0] if len(apps) == 1 else None)
    if not client:
        raise RuntimeError("Cannot identify a single Rex app for this session")
    return client


def jump(sid, block="-", window=None):
    command = ["rex", "-C", app_client(), "do", "session.select", "session_id=" + sid]
    if window:
        command.append("window_id=" + window)
    subprocess.run(command, check=True)
    if block != "-":
        subprocess.run(["rex", "focus", "-s", sid, block], check=True)
        visit_block(sid, block, window)


def visit_block(sid, block, window=None):
    if block and block != "-":
        visit = ["rex", "do", "-s", sid, str(HERE.with_suffix(".lua")), "visit=" + sid, "block=" + block]
        if window:
            visit.append("window=" + window)
        subprocess.run(visit, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    if "--post-tool" in sys.argv:
        if BLOCK:
            post_tool(json.load(sys.stdin))
    elif len(sys.argv) == 2 and sys.argv[1] in ("--latest-pr", "--tab-prs"):
        try:
            tab_prs(sys.argv[1] == "--latest-pr")
        except ERRORS as error:
            dismiss_pr_message(error)
    elif "--open" in sys.argv:
        open_pr(sys.argv[2])
    elif "--track" in sys.argv:
        track(sys.argv[2:])
    elif "--rows" in sys.argv:
        rows()
    else:
        os.execv(sys.executable, [sys.executable, "-B", str(HERE.with_name("home.py")), "--attention"])
