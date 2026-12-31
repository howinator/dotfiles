"""Reopen a completed review without starting another worker or project task."""
import fcntl
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import agents
import attention as att
import project_cli as cli
import project_lead as roles
import project_reviews as reviews
import projects as db


def verify_fork(job):
    thread = job.get("thread") or ""
    parent = job["agent"]["thread"]
    if not re.fullmatch(agents.UUID, thread) or thread == parent:
        raise ValueError("No independent reviewer thread. Press i for the report.")
    paths = list((agents.CODEX / "sessions").glob(f"*/*/*/rollout-*-{thread}.jsonl"))
    try:
        path, = paths
        with path.open("rb") as stream:
            meta = json.loads(stream.readline())["payload"]
        if meta["id"] != thread or meta["forked_from_id"] != parent:
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError):
        raise ValueError(f"Reviewer thread missing or unverifiable ({thread[:8]}). Report retained.") from None
    return path


def require_idle(job):
    thread = job["thread"]
    # A cancelled or expired supervisor can leave a live Codex process.
    lock = agents.CODEX / "thread-writer-locks" / (thread + ".lock")
    try:
        with lock.open("rb") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except FileNotFoundError:
        pass
    except BlockingIOError:
        raise ValueError("Reviewer thread in use. Wait for its writer to exit.") from None


def reviewer_block(sid, window, path):
    panes = [pane for pane in roles.snapshot(sid) if pane["window"] == window
             and pane.get("codex") and pane.get("pid")]
    writers = agents.writers({pane["pid"] for pane in panes}, reviewer_path=path) if panes else {}
    matches = [pane["id"] for pane in panes if (writer := writers.get(pane["pid"]))
               and writer.path == path and not writer.side_chat]
    if len(matches) != 1:
        raise ValueError("Reviewer pane unavailable or switching threads. Check the saved tab and retry.")
    return matches[0]


def checkout(project, job, directory):
    head = job["head"]
    if not re.fullmatch("[0-9a-f]{40}", head) or not att.PR_URL.fullmatch(job["url"]):
        raise ValueError("Invalid reviewed revision or PR URL")
    root = directory / "checkout"
    if not root.exists():
        # Fetch the object itself. The branch and pull ref may have moved or disappeared.
        with tempfile.TemporaryDirectory(dir=directory) as tmp:
            repo = Path(tmp) / "repo"
            cli.git(tmp, "init", "-q", str(repo))
            sources = {t["repo"] for t in project["tasks"] if t["id"] in job["owners"]}
            for source in [*sorted(sources), job["url"].split("/pull/")[0] + ".git"]:
                try:
                    subprocess.run(["git", "-c", "credential.helper=", "-c",
                                    "credential.helper=!gh auth git-credential", "fetch",
                                    "--no-tags", "--", source, head], cwd=repo, check=True,
                                   timeout=60, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, env=dict(os.environ, GIT_TERMINAL_PROMPT="0"))
                    break
                except subprocess.SubprocessError:
                    continue
            else:
                raise ValueError(f"Reviewed revision unavailable ({head[:12]}). Check local Git and GitHub access.")
            cli.git(repo, "checkout", "-q", "--detach", head)
            repo.rename(root)
    validate_checkout(root, head)
    return root


def validate_checkout(root, head):
    if not root.is_dir():
        raise ValueError("Reviewer checkout missing. Close the reviewer tab before reopening chat.")
    if (root.is_symlink() or not (root / ".git").is_dir() or (root / ".git").is_symlink()
            or cli.git(root, "rev-parse", "HEAD") != head or cli.git(root, "branch", "--show-current")
            or cli.git(root, "status", "--porcelain", "--untracked-files=normal")):
        raise ValueError(f"Reviewer checkout changed. Restore {root} to detached {head[:12]}.")


def open_chat(pid, key, client):
    job = db.read()[pid]["reviews"][key]
    if job["state"] in reviews.ACTIVE:
        raise ValueError(reviews.describe(job) + " · Press c when finished")
    if not job.get("summary"):
        raise ValueError("No completed reviewer conversation. Press i for the report.")
    if not client:
        raise ValueError("No initiating device. Reload Overview bindings and retry.")
    directory = db.ROOT / pid / "review-chats" / key
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    # Serialize launches without holding the project registry during Git I/O.
    with (directory / "launch.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        current = db.read()[pid]
        sid = current["sid"]
        window = current["reviews"][key].get("chat_window")
        path = verify_fork(job)
        block = None
        if window and window in cli.windows(sid):
            block = reviewer_block(sid, window, path)
            # Never recreate a directory underneath a running reviewer.
            validate_checkout(directory / "checkout", job["head"])
        else:
            require_idle(job)
            root = checkout(current, job, directory)
            verify_fork(job)
            require_idle(job)
            label = f"Reviewer #{job['url'].split('/')[-1]} · {job['head'][:8]}"
            # The interactive zsh wrapper would add a second --no-daemon.
            result = cli.rex("window", "new", "-s", sid, label, "--focus=false", "--json",
                             "-c", str(root), "--shell=none", "--", "/bin/zsh", "-lic",
                             'exec command codex "$@"', "rex-reviewer", "--no-daemon",
                             "resume", "--include-non-interactive", "-C", str(root),
                             "-s", "read-only", "-a", "never", "--disable", "hooks",
                             "--disable", "apps", "--disable", "plugins", "-c",
                             'developer_instructions="Discuss this review only. No inherited permissions, merge authorization, feedback delivery or project actions."',
                             job["thread"])
            window = json.loads(result)["window_id"]
            with db.edit() as data:
                data[pid]["reviews"][key]["chat_window"] = window
    route = cli.board_client.set(client)
    try:
        cli.select_window(sid, window)
        if block:
            cli.rex("-C", client, "focus", "-s", sid, block)
    finally:
        cli.board_client.reset(route)
