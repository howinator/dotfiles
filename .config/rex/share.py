"""Publish a Shortcuts picker and stage synced file references in idle Codex panes."""
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess
import sys

import review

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


def stage(folder, target, local):
    files = sorted(p for p in folder.iterdir() if not p.name.startswith(".")
                   and not p.is_symlink() and p.is_file())
    if not files:
        return
    state = local / key(target)
    state.mkdir(parents=True, exist_ok=True)
    # Only generated paths reach the terminal. Keep original names inside the batch.
    pending = {}
    for path in files:
        stat = path.stat()
        marker = state / key([str(path), stat.st_mtime_ns, stat.st_size])
        if not marker.exists():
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
    prompt = review.composer(review.inspect_target(sid, block, pid))
    if not prompt or prompt[0]:
        return
    subprocess.run(["rex", "send", *review.target_args(sid, block)],
                   input=f"\x1b[200~{batch}/ \x1b[201~", text=True, check=True)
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
    if not index.exists() or index.read_text() != data:
        tmp = cloud / ".sessions.tmp"
        tmp.write_text(data)
        tmp.replace(index)
    for folder in cloud.iterdir():
        if folder.is_symlink() or not folder.is_dir():
            continue
        # A session can be renamed while the phone is offline.
        target = routes.get(folder.name.split(" - ")[-1])
        if target:
            try:
                stage(folder, target, local)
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
