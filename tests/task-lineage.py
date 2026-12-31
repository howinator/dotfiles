"""Offline, synthetic Git and Claug fixtures. Run with python3 -B tests/task-lineage.py."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Lineage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.main = self.home / "sample repo"
        self.trees = self.home / ".worktrees"
        self.env = dict(HOME=str(self.home), PATH=f"{ROOT}/scripts:/usr/bin:/bin",
                        GIT_CONFIG_NOSYSTEM="1", GIT_AUTHOR_NAME="Test", GIT_COMMITTER_NAME="Test",
                        GIT_AUTHOR_EMAIL="test@example.org", GIT_COMMITTER_EMAIL="test@example.org")
        self.call("git", "init", "-qb", "main", self.main, cwd=self.home)
        (self.main / "sub dir").mkdir()
        (self.main / "sub dir/file").touch()
        self.call("git", "add", ".")
        self.call("git", "commit", "-qm", "base")
        self.base = self.call("git", "rev-parse", "HEAD")
        self.call("git", "branch", "earlier")
        self.call("git", "commit", "--allow-empty", "-qm", "latest")

    def call(self, *args, cwd=None, data=None, fail=False):
        result = subprocess.run(args, cwd=cwd or self.main, text=True, capture_output=True,
                                env=self.env, input=data)
        self.assertEqual(result.returncode == 0, not fail, result.stderr)
        return result.stdout.strip()

    def gwt(self, *args, cwd=None):
        self.call("bash", "-ec", 'source "$0"; gwt "$@"', ROOT / ".shell/functions.bash", *args, cwd=cwd)
        return self.trees / ("sample repo-" + args[0])

    def lookup(self, path):
        return json.loads(self.call("task-lineage", "lookup", path))

    def test_nested(self):
        parent = self.gwt("parent", "--new")
        self.env["REX_BLOCK"] = "block:example"
        child = self.gwt("earlier", cwd=parent / "sub dir")
        record = self.lookup(child / "sub dir")
        self.assertEqual(record["primary"], str(self.main))
        self.assertEqual(record["parent"], str(parent))
        self.assertEqual(record["parent_id"], self.lookup(parent)["id"])
        self.assertEqual(record["parent_branch"], "parent")
        self.assertEqual(record["parent_head"], self.call("git", "rev-parse", "HEAD"))
        self.assertEqual(record["parent_pane"], "block:example")
        self.assertEqual(record["cwd"], "sub dir")
        self.assertEqual(record["revision"], self.base)
        self.assertEqual(record["branch"], "earlier")
        self.assertEqual(record, self.lookup(self.gwt("earlier")))
        state = self.home / ".local/state/task-lineage"
        self.assertEqual(state.stat().st_mode & 0o777, 0o700)
        self.assertEqual((state / record["id"]).stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.call("git", "status", "--porcelain", cwd=child), "")

    def test_promoted_parent_requires_matching_pane(self):
        registry = self.home / ".local/state/rex-projects"
        registry.mkdir(parents=True)
        project = dict(sid="session", tasks=[dict(window="window", id="parent")])
        (registry / "index.json").write_text(json.dumps(dict(project=project)))
        rex = self.home / "rex"
        here = dict(block_id="block:test", session_id="session", window_id="window")
        rex.write_text("#!/bin/sh\necho '" + json.dumps(here) + "'\n")
        rex.chmod(0o700)
        self.env["PATH"] = str(self.home) + ":" + self.env["PATH"]
        self.env["REX_BLOCK"] = "block:test"
        self.assertEqual(self.lookup(self.gwt("matches"))["parent_task"], "parent")
        self.env["REX_BLOCK"] = "block:other"
        self.assertIsNone(self.lookup(self.gwt("other"))["parent_task"])

    def test_unknown_and_reused_paths(self):
        path = self.gwt("one")
        self.call("git", "worktree", "remove", path)
        self.call("git", "worktree", "add", path, "one")
        self.call("task-lineage", "lookup", self.gwt("one"), fail=True)
        child = self.gwt("child", "--new", self.base, cwd=path)
        self.assertIsNone(self.lookup(child)["parent_id"])
        self.assertEqual(self.lookup(child)["revision"], self.base)
        self.call("task-lineage", "lookup", self.main, fail=True)

    def test_explicit_selections(self):
        child = self.gwt("one")
        claug = self.home / "claug"
        claug.write_text("""#!/bin/sh
test "$*" = "local session inspect --version 1 --provider $EXPECTED --session-id session_1" || exit 2
cat
exit "${STATUS:-0}"
""")
        claug.chmod(0o700)
        self.env["PATH"] = str(self.home) + ":" + self.env["PATH"]
        for provider in ("claude_code", "codex", "opencode"):
            self.env["EXPECTED"] = provider
            selection = dict(provider=provider, session_id="session_1")
            session = dict(selection, cwd=str(child / "sub dir"), provider_version="v1")
            command = ("task-lineage", "associate", child, provider, "session_1")
            for response in [dict(version=2, result=session), dict(version=1, error="writer"),
                             dict(version=1, result=dict(session, session_id="other")),
                             dict(version=1, result=dict(session, cwd=str(self.main)))]:
                self.call(*command, data=json.dumps(response), fail=True)
            self.env["STATUS"] = "1"
            self.call(*command, data=json.dumps(dict(version=1, result=session)), fail=True)
            del self.env["STATUS"]
            self.assertNotIn(selection, self.lookup(child)["sessions"])
            for _ in range(2):
                self.call(*command, data=json.dumps(dict(version=1, result=session)))
            self.assertEqual(self.lookup(child)["sessions"].count(selection), 1)
        self.assertEqual(len(self.lookup(child)["sessions"]), 3)


if __name__ == "__main__":
    unittest.main()
