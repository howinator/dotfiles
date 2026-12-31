"""Offline integration tests with disposable worktrees and independent clones."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"


class Snapshot(unittest.TestCase):
    def command(self, *args, fail=False):
        result = subprocess.run(args, cwd=self.tmp, env=self.env, capture_output=True)
        self.assertEqual(result.returncode != 0, fail, (args, result.stderr, result.stdout))
        if fail:
            self.assertNotIn(b"Traceback", result.stderr)
        return result.stdout

    def git(self, repo, *args):
        return self.command("git", "-C", repo, *args).strip()

    def cli(self, *args, fail=False):
        output = self.command(SCRIPTS / "rex-git-snapshot", *args, fail=fail)
        if not fail:
            return json.loads(output)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.tmp = Path(folder.name).resolve()
        self.env = dict(PATH=os.environ["PATH"], HOME=str(self.tmp), GIT_CONFIG_NOSYSTEM="1",
                        WORKTREES_DIR=str(self.tmp), GIT_AUTHOR_NAME="Fixture",
                        GIT_AUTHOR_EMAIL="test@example.org", GIT_COMMITTER_NAME="Fixture",
                        GIT_COMMITTER_EMAIL="test@example.org")
        self.main, self.clone, self.src, self.pkg, self.dest = (
            self.tmp / p for p in ("primary", "clone", "source", "package", "destination"))
        self.command("git", "init", "-qb", "main", self.main)
        for name in ("data", "delete", "other", "binary"):
            (self.main / name).write_bytes(b"base")
        (self.main / ".gitignore").write_text("ignored\n")
        self.git(self.main, "add", ".")
        self.git(self.main, "commit", "-qm", "base")
        self.base = self.git(self.main, "rev-parse", "HEAD").decode()
        self.command("git", "clone", "--no-local", self.main, self.clone)
        self.git(self.main, "worktree", "add", "-qb", "child", self.src)
        self.options = ["--base", self.base]

    def save(self, *args, fail=False):
        return self.cli("save", self.src, self.pkg, *self.options, *args, fail=fail)

    def restore(self, *args, fail=False):
        return self.cli("restore", self.clone, self.pkg, self.dest, *self.options, *args, fail=fail)

    def dirty(self):
        (self.src / "data").write_text("commit")
        self.git(self.src, "commit", "-qam", "local")
        (self.src / "data").write_text("stage")
        (self.src / "delete").unlink()
        (self.src / "binary").write_bytes(b"\x00stage")
        self.git(self.src, "add", "-u")
        (self.src / "data").write_text("work")
        (self.src / "binary").write_bytes(b"\x00work\xff")
        (self.src / "other").unlink()
        (self.src / "ignored").write_text("private")
        (self.src / "omit").write_text("omit")
        (self.src / "sub").mkdir()
        extra = self.src / "sub/a b"
        extra.write_bytes(b"\0extra")
        extra.chmod(0o755)
        self.options.extend(["--include", "sub/a b"])

    def test_clean(self):
        s = self.save()
        self.assertIsNone(s["bundle"])
        self.assertEqual(self.restore(), s)
        self.assertFalse(self.git(self.dest, "status", "--porcelain"))

    def test_dirty(self):
        (self.src / "data").write_text("stash")
        self.git(self.src, "stash", "push")
        self.dirty()
        index = Path(self.git(self.src, "rev-parse", "--git-path", "index").decode())
        before = index.read_bytes(), self.git(self.src, "rev-parse", "HEAD", "refs/stash")
        s = self.save()
        self.assertEqual(before, (index.read_bytes(), self.git(self.src, "rev-parse", "HEAD", "refs/stash")))
        self.assertEqual(s, self.cli("verify", self.src, self.pkg))
        self.assertEqual(s, self.restore())
        for args in (("diff", "--binary"), ("diff", "--cached", "--binary"), ("ls-files", "-s")):
            self.assertEqual(self.git(self.src, *args), self.git(self.dest, *args))
        self.assertEqual((self.dest / "sub/a b").read_bytes(), b"\0extra")
        self.assertTrue(os.access(self.dest / "sub/a b", os.X_OK))
        for name in ("ignored", "omit", "delete", "other"):
            self.assertFalse((self.dest / name).exists())
        self.assertEqual(self.git(self.clone, "rev-parse", "HEAD").decode(), self.base)
        (self.src / "data").write_text("late edit")
        self.cli("verify", self.src, self.pkg, fail=True)

    def test_cleanwt(self):
        self.dirty()
        s = self.save()
        self.command("bash", SCRIPTS / "cleanwt", self.src)
        self.assertFalse(self.src.exists())
        self.assertFalse(self.git(self.main, "branch", "--list", "child"))
        self.git(self.main, "gc", "--prune=now")
        self.assertEqual(self.git(self.main, "rev-parse", s["ref"]).decode(), s["worktree_commit"])
        self.clone = self.main
        self.dest = self.src
        self.assertEqual(self.restore(), s)

    def test_refusals(self):
        (self.src / "link").symlink_to("data")
        (self.src / "ignored").touch()
        for path in ("link", "ignored", "data", "../primary/data", ".git/config", "/etc/passwd"):
            self.save("--include", path, fail=True)
        self.save("--base", "main", fail=True)
        self.assertFalse(self.pkg.exists())
        self.assertFalse(self.git(self.src, "for-each-ref", "refs/rex"))

    def test_transfer(self):
        self.dirty()
        self.save()
        self.cli("restore", self.clone, self.pkg, self.dest, "--base", self.base, fail=True)
        for name in ("snapshot.bundle", "0"):
            path = self.pkg / name
            data = path.read_bytes()
            path.write_bytes(data[:-1])
            self.restore(fail=True)
            self.assertFalse(self.dest.exists())
            path.write_bytes(data)
        self.restore("--branch", "main", fail=True)
        self.dest.mkdir()
        self.restore(fail=True)
        self.dest.rmdir()
        self.restore("--base", "0" * 40, fail=True)
        self.restore("--branch", "copy")

    def test_detached(self):
        self.git(self.src, "switch", "--detach")
        (self.src / "data").write_bytes(b"changed")
        self.git(self.src, "commit", "-qam", "local")
        s = self.save()
        self.assertIsNone(s["branch"])
        self.assertEqual(s["head"], s["worktree_commit"])
        self.assertEqual(s, self.restore())
        self.assertFalse(self.git(self.dest, "branch", "--show-current"))

    def test_identity(self):
        self.dirty()
        self.save()
        self.git(self.src, "branch", "-m", "renamed")
        self.cli("verify", self.src, self.pkg, fail=True)
        self.cli("verify", self.src, self.pkg, "--branch", "renamed")
        path = self.pkg / "manifest.json"
        info = json.loads(path.read_bytes())
        info["head"] = self.base
        path.write_text(json.dumps(info, sort_keys=True, separators=(",", ":")))
        self.restore(fail=True)
        self.assertFalse(self.dest.exists())

    def test_collision(self):
        self.dirty()
        self.save()
        path = self.pkg / "manifest.json"
        info = json.loads(path.read_bytes())
        info["included"]["data"] = info["included"].pop("sub/a b")
        path.write_text(json.dumps(info, sort_keys=True, separators=(",", ":")))
        self.options[-1] = "data"
        self.restore(fail=True)
        self.assertEqual((self.dest / "data").read_text(), "work")
        self.assertFalse(self.git(self.clone, "branch", "--list", "child"))

    def test_intent(self):
        (self.src / "new").touch()
        self.git(self.src, "add", "-N", "new")
        self.save(fail=True)
        self.assertFalse(self.pkg.exists())

    def test_failed_verification(self):
        self.dirty()
        self.save()
        path = self.pkg / "manifest.json"
        info = json.loads(path.read_bytes())
        info["staged"] = "0" * 64
        path.write_text(json.dumps(info, sort_keys=True, separators=(",", ":")))
        self.restore(fail=True)
        self.assertFalse(self.git(self.clone, "branch", "--list", "child"))
        self.assertTrue(self.src.exists())


if __name__ == "__main__":
    unittest.main()
