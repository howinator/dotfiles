"""Exercise the shared transport with synthetic writers and terminal output."""
import argparse
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
spec = spec_from_loader("cli", SourceFileLoader("cli", str(ROOT / "scripts/rex-agent")))
cli = module_from_spec(spec)
spec.loader.exec_module(cli)
agents, review, att = cli.agents, cli.review, cli.att


def screen(text=None):
    rule = "\x1b[0m\x1b[38;2;128;128;128m" + "─"*80 + "\x1b[0m"
    line = "\x1b[0m\x1b[1m›\x1b[1C\x1b[0m" + (text.replace(" ", "\x1b[1C") if text else "\x1b[2mAsk anything\x1b[0m")
    rows = [rule, line, rule, "Model · here", "warning" if text else "? for shortcuts"]
    return "\r\n".join(rows) + f"\x1b[2;{3 + len(text or '')}H"


class Agents(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        env = patch.multiple(agents, STATE=self.root / "state", CODEX=self.root)
        env.start()
        self.addCleanup(env.stop)
        self.thread = str(uuid4())
        self.pane = dict(id="block:1", block_id="block:1", session_id="session:2", pid=3,
                         thread=self.thread, title="Test", path=self.root / "log", label="shell")
        self.pane["path"].touch()

    def test_live_writer(self):
        folder = self.root / "sessions"
        folder.mkdir()
        def files(thread, source):
            path = folder / f"rollout-test-{thread}.jsonl"
            path.write_text(json.dumps(dict(payload=dict(id=thread, source=source))))
            return f"n{path}\nn{self.root}/thread-writer-locks/{thread}.lock\n"
        first = "p4\n" + files(self.thread, "cli") + files(str(uuid4()), {"subagent": "guardian"})
        ps = "4 3 /bin/codex"
        with patch.object(att, "run", side_effect=[ps, first, ps, first + files(str(uuid4()), "cli"), ps, "p4"]):
            live = agents.writers({3})
            names = {self.thread: "Test"}
            self.assertEqual(agents.binding(3, "Test | dir", names, live)["thread"], self.thread)
            self.assertIsNone(agents.binding(3, "Other | dir", names, live))
            self.assertIsNone(agents.binding(4, "Test | dir", names, live))
            self.assertFalse(agents.writers({3}))
            self.assertFalse(agents.writers({3}))

    def test_duplicate_titles_and_moved_pane(self):
        panes = [self.pane, dict(self.pane, id="block:2", thread="other")]
        args = argparse.Namespace(thread=None, pane=None, target="Test")
        with self.assertRaisesRegex(ValueError, "Candidates"):
            cli.resolve(panes, args)
        args.thread = self.thread
        self.pane["session_id"] = "session:3"
        self.assertEqual(cli.resolve(panes, args)["session_id"], "session:3")
        with self.assertRaises(ValueError):
            cli.resolve([], args)

    def test_labels(self):
        with patch.object(att, "run") as run:
            for old, new in [("shell", "Test"), ("Test", "Renamed")]:
                run.side_effect = [json.dumps(dict(block=dict(label=old))), '{"foreground":{"pid":3}}', ""]
                agents.sync_label(dict(self.pane, label=old, title=new))
                run.assert_called_with("rex", "block", "rename", "-s", "session:2", "--", "block:1", new)
            run.reset_mock()
            agents.sync_label(dict(self.pane, label="Manual"))
            run.assert_not_called()

    def test_busy_and_switched_thread(self):
        for state, title in [("working", "Test"), ("blocked", "Test"), ("idle", "Action Required"), ("idle", "Test")]:
            owner = dict(pid=3)
            replies = [dict(records=[dict(app="codex", state=state, owner=owner)]),
                       dict(foreground=dict(pid=3, path="/bin/codex")), dict(owner=owner, title=title+" | here")]
            with patch.object(att, "run", side_effect=map(json.dumps, replies)), \
                    patch.object(agents, "titles", return_value={"other":"Test"}), \
                    patch.object(agents, "writers", return_value={3: ("other", self.root)}), self.assertRaises(ValueError):
                review.inspect_target("s", "b", 3, self.thread)

    @patch.object(review.time, "sleep")
    @patch.object(review.subprocess, "run")
    def test_guards(self, run, sleep):
        def send():
            review.deliver("s", "b", 3, "hello world", self.thread)
        with agents.lock("b"), self.assertRaisesRegex(ValueError, "Another sender"):
            send()
        with patch.object(att, "BLOCK", "b"), self.assertRaisesRegex(ValueError, "yourself"):
            send()
        run.assert_not_called()
        for changed in [screen("[Pasted Content 11 chars]"), ValueError("changed")]:
            with patch.object(review, "inspect_target", side_effect=[screen(), changed]), self.assertRaisesRegex(ValueError, "No Enter"):
                send()
            self.assertEqual(run.call_count, 1)
            run.reset_mock()
        run.side_effect = [None, subprocess.TimeoutExpired("rex", 6)]
        with patch.object(review, "inspect_target", side_effect=[screen(), screen("hello world")]), self.assertRaisesRegex(ValueError, "unknown"):
            send()
        self.assertEqual(run.call_count, 2)

    @patch.object(review.time, "sleep")
    def test_file_receipt(self, sleep):
        src = self.root / "input.md"
        src.write_text("long line\n" * 900)
        calls = []
        def receive(args, **kwargs):
            calls.append(args[1])
            if args[1] == "send":
                self.text = kwargs["input"][6:-6]
                copy = Path(self.text.split()[1])
                self.addCleanup(copy.unlink, missing_ok=True)
                self.assertEqual(copy.stat().st_mode & 0o777, 0o600)
                self.assertEqual(copy.read_bytes(), src.read_bytes())
            else:
                event = dict(type="response_item", payload=dict(role="user", content=[dict(type="input_text", text=self.text)]))
                with self.pane["path"].open("a") as stream:
                    stream.write(json.dumps(event)+"\n")
        self.text = None
        with patch.object(sys, "argv", ["rex-agent", "send", "Test", "--file", str(src)]), \
                patch.object(att, "run", return_value="[]"), patch.object(agents, "annotate", return_value=[self.pane]), \
                patch.object(review, "inspect_target", side_effect=lambda *a: screen(self.text)), \
                patch.object(subprocess, "run", side_effect=receive), patch("sys.stdout", new_callable=io.StringIO) as out:
            cli.main()
            self.assertEqual(json.loads(out.getvalue())["status"], "verified received")
        self.assertEqual(calls, ["send", "send-key"])

    def test_hook_without_rex_context(self):
        rex = self.root / "rex"
        rex.write_text('#!/bin/sh\necho "$@"\n')
        rex.chmod(0o700)
        output = subprocess.check_output(["/bin/sh", ROOT / ".config/rex/session-start.sh"],
                                         env={"PATH": str(self.root)}, text=True)
        self.assertEqual(output, "__internal session-start --agent codex\n")


if __name__ == "__main__":
    unittest.main()
