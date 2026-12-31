"""Exercise a real state copy. Print counts and operation names, never private data."""

import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from rex_fixture import build, ROOT
import rex_reference


def copy_file(source, dest):
    if source.is_file() and not source.is_symlink():
        dest.parent.mkdir(exist_ok=True, parents=True)
        dest.write_bytes(source.read_bytes())


def snapshot(state, home):
    dest = home / ".local/state"
    source = state / "rex-projects"
    target = dest / "rex-projects"
    copy_file(source / "index.json", target / "index.json")
    data = json.loads((target / "index.json").read_bytes())
    for pid, p in data.items():
        if not re.fullmatch(r"[a-f0-9]{12}", pid) or pid != p["id"] or (source / pid).is_symlink():
            raise ValueError("Invalid project directory")
        for name in ["brief.md", "decisions.md"]:
            copy_file(source / pid / name, target / pid / name)
    count = 0
    copy_file(state / "rex-attention/hidden-tags", dest / "rex-attention/hidden-tags")
    for path in (state / "rex-attention").glob("session:*/group"):
        if not path.parent.is_symlink():
            copy_file(path, dest / "rex-attention" / path.parent.name / "group")
    for src in (state / "rex-attention").glob("*/snapshot.json"):
        if src.is_symlink() or src.parent.is_symlink():
            continue
        for name in ["snapshot.json", "lookup-failed", *(p.name for p in src.parent.glob("*.url"))]:
            copy_file(src.parent / name, dest / "rex-attention" / src.parent.name / name)
        count += 1
    return data, count


def test_binary():
    report = subprocess.check_output(
        ["cargo", "test", "--no-run", "--locked", "--message-format=json"],
        cwd=ROOT / "rex-tools",
        text=True,
    )
    return next(r["executable"] for r in map(json.loads, report.splitlines()) if r.get("executable"))


def compare(home, reference, env, cmd, *args):
    def result(program):
        proc = subprocess.run(
            [*program, cmd, *args], cwd=home, env=env, text=True, capture_output=True, timeout=15
        )
        if proc.returncode:
            raise RuntimeError(f"{cmd} failed in {'reference' if len(program) > 2 else 'Rust'}")
        return json.loads(proc.stdout) if cmd == "show" else proc.stdout

    before = result(rex_reference.project(reference))
    after = result([build(), "project"])
    if before != after:
        raise AssertionError(f"Compatibility mismatch for {cmd}")


def check(state, home):
    compiled = test_binary()
    reference = rex_reference.extract(home / "reference")
    data, count = snapshot(state, home)
    (home / ".replay-home").touch()
    stub = home / "bin"
    stub.mkdir()
    for tool in ("rex", "git", "gh", "codex", "ps", "lsof", "zoxide", "ssh", "open", "fzf"):
        path = stub / tool
        path.write_text(
            """#!/bin/sh
case "$1" in
  whoami) /bin/cat "$HOME/identity" ;;
  do) echo '[]' ;;
  *) exit 1 ;;
esac
"""
            if tool == "rex"
            else "#!/bin/sh\nexit 1\n"
        )
        path.chmod(0o700)
    env = dict(HOME=str(home), PATH=str(stub), TMPDIR=str(home), LC_ALL="en_US.UTF-8")
    # No inherited host connection, credentials or network tools.
    result = subprocess.run(
        [sys.executable, "-IB", ROOT / "tests/rex-replay.py", reference],
        cwd=home,
        env=env,
        capture_output=True,
        timeout=45,
    )
    if result.returncode:
        raise RuntimeError("Could not generate the reference contract")
    subprocess.run(
        [compiled, "--ignored", "--exact", "replay::private_state", "--nocapture"],
        cwd=home,
        env=env,
        check=True,
        timeout=30,
    )
    env["REX_BLOCK"] = "block:offline"
    compare(home, reference, env, "projects")
    for project in data.values():
        identity = dict(session_id=project["sid"], window_id="window:offline", block_id="block:offline")
        (home / "identity").write_text(json.dumps(identity))
        for cmd in ("brief", "status"):
            compare(home, reference, env, cmd)
        for task in project["tasks"]:
            compare(home, reference, env, "show", task["id"])
    saved = json.loads((home / ".local/state/rex-projects/index.json").read_bytes())
    if data != saved:
        raise AssertionError("Unexpected registry changes during replay")
    print(
        f"Matched {len(data)} projects, {sum(len(p['tasks']) for p in data.values())} tasks and {count} PR snapshots"
    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass the path to a .local/state directory")
    build()
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(sys.argv[1]).resolve(), Path(tmp).resolve())
