"""Run with python3 -B tests/rex-review.py. No live agent or GitHub required."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import attention as att
import review


class ReviewTests(unittest.TestCase):
    def test_check_and_review_outcomes(self):
        pr = att.summarize_pr(dict(state="OPEN", statusCheckRollup=[
            {"state": "SUCCESS"}, {"status": "IN_PROGRESS"}, {"conclusion": "FAILURE"}],
            latestReviews=[{"state": "CHANGES_REQUESTED", "body": "comment"}]))
        self.assertEqual(att.checks_label(pr), "CI failed 1/3  Changes requested")
        self.assertTrue(pr["attention"])
        self.assertNotIn("latestReviews", pr)
        pending = att.summarize_pr(dict(state="OPEN", statusCheckRollup=[{"state": "PENDING"}],
                                       reviewRequests=[{}]))
        self.assertEqual(att.checks_label(pending), "CI pending 0/1  Awaiting review")
        self.assertFalse(pending["attention"])
        approved = att.summarize_pr(dict(state="OPEN", statusCheckRollup=[{"conclusion": "SUCCESS"}],
                                        reviewDecision="APPROVED"))
        self.assertEqual(att.checks_label(approved), "CI passed 1/1  Approved")
        self.assertEqual(att.summarize_pr(dict(state="OPEN", statusCheckRollup=[]))["ci"], "No checks")
        self.assertNotIn("attention", att.summarize_pr(dict(state="MERGED", reviewDecision="CHANGES_REQUESTED")))

    @patch.object(review.subprocess, "run")
    @patch.object(review, "inspect_target")
    def test_submit_only_verified_text(self, inspect, run):
        inspect.side_effect = ["\x1b[2mPlaceholder", " hello world"]
        review.deliver("session:1", "block:2", 123, "hello world")
        paste, submit = run.call_args_list
        self.assertEqual(paste.kwargs["input"], "\x1b[200~hello world\x1b[201~")
        self.assertEqual(submit.args[0], ["rex", "send-key", "-s", "session:1", "-b", "block:2", "enter"])

    @patch.object(review.subprocess, "run")
    def test_guard_draft_changed_process_and_bad_input(self, run):
        for bad in ["/exit", "a\nb", "\x1b[200~"]:
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, bad)
        with patch.object(review, "inspect_target", return_value=" existing text"):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi")
        with patch.object(att, "run", side_effect=['{"records":[]}', '{"foreground":{"pid":2}}']):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi")
        run.assert_not_called()
        with patch.object(review, "inspect_target", side_effect=["\x1b[2mPlaceholder", ValueError("exited")]):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi")
        self.assertEqual(run.call_count, 1)

    @patch.object(review, "deliver")
    def test_cancel(self, deliver):
        task = dict(session_id="s", label="demo", panes=[dict(id="b", records=[
            dict(app="codex", state="idle", updated_at="2026-01-01T00:00:00Z", owner={"pid":1})])])
        with patch.object(review, "select", return_value="Review changes"), patch("builtins.input", return_value=""):
            review.follow_up(task)
        deliver.assert_not_called()

    def test_diff_includes_all_layers_and_respects_gitignore(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            def git(*args):
                return review.git(root, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                                  "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null", *args)
            git("init", "-b", "main")
            (root / ".gitignore").write_text("ignore-me\n")
            (root / "edited").write_text("before\n")
            git("add", ".")
            git("commit", "-m", "base")
            git("switch", "-c", "feature")
            (root / "committed").write_text("one\n")
            git("add", "committed")
            git("commit", "-m", "feature")
            (root / "staged").write_text("two\n")
            git("add", "staged")
            (root / "edited").write_text("after\n")
            (root / "new file").write_text("three\n")
            (root / "ignore-me").write_text("ignored\n")
            before = git("status", "--porcelain")
            ref, base = review.comparison(root)
            self.assertEqual(ref, "main")
            entries = review.changes(root, base)
            self.assertEqual({n for n, _, _ in entries}, {"new file", "staged", "committed", "edited"})
            self.assertIn(("new file", "new", True), entries)
            self.assertEqual(git("status", "--porcelain"), before)


if __name__ == "__main__":
    unittest.main()
