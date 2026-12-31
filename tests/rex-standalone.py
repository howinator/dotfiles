"""Compare standalone startup commands using a fake Rex and fake Codex."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp).resolve()
    (home / "dotfiles").symlink_to(repo)
    (home / "rex").write_text('''#!/usr/bin/env python3
import json, os, sys
with open(os.environ["HOME"] + "/calls", "a") as log:
    print(json.dumps(sys.argv[1:]), file=log)
if sys.argv[1] == "ls":
    print(json.dumps({"sessions":[{"label":"1 · sample/first", "session_id":"first"},
                                 {"label":"2 · sample/second", "session_id":"second"}]}))
if sys.argv[1:3] == ["session","rename"] and sys.argv[-1].endswith("/duplicate"):
    sys.exit(1)
''')
    (home / "rex").chmod(0o700)
    shell = '''
source "$HOME/dotfiles/.shell/functions.bash"
git() { return 0; }
uuidgen() { echo ABCDEF; }
gwt() { mkdir -p "$HOME/sample-$1" && builtin cd "$HOME/sample-$1"; }
codex() { rex fake-codex "$@"; }
_rexwt_start
'''
    for task in ("Open the 'first' four words", "duplicate", "⚡", "a"*39 + " b"):
        def run(backend):
            env = dict(os.environ, HOME=tmp, REX_BLOCK="block:fake", REX_TOOLS=backend,
                       PATH=tmp + ":" + os.environ["PATH"])
            log = home / "calls"
            log.write_text("")
            subprocess.run(["bash", "--noprofile", "--norc", "-c", shell], input=task + "\n",
                           cwd=home, env=env, text=True, check=True)
            return [json.loads(line) for line in log.read_text().splitlines()]

        calls = run("rust")
        assert calls == run("legacy")
        assert ["session", "move", "block:fake", "--after", "second"] in calls
        assert calls[-2][0] == "split" and calls[-1][-1] == task
print("Matched standalone setup and launch for 4 tasks")
