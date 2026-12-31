"""Import-only support for the standalone RexDrop package.

The dotfiles commands and screens use the Rust implementation. The separate
application copies this file and review.py to machines without dotfiles.
"""
from collections import defaultdict
import json
import os
from pathlib import Path
import re
import subprocess
import unicodedata
from typing import NamedTuple


CODEX = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex").resolve()
UUID = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"


def run(*args):
    return subprocess.check_output(args, text=True, timeout=6, stderr=subprocess.DEVNULL).strip()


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


def writer(paths):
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
        elif source == "cli" and primary is None and meta.get("thread_source") in (None, "user"):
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


def writers(pids):
    # npm launches a native child. Rex attributes terminal status to the wrapper.
    owners = defaultdict(set)
    for line in run("ps", "-axo", "pid=,ppid=,comm=").splitlines():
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
            data = run("lsof", "-nP", "-Fpn", "-p", ",".join(map(str, pending)))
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
                info = writer(paths)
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


def target_args(sid, block):
    return ["-s", sid, "-b", block]


def inspect_target(sid, block, expected_pid):
    # The standalone package only has a pane and PID. Require a stable
    # verified writer across the process, program status and title checks.
    initial = writers({expected_pid}).get(expected_pid)
    if not initial or initial.side_chat:
        raise ValueError("Cannot verify the current Codex thread")
    thread = initial.thread
    args = target_args(sid, block)

    def call(method, data="{}"):
        return json.loads(run("rex", "block", "call", *args, method, data))

    status = call("program_status").get("records") or []
    records = [r for r in status if (r.get("effective_app") or r.get("app")) == "codex"]
    proc = call("process").get("foreground") or {}
    executable = Path(proc.get("script") or proc.get("path") or "").name
    if (not expected_pid or proc.get("pid") != expected_pid or executable != "codex"
            or not any(r.get("owner", {}).get("pid") == expected_pid for r in records)):
        raise ValueError("Codex target changed. Refresh Home and try again.")
    if any(r.get("state") not in ("done", "idle") for r in records):
        raise ValueError("Agent is busy or needs input. Jump to the session first.")
    # A shared title and even a perfectly rendered prompt cannot distinguish
    # the focused /btw composer. Re-read the writers for every input check.
    live = writers({expected_pid})
    if expected_pid in live and live[expected_pid].side_chat:
        raise ValueError("Close /btw and check the main prompt before retrying.")
    title = call("title")
    if "Action Required" in title.get("title", ""):
        raise ValueError("Answer the pending question in the session first.")
    if not thread or title.get("owner", {}).get("pid") != expected_pid:
        raise ValueError("Cannot verify the current Codex thread")
    info = binding(expected_pid, title.get("title", ""), titles(), live)
    if not info or info["thread"] != thread:
        raise ValueError("Codex thread changed or ambiguous")
    screen = call("format", '{"format":"vt","trim":true,"extra_cursor":true}')
    if screen.get("id"):
        raise ValueError("Incomplete terminal capture.")
    return screen["content"]


def cells(text):
    return sum(2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text)


def composer(screen):
    """Accept only a full, single-row Codex prompt bounded by styled padding."""
    cursor = re.search(r"\x1b\[(\d+);(\d+)H\Z", screen)
    if not cursor:
        return None
    rows = screen[:cursor.start()].split("\r\n")
    index, column = int(cursor[1])-1, int(cursor[2])
    if index < 1 or len(rows)-index not in (3, 4, 5):
        return None
    top, line, bottom = rows[index-1:index+2]
    sgr = re.compile(r"\x1b\[[0-9;]*m")
    background = re.search(r"\x1b\[48;[0-9;]+m", line)
    # Rex compresses runs of blank cells as cursor-forward sequences.
    line = re.sub(r"\x1b\[([1-9][0-9]{0,3})C", lambda m: " " * int(m[1]), line)
    plain = sgr.sub("", line)
    padding = sgr.sub("", top)
    footer = rows[index+2:]
    # Typing can hide the shortcuts row or replace it with queue hints.
    # Rex trims blank rows, so the model status may be the only footer left.
    if any("›" in row for row in footer):
        return None
    status = "·" in footer[0]
    shortcuts = "shortcuts" in footer[-1]
    if len(footer) > 1 and not status:
        return None
    if not shortcuts and (column == 3 or not status):
        return None
    if re.fullmatch("─{10,}", padding) and top == bottom:
        # Embedded Codex draws rules on terminals without a background color.
        if (not status or not line.startswith("\x1b[0m\x1b[1m›")
                or plain.endswith(" ") or cells(plain) >= len(padding)):
            return None
        plain += " " * (len(padding) - cells(plain))
    else:
        if not background or any(background[0] not in row for row in (top, bottom)):
            return None
        if not re.fullmatch(" +", padding) or sgr.sub("", bottom) != padding:
            return None
        if len(footer) > 2:
            return None
        if any(background[0] in row for row in footer):
            return None
    if not plain.startswith("› ") or not plain.isprintable() or plain.count("›") != 1:
        return None
    body = plain[2:].rstrip(" ")
    width = cells(body)
    if len(plain) - len(body) + width != len(padding) or not body:
        return None
    if column == 3 and "\x1b[2m" in line:
        prefix, placeholder = line.split("\x1b[2m", 1)
        dim, _, rest = placeholder.partition("\x1b[0m")
        if sgr.sub("", prefix) == "› " and sgr.sub("", dim).strip() and not sgr.sub("", rest).strip():
            return "", len(padding)
    if column == width + 3 and "\x1b[2m" not in line:
        return body, len(padding)
    return None
