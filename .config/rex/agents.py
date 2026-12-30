"""Local, embedded Codex only. Resolve live writers afresh, never cache routes."""
from collections import defaultdict
import fcntl
import json
import os
from pathlib import Path
import re
import tempfile

import attention as att

CODEX = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex").resolve()
STATE = Path.home() / ".local/state/rex-attention/agents"
UUID = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"


def titles():
    names = {}
    with (CODEX / "session_index.jsonl").open() as rows:
        for row in rows:
            try:
                entry = json.loads(row)
                names[entry["id"]] = entry["thread_name"]
            except (ValueError, KeyError, TypeError):
                continue
    return names


def writers(pids):
    # npm launches a native child. Rex attributes terminal status to the wrapper.
    owners = {}
    for line in att.run("ps", "-axo", "pid=,ppid=,comm=").splitlines():
        fields = line.split(None, 2)
        if len(fields) == 3 and Path(fields[2]).name == "codex":
            pid, parent = map(int, fields[:2])
            if pid in pids or parent in pids:
                owners[pid] = pid if pid in pids else parent
    if not owners:
        return {}
    files = defaultdict(set)
    data = att.run("lsof", "-nP", "-Fpn", "-p", ",".join(map(str, owners)))
    for row in data.splitlines():
        if row.startswith("p"):
            owner = owners[int(row[1:])]
        elif row.startswith("n" + str(CODEX) + "/"):
            files[owner].add(Path(row[1:]))
    result = {}
    for owner, paths in files.items():
        matches = []
        for path in paths:
            match = re.fullmatch(r"rollout-.*-(" + UUID + r")\.jsonl", path.name)
            if not match or CODEX / "sessions" not in path.parents:
                continue
            thread = match[1]
            # Guardian and other subagents also hold writer locks.
            try:
                with path.open("rb") as stream:
                    meta = json.loads(stream.readline())["payload"]
                if not isinstance(meta, dict) or meta.get("id") != thread:
                    break
            except (OSError, ValueError, KeyError, TypeError):
                break
            if meta.get("source") == "cli":
                matches.append((thread, path))
        else:
            if len(matches) == 1:
                thread, path = matches[0]
                if CODEX / "thread-writer-locks" / (thread + ".lock") in paths:
                    result[owner] = (thread, path)
    return result


def binding(pid, terminal, names, live):
    thread, path = live.get(pid, (None, None))
    name = names.get(thread)
    if not isinstance(name, str) or not name or not name.isprintable():
        return
    # /new can leave the previous writer open before the new rollout exists.
    prefix, sep, _ = terminal.partition(name + " | ")
    if sep and re.fullmatch(r"(?:[⠁-⣿✓✔✅] )?", prefix):
        return dict(thread=thread, title=name, path=path)


def lock(block):
    if not re.fullmatch(r"[\w:-]+", block):
        raise ValueError("Invalid block")
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    handle = (STATE / (block + ".lock")).open("a")
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        handle.close()
        raise ValueError("Another sender is using this pane")
    return handle


def sync_label(pane):
    block, sid, name = pane["id"], pane["session_id"], pane["title"]
    with lock(block):
        last = STATE / block
        label = pane.get("label")
        if label == name or label != (last.read_text() if last.exists() else "shell"):
            return
        current = json.loads(att.run("rex", "block", "inspect", "-s", sid, block, "--json"))
        if current["block"]["label"] != label:
            return
        proc = json.loads(att.run("rex", "block", "call", "-s", sid, "-b", block, "process", "{}"))
        if (proc.get("foreground") or {}).get("pid") != pane["pid"]:
            return
        att.run("rex", "block", "rename", "-s", sid, "--", block, name)
        with tempfile.NamedTemporaryFile(mode="w", dir=STATE, delete=False) as out:
            out.write(name)
        os.replace(out.name, last)


def annotate(sessions, sync=False):
    panes = [p for s in sessions for p in s.get("panes") or [] if p.get("codex")]
    if not panes:
        return []
    live = writers({p.get("pid") for p in panes})
    names = titles()
    for pane in panes:
        info = binding(pane.get("pid"), pane.get("terminal", ""), names, live)
        if info:
            pane.update(info)
            if sync:
                try:
                    sync_label(pane)
                except att.ERRORS:
                    pass
    return panes
