"""Local, embedded Codex only. Resolve live writers afresh, never cache routes."""
from collections import defaultdict
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import NamedTuple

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


class Writer(NamedTuple):
    thread: str
    path: Path
    side_chat: bool = False


def writer(paths, *, reviewer_path=None):
    # /new acquires a lock before the new conversation has a rollout. Every
    # lock must be accounted for, even if both conversations have the same title.
    locks = {p for p in paths if p.parent == CODEX / "thread-writer-locks"}
    side_chats = {}
    guardian_parents = set()
    spawned = {}
    primary = None
    for path in paths:
        if CODEX / "sessions" not in path.parents or not path.name.startswith("rollout-"):
            continue
        match = re.fullmatch(r"rollout-.*-(" + UUID + r")\.jsonl", path.name)
        if not match:
            return
        thread = match[1]
        lock_path = CODEX / "thread-writer-locks" / (thread + ".lock")
        if lock_path not in locks:
            return
        locks.remove(lock_path)
        with path.open("rb") as stream:
            meta = json.loads(stream.readline())["payload"]
        if not isinstance(meta, dict) or meta.get("id") != thread:
            return
        source = meta.get("source")
        parent = meta.get("parent_thread_id")
        if meta.get("thread_source") == "tui_side_chat":
            origin = meta.get("forked_from_id")
            if source != "cli" or meta.get("attached_thread") is not True or not origin or parent:
                return
            side_chats[thread] = origin
        elif meta.get("attached_thread") is not None and meta["attached_thread"] is not False:
            return
        # A resumed headless fork keeps its original exec metadata. Only
        # reviewer navigation supplies a verified rollout, never agent delivery.
        elif (source == "cli" or (source == "exec" and path == reviewer_path)) and (
                primary is None and meta.get("thread_source") in (None, "user")):
            primary = thread, path
        elif source == {"subagent": {"other": "guardian"}}:
            guardian_parents.add(parent)
        elif isinstance(source, dict) and set(source) == {"subagent"}:
            child = source["subagent"]
            if not isinstance(child, dict) or set(child) != {"thread_spawn"}:
                return
            spawn = child["thread_spawn"]
            if not isinstance(spawn, dict) or not parent or spawn.get("parent_thread_id") != parent:
                return
            spawned[thread] = parent
        else:
            return
    if not primary or locks:
        return
    # Only the CLI is routable. Every child must descend from that exact
    # writer, and a guardian can belong to the CLI or a verified child.
    if any(origin != primary[0] for origin in side_chats.values()):
        return
    verified = {primary[0], *side_chats}
    while spawned:
        children = {thread for thread, parent in spawned.items() if parent in verified}
        if not children:
            return  # Missing parent or cycle.
        verified.update(children)
        for thread in children:
            del spawned[thread]
    if guardian_parents <= verified:
        return Writer(*primary, side_chat=bool(side_chats))


def writers(pids, *, reviewer_path=None):
    # npm launches a native child. Rex attributes terminal status to the wrapper.
    owners = defaultdict(set)
    for line in att.run("ps", "-axo", "pid=,ppid=,comm=").splitlines():
        fields = line.split(None, 2)
        if len(fields) == 3 and Path(fields[2]).name == "codex":
            pid, parent = map(int, fields[:2])
            if pid in pids or parent in pids:
                owners[pid if pid in pids else parent].add(pid)
    pending = {next(iter(children)): owner for owner, children in owners.items() if len(children) == 1}
    result = {}
    for _ in range(2):
        if not pending:
            break
        try:
            data = att.run("lsof", "-nP", "-Fpn", "-p", ",".join(map(str, pending)))
        except subprocess.CalledProcessError as exc:
            # macOS returns 1 with valid records for the surviving processes.
            if exc.returncode != 1:
                raise
            data = exc.output or ""
        files = defaultdict(set)
        pid = None
        for row in data.splitlines():
            if row.startswith("p") and row[1:].isdigit():
                pid = int(row[1:])
            elif pid in pending and row.startswith("n" + str(CODEX) + "/"):
                files[pid].add(Path(row[1:]))
        for pid, paths in files.items():
            try:
                info = writer(paths, reviewer_path=reviewer_path)
            except (OSError, ValueError, KeyError, TypeError):
                continue
            if info:
                result[pending.pop(pid)] = info
    return result


def binding(pid, terminal, names, live):
    if pid not in live:
        return
    thread, path, side_chat = live[pid]
    name = names.get(thread)
    if not isinstance(name, str) or not name or not name.isprintable():
        return
    title, sep, directory = terminal.partition(" | ")
    if not sep or not directory or " | " in directory:
        return
    # Codex caps the conversation part at 48 characters before adding the spinner.
    # Check only the name of the verified writer, keeping its full title for labels.
    expected = {name}
    if len(name) > 48:
        expected.add(name[:45] + "...")
    if title in expected or re.sub(r"^[⠁-⣿✓✔✅] ", "", title) in expected:
        return dict(thread=thread, title=name, path=path, side_chat=side_chat)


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


def atomic_json(path, data):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as out:
        json.dump(data, out)
    os.replace(out.name, path)


def sync_label(pane):
    block, sid, name = pane["id"], pane["session_id"], pane["title"]
    with lock(block):
        last = STATE / block
        label = pane.get("label")
        record = STATE / (block + ".label.json")
        if record.exists():
            state = json.loads(record.read_text())
        else:
            state = {"current": last.read_text() if last.exists() else "shell"}
        if label not in (state["current"], state.get("pending")) or not label:
            return  # A manual rename wins, including during a pending transition.
        if label == name:
            if "pending" in state:
                atomic_json(record, {"current": label})
            return
        current = json.loads(att.run("rex", "block", "inspect", "-s", sid, block, "--json"))
        if current["block"]["label"] != label:
            return
        proc = json.loads(att.run("rex", "block", "call", "-s", sid, "-b", block, "process", "{}"))
        if (proc.get("foreground") or {}).get("pid") != pane["pid"]:
            return
        atomic_json(record, {"current": label, "pending": name})
        att.run("rex", "block", "rename", "-s", sid, "--", block, name)
        atomic_json(record, {"current": name})


def annotate(sessions, sync=False):
    panes = [p for s in sessions for p in s.get("panes") or [] if p.get("codex")]
    if not panes:
        return []
    live = writers({p.get("pid") for p in panes})
    names = titles()
    for pane in panes:
        # A refreshed pane may have lost its title binding during a switch.
        for key in ("thread", "path", "side_chat"):
            pane.pop(key, None)
        info = binding(pane.get("pid"), pane.get("terminal", ""), names, live)
        if info:
            pane.update(info)
            if sync:
                try:
                    sync_label(pane)
                except att.ERRORS:
                    pass
    return panes
