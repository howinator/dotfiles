"""Durable local delivery receipts. Only the handoff itself contains message text."""
from hashlib import sha256
import json
import rex_core
import os
from pathlib import Path
import re
import secrets
import time

import agents

INBOX = Path.home() / ".local/state/rex-inbox"
RETENTION = 7 * 86400
ID = r"[a-f0-9]{20}"


def check_inbox():
    if INBOX.is_symlink() or INBOX.stat().st_mode & 0o077:
        raise ValueError("The Rex inbox must be a private directory (0700)")


def expire():
    cutoff = time.time() - RETENTION
    if INBOX.is_dir():
        check_inbox()
        for path in INBOX.iterdir():
            if re.fullmatch(ID + r"\.(?:json|md)", path.name):
                try:
                    if path.lstat().st_mtime < cutoff:
                        path.unlink()
                except FileNotFoundError:
                    pass


def receipt(record):
    if rex_core.enabled:
        return rex_core.call("agents", op="receipt", record=record)
    # Check only the first user turn after this attempt, in the original file.
    with Path(record["path"]).open("rb") as stream:
        stat = os.fstat(stream.fileno())
        if [stat.st_dev, stat.st_ino] != record["file_id"]:
            return False
        stream.seek(record["offset"])
        for line in stream:
            if not line.endswith(b"\n"):
                break
            event = json.loads(line)
            if not isinstance(event, dict):
                return False
            item = event.get("payload", {})
            if not isinstance(item, dict):
                continue
            if event.get("type") == "response_item" and item.get("role") == "user":
                content = item.get("content")
                if not isinstance(content, list) or len(content) != 1:
                    return False
                part = content[0]
                return (isinstance(part, dict) and part.get("type") == "input_text"
                        and isinstance(part.get("text"), str)
                        and sha256(part["text"].encode()).hexdigest() == record["digest"])
    return False


def save(record):
    path = INBOX / (record["delivery_id"] + ".json")
    agents.atomic_json(path, record)
    # Receipt checks should never extend retention.
    os.utime(path, (record["created"], record["created"]))


def outcome(record, polls=1):
    status = record["status"]
    if status in ("submitted", "unknown"):
        for attempt in range(polls):
            if attempt:
                time.sleep(.2)
            try:
                if receipt(record):
                    status = "verified received"
                    save(dict(record, status=status))
                    break
            except (OSError, ValueError, KeyError, TypeError):
                break
    return summary(record, status)


def summary(record, status):
    result = {k: record[k] for k in ("delivery_id", "thread", "created", "expires", "handoff")}
    result.update(status=status, safe_to_retry=False)
    return result


def status(key):
    if not re.fullmatch(ID, key):
        raise ValueError("Invalid delivery ID")
    path = INBOX / (key + ".json")
    if not path.is_file():
        raise ValueError("Unknown or expired delivery. Check the conversation before retrying.")
    return outcome(json.loads(path.read_text()))


class Delivery:
    def __init__(self, pane, text, source):
        self.key = secrets.token_hex(10)
        self.copy = INBOX / (self.key + ".md")
        self.data = source.read_bytes() if source else None
        if source and not self.data.decode().strip():
            raise ValueError("Empty handoff")
        self.text = f"Read ~/.local/state/rex-inbox/{self.key}.md and only acknowledge." if source else text
        self.record = dict(delivery_id=self.key, thread=pane["thread"], path=str(pane["path"]),
                           handoff=bool(source), digest=sha256(self.text.encode()).hexdigest())
        self.attempted = False

    def transition(self, phase):
        # Persist the most conservative possible outcome BEFORE each Rex call.
        if phase == "draft_possible":
            INBOX.mkdir(mode=0o700, parents=True, exist_ok=True)
            check_inbox()
            if self.data is not None:
                with os.fdopen(os.open(self.copy, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as out:
                    out.write(self.data)
            now = time.time()
            self.record.update(created=now, expires=now + RETENTION)
        elif phase == "unknown":
            stat = Path(self.record["path"]).stat()
            self.record.update(offset=stat.st_size, file_id=[stat.st_dev, stat.st_ino])
        save(dict(self.record, status=phase))
        self.record["status"] = phase
        self.attempted = True
