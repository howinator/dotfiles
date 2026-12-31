"""Drive the Mac picker through disposable profiles and the real transfer CLI."""

import json
import os
import runpy
import shutil
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

fixture = runpy.run_path(str(Path(__file__).with_name("rex-task-transfer.py")))
UI = fixture["ROOT"] / "scripts/rex-task-controls"
WIN, B, C = [fixture[x] for x in ("WIN", "B", "C")]

FZF = """
import json,os,sys
from pathlib import Path
assert not any(k.startswith("FZF_") for k in os.environ)
path = Path(__file__).parent.parent / "choices"
choices=json.loads(path.read_text())
choice=choices.pop(0)
path.write_text(json.dumps(choices))
if choice is None:
    sys.exit(130)
rows=sys.stdin.readlines()
for item in choice if isinstance(choice,list) else [choice]:
    print(next(r for r in rows if item in r),end="")
"""


class Picker(unittest.TestCase):
    @unittest.skipUnless(shutil.which("fzf"), "requires fzf")
    def test_fzf_identity(self):
        controls = runpy.run_path(str(UI))
        call = subprocess.run

        def filter_fixture(argv, **kwargs):
            return call([*argv, "--filter=second"], **kwargs)

        with patch.object(subprocess, "run", side_effect=filter_fixture):
            rows = [("same first", "id-1"), ("same second", "id-2")]
            self.assertEqual(controls["pick"]("fixture", rows), "id-2")


