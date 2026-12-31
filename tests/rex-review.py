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


def screen(text=None):
    bg = "\x1b[48;2;57;57;71m"
    pad = bg + " " * 60 + "\x1b[0m"
    prompt = bg + "› " + ("\x1b[2m" if text is None else "") + (text or "Placeholder").ljust(58)
    return "\r\n".join([pad, prompt, pad, "? for shortcuts"]) + f"\x1b[2;{3+len(text or '')}H"


class ReviewTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        state = patch.object(review.agents, "STATE", Path(folder.name))
        state.start()
        self.addCleanup(state.stop)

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

    @patch.object(review.time, "sleep")
    @patch.object(review.subprocess, "run")
    def test_never_submit_ambiguous_or_altered_composer(self, run, sleep):
        expected = "hello world"
        rendered = screen(expected)
        for bad in (screen("helloworld"), screen("hello  world"), screen(" hello world"),
                    rendered.replace("\r\n?", "\r\nextra draft\r\n?"),
                    rendered.replace("hello world", "hello world\r\nextra draft"),
                    rendered.replace("shortcuts", "unknown"), rendered[:-1],
                    " hello world\nextra", " hello world", screen("hello world!")):
            with self.subTest(bad=bad), patch.object(review, "inspect_target", side_effect=[screen()] + [bad] * 5):
                run.reset_mock()
                with self.assertRaises(ValueError):
                    review.deliver("s", "b", 1, expected, "thread")
                self.assertEqual(run.call_count, 1)
                self.assertEqual(run.call_args.args[0][:2], ["rex", "send"])

    @patch.object(review.time, "sleep")
    @patch.object(review.subprocess, "run")
    def test_working_follow_up_during_redraw(self, run, sleep):
        owner = {"pid": 3}
        message = "merge pr 12 into main"
        for hint in ("", "\r\ntab to queue", "\r\n? for shortcuts"):
            run.reset_mock()
            replies = []
            for frame in (screen(), screen(message)[:-1],
                          screen(message).replace("? for shortcuts", "Model · project" + hint)):
                replies.extend([dict(records=[dict(app="codex", state="working", owner=owner)]),
                                dict(foreground=dict(pid=3, path="/bin/codex")),
                                dict(owner=owner, title="⠋ Test | project"), dict(content=frame)])
            with patch.object(att, "run", side_effect=map(json.dumps, replies)), \
                    patch.object(review.agents, "titles", return_value={"thread": "Test"}), \
                    patch.object(review.agents, "writers", return_value={3: review.agents.Writer("thread", None)}):
                review.deliver("s", "b", 3, message, "thread", allow_working=True)
            self.assertEqual([call.args[0][1] for call in run.call_args_list], ["send", "send-key"])

    def test_working_opt_in_still_rejects_blocked_agents(self):
        for state, allow in [("working", False), ("blocked", True), ("error", True)]:
            records = [dict(app="codex", state=state, owner=dict(pid=3))]
            replies = [dict(records=records), dict(foreground=dict(pid=3, path="/bin/codex"))]
            with patch.object(att, "run", side_effect=map(json.dumps, replies)), self.assertRaises(ValueError):
                review.inspect_target("s", "b", 3, "thread", allow_working=allow)

    @patch.object(review.subprocess, "run")
    @patch.object(review, "inspect_target")
    def test_submit_only_verified_text(self, inspect, run):
        inspect.side_effect = [screen(), screen("hello world")]
        review.deliver("session:1", "block:2", 123, "hello world", "thread")
        paste, submit = run.call_args_list
        self.assertEqual(paste.kwargs["input"], "\x1b[200~hello world\x1b[201~")
        self.assertEqual(submit.args[0], ["rex", "send-key", "-s", "session:1", "-b", "block:2", "enter"])

    @patch.object(review.subprocess, "run")
    def test_wrap_or_extra_placeholder_text_rejected_before_paste(self, run):
        for prompt, text in [(screen(), "a" * 59),
                             (screen().replace("Placeholder", "Placeholder\x1b[0mdraft"), "hello")]:
            with patch.object(review, "inspect_target", return_value=prompt), self.assertRaises(ValueError):
                review.deliver("s", "b", 1, text, "thread")
        run.assert_not_called()
        self.assertTrue(all(review.cells(p) <= 77 for p in review.PROMPTS.values()))

    @patch.object(review.subprocess, "run")
    def test_guard_draft_changed_process_and_bad_input(self, run):
        for bad in ["/exit", "a\nb", "\x1b[200~"]:
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, bad, "thread")
        with patch.object(review, "inspect_target", return_value=" existing text"):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi", "thread")
        with patch.object(att, "run", side_effect=['{"records":[]}', '{"foreground":{"pid":2}}']):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi", "thread")
        run.assert_not_called()
        with patch.object(review, "inspect_target", side_effect=[screen(), ValueError("exited")]):
            with self.assertRaises(ValueError):
                review.deliver("s", "b", 1, "hi", "thread")
        self.assertEqual(run.call_count, 1)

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
