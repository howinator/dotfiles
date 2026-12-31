"""Run Rust and legacy CLIs against the same disposable registry and fake Rex."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import tempfile

cli = Path(__file__).resolve().parents[1] / "scripts/rex-project"


def command(mode, *args):
    env = dict(os.environ, HOME=str(home), REX_TOOLS=mode, REX_BLOCK="b",
               PATH=str(home) + ":" + os.environ["PATH"])
    return subprocess.check_output([cli, *args], env=env, text=True, timeout=15)


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    rex = home / "rex"
    rex.write_text('''#!/bin/sh
test "$*" = "whoami --json" || exit 2
echo '{"session_id":"s","window_id":"w","block_id":"b"}'
''')
    rex.chmod(0o700)
    project = home / ".local/state/rex-projects/demo"
    project.mkdir(parents=True)
    index = project.parent / "index.json"
    (project / "brief.md").write_text("Test")
    (project / "decisions.md").touch()
    actor = dict(id="actor", name="task", branch="topic", prompt="work", window="w", root="/fake",
                 lead=True, seen=0, after=[], repo="/fake", base="main")
    plan = dict(id="plan", name="next", branch="next", prompt="more", lead=False, after=[],
                repo="/fake", base="main")
    data = dict(id="demo", sid="s", name="demo", revision=0, tasks=[actor, plan],
                future={"nested": [True, None, 0.125, "🐈"]})
    index.write_text(json.dumps(dict(demo=data)))
    for args in [("projects",), ("show", "task"), ("brief",)]:
        assert command("rust", *args) == command("legacy", *args)
    command("rust", "update", "unicode ☀")
    assert (project / "actor/status.md").read_text() == "unicode ☀\n"
    command("rust", "ready")
    command("rust", "claim", "next")
    assert command("legacy", "show", "next") == command("rust", "show", "next")
    command("legacy", "release", "next")
    command("legacy", "claim", "next")
    command("rust", "complete", "next")
    with ThreadPoolExecutor(max_workers=6) as pool:
        futures = [pool.submit(command, "legacy" if i%2 else "rust", "decide", str(i)) for i in range(16)]
        for future in futures:
            future.result()
    saved = json.loads(index.read_text())["demo"]
    assert saved["future"] == data["future"]
    assert saved["revision"] == saved["tasks"][0]["seen"] == 16
    assert saved["tasks"][0]["ready"] and saved["tasks"][1]["finished"] == "finished"
    assert sorted(int(s[2:]) for s in (project / "decisions.md").read_text().splitlines()) == list(range(16))
    assert saved["events"] == [json.loads(s) for s in (project / "events.jsonl").read_text().splitlines()]
    assert index.stat().st_mode & 0o777 == 0o600
print("Mixed registry writes and 16 concurrent decisions passed")
