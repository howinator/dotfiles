"""Publish a Shortcuts picker and stage synced file references in idle Codex panes."""
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import stat as flags
import subprocess
import sys

import review

SF_DATALESS = getattr(flags, "SF_DATALESS", 0x40000000)  # macOS sys/stat.h, missing in Python 3.9
CLOUD = Path.home() / "Library/Mobile Documents/iCloud~is~workflow~my~workflows/Documents/Rex"
LOCAL = Path.home() / ".local/share/rex-files"


def key(value):
    return sha256(json.dumps(value).encode()).hexdigest()[:16]


def targets(sessions, scope):
    for session in sessions:
        label = session["label"].split("  ⟦")[0]
        label = re.sub(r'[^\w .()-]+', "-", label).strip(" .-")[:60] or "Rex"
        for pane in session.get("panes") or []:
            if scope != "all" and scope != (session["session_id"], pane["id"]):
                continue
            if pane.get("codex") and pane.get("pid"):
                target = session["session_id"], pane["id"], pane["pid"]
                yield f"{label} - {key(target)}", target


def stage(files, target, local):
    if not files:
        return
    state = local / key(target)
    state.mkdir(parents=True, exist_ok=True)
    # Only generated paths reach the terminal. Keep original names inside the batch.
    pending = {}
    for path in files:
        stat = path.stat()
        marker = state / key([str(path), stat.st_mtime_ns, stat.st_size])
        if marker.exists():
            continue
        if stat.st_flags & SF_DATALESS:
            # iCloud syncs metadata first. Retry on the next poll after download.
            subprocess.run(["/usr/bin/brctl", "download", str(path)], check=True, timeout=5)
            continue
        pending[path] = marker
    if not pending:
        return
    batch = local / key(sorted(m.name for m in pending.values()))
    batch.mkdir(exist_ok=True)
    for path in pending:
        link = batch / path.name
        if not link.is_symlink():
            link.symlink_to(path.absolute())
    sid, block, pid = target
    if not re.fullmatch(r"[/a-zA-Z0-9_.-]+", str(batch)):
        raise ValueError("Unexpected local path")
    reference = f"{batch}/"
    if len(pending) == 1:
        path = next(iter(pending))
        suffix = path.suffix if re.fullmatch(r"\.[A-Za-z0-9]{1,12}", path.suffix) else ""
        alias = local / (batch.name + "-file" + suffix)
        if not alias.is_symlink():
            alias.symlink_to(path.absolute())
        reference = str(alias)
    prompt = review.composer(review.inspect_target(sid, block, pid))
    if not prompt or prompt[0]:
        return
    subprocess.run(["rex", "send", *review.target_args(sid, block)],
                   input=f"\x1b[200~{reference} \x1b[201~", text=True, check=True)
    for marker in pending.values():
        marker.touch()


def sync(sessions, scope, cloud=CLOUD, local=LOCAL):
    cloud.mkdir(exist_ok=True)
    live = dict(targets(sessions, scope))
    routes = {key(target): target for target in live.values()}
    for name in live:
        (cloud / name).mkdir(exist_ok=True)
    index = cloud / "sessions.txt"
    data = "\n".join(sorted(live, key=str.casefold))
    previous = index.read_text() if index.exists() else None
    retired = set((previous or "").splitlines()) - live.keys()
    if previous != data:
        tmp = cloud / ".sessions.tmp"
        tmp.write_text(data)
        tmp.replace(index)
    incoming = {}
    for folder in cloud.iterdir():
        if folder.is_symlink() or folder.name.startswith("."):
            continue
        # iOS can interpret the last directory component as a photo basename.
        # Accept its extension and duplicate counter, still requiring the exact ID.
        match = re.search(r" - ([0-9a-f]{16})(?: [0-9]+| \([0-9]+\))?(?:\.[^.]+)?$", folder.name)
        target = routes.get(match[1]) if match else None
        if folder.name in retired and folder.is_dir() and re.search(r" - [0-9a-f]{16}$", folder.name):
            # Retire only empty generated destinations. Never remove shared files.
            try:
                folder.rmdir()
                continue
            except OSError:
                pass
        if not target:
            continue
        files = folder.iterdir() if folder.is_dir() else [folder]
        for path in files:
            if not path.name.startswith(".") and not path.is_symlink() and path.is_file():
                incoming.setdefault((target, path.parent), []).append(path)
    for (target, _), files in incoming.items():
        try:
            stage(sorted(files), target, local)
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            print(error, file=sys.stderr)


if __name__ == "__main__":
    os.umask(0o077)
    scope = Path(__file__).with_name("scope").read_text().strip()
    if scope != "all":
        scope = tuple(scope.split())
    sessions = subprocess.check_output(["rex", "--autostart=false", "do",
                                        str(Path(__file__).with_name("attention.lua")),
                                        "picker=true", "--json"])
    sync(json.loads(sessions), scope)
