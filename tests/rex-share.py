"""Run with python3 -B tests/rex-share.py."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import share


class ShareTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cloud = Path(tmp.name) / "Rex"
        self.local = Path(tmp.name) / "local"
        self.pane = dict(codex=True, id="b", pid=123)
        self.sessions = [dict(label="test/one  ⟦✅⟧", session_id="s",
                              panes=[self.pane, dict(id="shell")])]
        self.sync()
        self.folder = self.cloud / (self.cloud / "sessions.txt").read_text()
        (self.folder / "test\n$bad.jpg").write_text("image")
        (self.folder / "two.pdf").write_text("pdf")

    def sync(self):
        share.sync(self.sessions, ("s", "b"), self.cloud, self.local)

    def test_pilot_excludes_other_panes_and_sessions(self):
        self.sessions[0]["panes"].append(dict(self.pane, id="other"))
        self.sessions.append(dict(self.sessions[0], session_id="other"))
        with patch.object(share.review, "inspect_target", return_value=""):
            self.sync()
        self.assertEqual((self.cloud / "sessions.txt").read_text(), self.folder.name)

    @patch.object(share.subprocess, "run")
    @patch.object(share.review, "inspect_target", return_value="")
    def test_wait_then_paste_once(self, inspect, run):
        for prompt in (None, ("draft", 80)):
            with patch.object(share.review, "composer", return_value=prompt):
                self.sync()
            run.assert_not_called()
        self.sessions[0]["label"] = "renamed"
        with patch.object(share.review, "composer", return_value=("", 80)):
            self.sync()
            self.sync()
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0], ["rex", "send", "-s", "s", "-b", "b"])
        paste = run.call_args.kwargs["input"]
        self.assertNotIn("$bad", paste)
        batch = Path(paste[6:-7])
        self.assertEqual(sorted(p.read_text() for p in batch.iterdir()), ["image", "pdf"])

    @patch.object(share.review, "inspect_target")
    def test_replaced_agent_never_receives_old_files(self, inspect):
        self.pane["pid"] += 1
        self.sync()
        inspect.assert_not_called()
        self.assertTrue(self.folder.exists())


unittest.main()
