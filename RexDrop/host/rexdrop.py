"""Outbound RexDrop agent. No listener, arbitrary terminal input or remote commands."""
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone

import agents

HOME = Path(__file__).resolve().parent
INBOX = Path.home() / ".local/share/rex-files/drops"
LIMIT = 256 * 1024 * 1024
ERRORS = (OSError, ValueError, KeyError, http.client.HTTPException, subprocess.SubprocessError)


def key(target):
    # Keep existing relay routes and pending transfer directories stable.
    return sha256(json.dumps(target).encode()).hexdigest()[:16]


def destinations():
    sessions = json.loads(subprocess.check_output([
        "rex", "--autostart=false", "do", str(HOME / "attention.lua"), "picker=true",
        f"icons={HOME / 'status-icons.txt'}", "--json"
    ], timeout=8))
    result = {}
    for session in sessions:
        panes = [p for p in session.get("panes") or [] if p.get("codex") and p.get("pid")]
        for index, pane in enumerate(panes, 1):
            target = session["session_id"], pane["id"], pane["pid"]
            name = session["label"].split("  ⟦")[0]
            if len(panes) > 1:
                name += f" · pane {index}"
            route = key(target)
            result[route] = (target, dict(id=route, name=name, state=pane["state"]))
    return result


def unpack(stream, remaining, folder):
    if not 0 < remaining <= LIMIT:
        raise ValueError
    for i in range(1, 21):
        header = stream.readline(min(128, remaining))
        if not header.endswith(b"\n"):
            raise ValueError
        length, suffix = json.loads(header)
        remaining -= len(header)
        if type(length) is not int or not 0 <= length <= remaining or not isinstance(suffix, str):
            raise ValueError
        ext = "." + suffix.lower() if re.fullmatch("[a-zA-Z0-9]{1,12}", suffix) else ""
        with (folder / f"file-{i:02}{ext}").open("xb") as out:
            remaining -= length
            while length:
                chunk = stream.read(min(length, 256 * 1024))
                if not chunk:
                    raise ValueError
                out.write(chunk)
                length -= len(chunk)
        if not remaining:
            return
    raise ValueError


def empty_prompt(screen):
    # Codex may leave the cursor in the composer underneath a welcome menu.
    if "esc dismiss" in screen.lower() or "enter select" in screen.lower():
        return False
    prompt = agents.composer(screen)
    if prompt is not None:
        return prompt[0] == ""
    # Terminals without background color support use matching horizontal rules.
    cursor = re.search(r"\x1b\[(\d+);3H\Z", screen)
    if not cursor:
        return False
    rows = screen[:cursor.start()].split("\r\n")
    idx = int(cursor[1])-1
    if idx < 1 or len(rows)-idx not in (3, 4):
        return False
    top, line, bottom = rows[idx-1:idx+2]
    plain = re.sub(r"\x1b\[[0-9;]*m", "", top)
    return (top == bottom and re.fullmatch("─{20,}", plain) is not None
            and re.fullmatch(r"\x1b\[0m\x1b\[1m›\x1b\[0m \x1b\[0m\x1b\[2m[^\x00-\x1f›]+\x1b\[0m", line) is not None
            and "shortcuts" in rows[-1] and not any("›" in row for row in rows[idx+2:]))


def deliver(folder, target):
    # Only the single local worker can paste, and it never presses Enter.
    pending = folder / ".pending"
    if not pending.exists():
        return "Already received"
    files = sorted(folder.glob("file-*"))
    if not files:
        return "File removed"
    reference = str(files[0] if len(files) == 1 else folder)
    if not re.fullmatch(r"[/a-zA-Z0-9_.-]+", reference):
        raise ValueError("Unexpected inbox path")
    sid, block, pid = target
    try:
        if empty_prompt(agents.inspect_target(sid, block, pid)):
            subprocess.run(["rex", "--autostart=false", "send", *agents.target_args(sid, block)],
                           input=f"\x1b[200~{reference} \x1b[201~", text=True, check=True, timeout=5)
            pending.unlink()
            return "Pasted into Rex"
    except (OSError, ValueError, subprocess.SubprocessError):
        pass
    return "Saved locally · waiting for an empty prompt"


def report(event):
    # Keep only the most recent connection stage, without peer or upload details.
    try:
        (HOME / "connection.txt").write_text(f"{datetime.now(timezone.utc)} {event}\n")
    except OSError:
        pass


class Relay:
    def __init__(self, directory):
        config = json.loads((directory / "relay.json").read_text())
        self.host = config["host"]
        self.token = config["token"]
        self.context = ssl.create_default_context(cafile=config.get("ca"))

    def request(self, method, path, data=None, folder=None):
        conn = http.client.HTTPSConnection(self.host, context=self.context, timeout=60)
        try:
            body = json.dumps(data).encode() if data is not None else None
            conn.request(method, "/v1/" + path, body, {"Authorization": "Bearer " + self.token})
            response = conn.getresponse()
            if response.status != 200:
                raise ValueError("HTTP " + str(response.status))
            if folder is not None:
                unpack(response, int(response.getheader("Content-Length", "0")), folder)
                return
            return response.read(65536).decode()
        finally:
            conn.close()


def receive(relay, job, live):
    route, transfer = job["route"], job["id"]
    if route not in live or not re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", transfer):
        raise ValueError("Invalid destination or transfer")
    parent = INBOX / route
    parent.mkdir(parents=True, exist_ok=True)
    folder = parent / transfer
    endpoint = "inbox/" + transfer
    if not folder.exists():
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            relay.request("GET", endpoint, folder=Path(tmp))
            (Path(tmp) / ".pending").touch()
            Path(tmp).rename(folder)
    # Retries after an interrupted acknowledgment reuse the committed transfer.
    relay.request("DELETE", endpoint)


def drain(live):
    available = live.copy()
    for marker in sorted(INBOX.glob("*/*/.pending"), key=lambda p: p.stat().st_mtime):
        target = available.pop(marker.parent.parent.name, None)
        if target:
            deliver(marker.parent, target[0])


def work(relay):
    last = None
    while True:
        try:
            live = destinations()
            drain(live)
            jobs = json.loads(relay.request("POST", "sync", [pane for _, pane in live.values()]))
            for job in jobs:
                try:
                    receive(relay, job, live)
                except ERRORS as error:
                    report("Transfer failed " + type(error).__name__)
            if jobs:
                drain(live)
            status = f"Connected · {len(live)} panes"
        except ERRORS as error:
            status = "Retrying · " + type(error).__name__
        if status != last:
            report(status)
            last = status
        time.sleep(5)


if __name__ == "__main__":
    os.umask(0o077)
    client = Relay(HOME)
    if sys.argv[1:] == ["--pair"]:
        print(client.request("POST", "code", {}))
    else:
        work(client)
