"""Compare stowed standalone startup with the independent Bash distribution."""

import shutil
import subprocess
import unittest

import rex_reference
from rex_fixture import Native, ROOT

REX = r"""
if args[0] == "ls":
    reply({"sessions":[{"label":"1 · sample/first", "session_id":"first"},
                       {"label":"2 · sample/second", "session_id":"second"}]})
if args[:2] == ["session","rename"] and args[-1].endswith("/duplicate"):
    sys.exit(1)
"""

STUBS = r"""
git() { return 0; }
uuidgen() { echo ABCDEF; }
gwt() { mkdir -p "$HOME/sample-$1" && builtin cd "$HOME/sample-$1"; }
codex() { rex fake-codex "$@"; }
_rexwt_start
"""


class Standalone(Native):
    def setUp(self):
        super().setUp()
        self.fake("rex", REX)
        (self.bin / "jq").symlink_to(shutil.which("jq"))
        (self.home / "dotfiles").symlink_to(ROOT)
        self.env["REX_BLOCK"] = "block:fake"

    def setup_task(self, entry, task):
        self.log.write_text("")
        subprocess.run(
            ["/bin/bash", "--noprofile", "--norc", "-ec", 'source "$1"\n' + STUBS, "standalone", entry],
            input=task + "\n",
            cwd=self.home,
            env=self.env,
            text=True,
            check=True,
            timeout=10,
        )
        return self.calls()

    def test_portable(self):
        tasks = ["Open the 'first' four words", "duplicate", "⚡", "a" * 39 + " b"]
        reference = rex_reference.extract(self.home / "reference")
        expected = [self.setup_task(reference / ".shell/functions.bash", t) for t in tasks]
        self.assertEqual(expected, [self.setup_task(ROOT / ".shell/functions.bash", t) for t in tasks])
        # Only the stub can see traffic in this temporary HOME.
        self.log.write_text("")
        for _ in range(2):
            self.invoke("--local", program=ROOT / "scripts/rex-worktree-install")
        self.assertEqual(self.calls(), [["config", "reload"]])
        self.env.pop("REX_TOOLS_BIN")
        for task, calls in zip(tasks, expected):
            self.assertEqual(calls, self.setup_task(self.home / ".config/rex/worktree.bash", task))
            self.assertIn(["session", "move", "block:fake", "--after", "second"], calls)
            self.assertEqual(calls[-2][0], "split")
            self.assertEqual(calls[-1][-1], task)


if __name__ == "__main__":
    unittest.main()