class Controls(unittest.TestCase):
    def setUp(self):
        f = self.f = fixture["Transfer"]()
        f.setUp()
        self.addCleanup(f.doCleanups)
        b = self.b = f.base
        self.run_dir = b / "run"
        for name, script in {
            "fzf": FZF,
            "rex": fixture["REX"].replace(
                "reply(dict(session_id=dst))",
                """
    reply(dict(session_id=dst,window_id=boot))
if a[:2]==["session","inspect"]:
    reply(dict(windows=[dict(window_id=boot,label="ignored"),dict(window_id=win,label="Task")]))""",
            ),
            "claug": fixture["CLAUG"].replace(
                'sid=args["--session-id"]',
                """
if op=="list":
    assert set(args)=={"--provider"}
    reply([json.loads((home/n).read_text()) for n in ("one","two")])
sid=args["--session-id"]""",
            ),
        }.items():
            path = b / "bin" / name
            path.write_text(f"#!{sys.executable}\n" + script)
            path.chmod(0o700)
        (b / "source/records").write_text("SECRET_TRANSCRIPT")
        (f.child / "another file").write_text("SECRET_UNTRACKED")
        self.select = [
            "original",
            "Task",
            "shell",
            "codex",
            "one",
            "claude_code",
            "two",
            "select files",
            ["extra", "another file"],
        ]
        self.save = [self.run_dir, b / "source", b / "source", f.rev, "save"]
        self.target = [b / "repo", b / "new tree", "restored", b / "codex", b / "claude"]

    def ui(self, choices, answers, fail=False):
        path = self.f.put("choices", choices)
        p = subprocess.run(
            [UI],
            check=False,
            cwd=self.b,
            env=dict(self.f.env, FZF_DEFAULT_OPTS="--bad"),
            text=True,
            capture_output=True,
            input="".join(str(a) + "\n" for a in answers),
        )
        self.assertEqual(p.returncode, int(fail), (p.stdout, p.stderr))
        self.assertEqual(json.loads(path.read_text()), [], p.stdout)
        for secret in ("SECRET_TRANSCRIPT", "SECRET_UNTRACKED"):
            self.assertNotIn(secret, p.stdout + p.stderr)
        return p.stdout

    def test_move(self):
        out = self.ui(["move", *self.select, "local"], [*self.save, *self.target, "move"])
        self.assertEqual(out.count("ask agent to read"), 2)
        self.assertIn("original", out)
        self.assertNotIn("⟦PR⟧", out)
        self.assertIn("pending", self.ui(["close verified"], [self.run_dir]))
        proofs = json.loads((self.run_dir / "state/destination/challenges").read_text())
        tokens = {k: Path(p["path"]).read_text() for k, p in proofs.items()}
        (self.b / "proof").write_text("".join(tokens.values()))
        self.assertEqual(self.ui(["verify"], [self.run_dir]).count("exit agent"), 2)
        (self.b / "stopped").touch()
        for k, name in [(B, "codex"), (C, "claude")]:
            (self.b / name / "records").write_text(tokens[k])
        self.assertIn("Verification verified", self.ui(["verify"], [self.run_dir]))
        self.assertIn("Cancelled", self.ui(["close verified"], [self.run_dir, WIN[-8:]]))
        self.assertFalse((self.b / "closed").exists())
        self.assertIn("Closed " + WIN, self.ui(["close verified"], [self.run_dir, WIN]))
        self.assertEqual(json.loads((self.b / "closed").read_text())[-1], WIN)

    def test_archive_review_recover(self):
        (self.f.child / "committed").write_text("committed content")
        self.f.call("git", "add", "committed", cwd=self.f.child)
        self.f.call(
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=f@example.org",
            "commit",
            "-qm",
            "fixture commit",
            "--only",
            "committed",
            cwd=self.f.child,
        )
        self.ui(["archive", *self.select], self.save)
        archive = self.run_dir / "archive"
        out = self.ui(["review"], [archive])
        for value in ("another file", "extra", "--inspect", "Included untracked files 2"):
            self.assertIn(value, out)
        self.f.call("git", "worktree", "remove", "--force", self.f.child, cwd=self.b / "repo")
        controls = runpy.run_path(str(UI))
        with patch.dict(os.environ, self.f.env, clear=True):
            snap = controls["transfer"]("review", archive)["snapshot"]
            data = controls["patches"](archive, snap, self.b / "repo")
            self.assertIn(b"fixture commit", data)
            self.assertIn(b"+committed content", data)
            self.assertIn(b"+index", data)
            self.assertIn(b"+unstaged", data)
            self.check_viewer(controls, archive)
        self.assertIn(
            "pending",
            self.ui(
                ["restore", "/codex"],
                [
                    self.b / "recover",
                    archive,
                    *self.target[:3],
                    "?",
                    self.b,
                    self.b / "claude",
                    "restore",
                ],
            ),
        )
        self.assertEqual((self.b / "new tree/another file").read_text(), "SECRET_UNTRACKED")

    def check_viewer(self, controls, archive):
        inspect = controls["inspect"]
        with patch.dict(os.environ, REX_BLOCK=B), self.assertRaises(ValueError):
            inspect(archive)
        pages = []
        call = subprocess.run

        def intercept(argv, **kwargs):
            if argv[0] == "/usr/bin/less":
                self.assertEqual(kwargs["env"]["LESSSECURE"], "1")
                pages.append(kwargs["input"])
                return
            return call(argv, **kwargs)

        self.f.put("choices", ["History", "another file", None])
        with (
            patch.object(sys.stdin, "isatty", return_value=True),
            patch.object(sys.stdout, "isatty", return_value=True),
            patch.object(subprocess, "run", side_effect=intercept),
            patch("builtins.print") as output,
            self.assertRaises(controls["Cancel"]),
        ):
            inspect(archive)
        self.assertEqual(pages, [b"SECRET_TRANSCRIPT", b"SECRET_UNTRACKED"])
        self.assertNotIn("SECRET_", str(output.call_args_list))

    def test_cancel(self):
        self.assertIn("Cancelled", self.ui(["move", "original", None], [self.b / "first"]))
        self.assertIn(
            "Cancelled", self.ui(["move", *self.select, "local"], [*self.save, *self.target, "no"])
        )
        self.assertFalse((self.b / "closed").exists())
        self.assertFalse((self.b / "new tree").exists())

    def test_remote_failure(self):
        (self.b / "interrupt").touch()
        target = self.f.put("target", self.f.target)
        target.chmod(0o600)
        out = self.ui(
            ["duplicate", *self.select, "Rex host"],
            [
                *self.save,
                "user@fake",
                target,
                self.b / "stage",
                fixture["TOOL"],
                self.f.env["PATH"],
                "duplicate",
            ],
            True,
        )
        self.assertIn("duplicate failed", out)
        self.assertTrue((self.b / "stage/archive").exists())
        self.assertFalse((self.b / "closed").exists())

    def test_busy(self):
        path = self.b / "processes"
        procs = json.loads(path.read_text())
        procs[B]["name"] = "codex"
        self.f.put("processes", procs)
        out = self.ui(["archive", "original", "Task"], [self.run_dir], True)
        self.assertIn("Exit agents", out)
        self.assertFalse((self.run_dir / "archive").exists())

    def test_version(self):
        cli = self.b / "bin/claug"
        cli.write_text("#!/bin/sh\necho 'claug version outdated'\n")
        pin = runpy.run_path(str(fixture["TOOL"]))["PIN"]
        out = self.ui(["archive", *self.select[:4]], self.save, True)
        self.assertIn(f"Build Claug at {pin}", out)
        self.assertFalse((self.b / "closed").exists())


if __name__ == "__main__":
    unittest.main()
