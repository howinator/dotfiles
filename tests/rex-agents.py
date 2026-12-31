"""Exercise the shared transport with synthetic writers and terminal output."""
import argparse
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
import io
import json
import os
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
import project_lead
delivery = cli.delivery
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
        inbox = patch.object(delivery, "INBOX", self.root / "inbox")
        inbox.start()
        self.addCleanup(inbox.stop)
        self.thread = str(uuid4())
        self.pane = dict(id="block:1", block_id="block:1", session_id="session:2", pid=3,
                         thread=self.thread, title="Test", path=self.root / "log", label="shell")
        self.pane["path"].touch()

    def test_live_writer(self):
        folder = self.root / "sessions"
        folder.mkdir()
        def files(thread, source):
            path = folder / f"rollout-test-{thread}.jsonl"
            path.write_text(json.dumps(dict(payload=dict(id=thread, source=source, parent_thread_id=self.thread))))
            return f"n{path}\nn{self.root}/thread-writer-locks/{thread}.lock\n"
        first = "p4\n" + files(self.thread, "cli") + files(str(uuid4()), {"subagent": {"other": "guardian"}})
        ps = "4 3 /bin/codex"
        with patch.object(att, "run", side_effect=[ps, first, ps, first + files(str(uuid4()), "cli"), "", ps, "p4", ""]):
            live = agents.writers({3})
            names = {self.thread: "Test"}
            self.assertEqual(agents.binding(3, "Test | dir", names, live)["thread"], self.thread)
            self.assertIsNone(agents.binding(3, "Test | other | dir", names, live))
            self.assertIsNone(agents.binding(3, "Other | dir", names, live))
            self.assertIsNone(agents.binding(4, "Test | dir", names, live))
            self.assertFalse(agents.writers({3}))
            self.assertFalse(agents.writers({3}))

        # Same-name /new before the new rollout exists. The unpaired lock is decisive.
        switching = first + f"n{self.root}/thread-writer-locks/{uuid4()}.lock\n"
        with patch.object(att, "run", side_effect=[ps, switching, switching]):
            self.assertEqual(agents.writers({3}), {})
        partial = subprocess.CalledProcessError(1, "lsof", output=first)
        with patch.object(att, "run", side_effect=[ps + "\n6 5 /bin/codex", partial, ""]) as run:
            self.assertEqual(agents.writers({3, 5}), live)
            self.assertEqual(run.call_args.args[-1], "6")

    def test_codex_shortened_terminal_title(self):
        prefix = "x" * 45
        name = prefix + " longer task"
        names = {self.thread: name, "other": prefix + " different task"}
        live = {3: agents.Writer(self.thread, self.pane["path"])}
        terminal = prefix + "... | dir"
        for title in (terminal, "⠴ " + terminal, name + " | dir"):
            info = agents.binding(3, title, names, live)
            self.assertEqual((info["thread"], info["title"]), (self.thread, name))
        for title in (terminal[1:], "y" + terminal[1:], prefix + "… | dir", terminal + " | extra"):
            self.assertIsNone(agents.binding(3, title, names, live))
        self.assertIsNone(agents.binding(3, terminal, names, {}))
        self.assertIsNone(agents.binding(3, terminal, {self.thread: prefix + "abc"}, live))

    def test_spawned_writers_must_belong_to_one_cli(self):
        folder = self.root / "sessions"
        folder.mkdir()
        paths = set()

        def add(thread, source, parent=None):
            path = folder / f"rollout-test-{thread}.jsonl"
            meta = dict(id=thread, source=source, parent_thread_id=parent)
            path.write_text(json.dumps(dict(payload=meta)))
            paths.update((path, self.root / "thread-writer-locks" / (thread + ".lock")))
            return path

        def spawn(thread, parent, claimed=None):
            add(thread, {"subagent": {"thread_spawn": {"parent_thread_id": claimed or parent}}}, parent)

        root = add(self.thread, "cli")
        child, nested, guardian, unrelated = (str(uuid4()) for _ in range(4))
        spawn(child, self.thread)
        spawn(nested, child)
        guard = {"subagent": {"other": "guardian"}}
        add(guardian, guard, nested)
        self.assertEqual(agents.writer(paths), agents.Writer(self.thread, root))
        self.assertIsNone(agents.writer(paths - {root}))
        self.assertIsNone(agents.writer(paths | {self.root / "thread-writer-locks" / "unknown.lock"}))
        spawn(child, nested)
        self.assertIsNone(agents.writer(paths))
        spawn(child, unrelated)
        self.assertIsNone(agents.writer(paths))
        spawn(child, self.thread, unrelated)
        self.assertIsNone(agents.writer(paths))
        spawn(child, self.thread)
        add(guardian, guard, unrelated)
        self.assertIsNone(agents.writer(paths))
        add(guardian, {"subagent": {"other": "unknown"}}, nested)
        self.assertIsNone(agents.writer(paths))

    def test_attached_side_chat_and_guardian(self):
        folder = self.root / "sessions"
        folder.mkdir()
        def files(thread, **fields):
            path = folder / f"rollout-test-{thread}.jsonl"
            path.write_text(json.dumps(dict(payload=dict(id=thread, **fields))))
            return [path, self.root / "thread-writer-locks" / (thread + ".lock")]

        main = files(self.thread, source="cli", thread_source="user", forked_from_id=str(uuid4()))
        side = str(uuid4())
        meta = dict(source="cli", thread_source="tui_side_chat", attached_thread=True,
                    forked_from_id=self.thread)
        chat = files(side, **meta)
        guardian = files(str(uuid4()), source={"subagent": {"other": "guardian"}}, parent_thread_id=side)
        paths = guardian + chat + main
        live = agents.writer(paths)
        self.assertEqual(live, agents.Writer(self.thread, main[0], True))
        names = {self.thread: "Main", side: "Other"}
        self.assertIsNone(agents.binding(3, "Other | dir", names, {3: live}))
        self.assertEqual(agents.binding(3, "Main | dir", names, {3: live})["thread"], self.thread)
        self.assertEqual(agents.writer(main), agents.Writer(self.thread, main[0]))
        for invalid in (guardian + main, chat, paths[:-1], main + chat[:1], paths + chat,
                        paths + files(str(uuid4()), source="cli")):
            self.assertIsNone(agents.writer(invalid))
        for change in (dict(forked_from_id=str(uuid4())), dict(forked_from_id=None),
                       dict(attached_thread=1), dict(attached_thread=False), dict(thread_source="user"),
                       dict(source="other")):
            files(side, **dict(meta, **change))
            self.assertIsNone(agents.writer(paths))

    @patch.object(review.time, "sleep")
    @patch.object(subprocess, "run")
    def test_side_chat_focus_and_switches(self, run, sleep):
        main = {3: agents.Writer(self.thread, self.pane["path"])}
        both = {3: agents.Writer(self.thread, self.pane["path"], True)}
        def call(*args):
            return json.dumps({
                "program_status": dict(records=[dict(app="codex", state="idle", owner=dict(pid=3))]),
                "process": dict(foreground=dict(pid=3, path="/bin/codex")),
                "title": dict(owner=dict(pid=3), title="Test | here"),
                "format": dict(content=screen("hello" if run.called else None)),
            }[args[-2]])

        # Even a matching title, cursor and exact draft cannot establish focus.
        for switch in range(5):
            run.reset_mock()
            with patch.object(att, "run", side_effect=call), patch.object(agents, "titles", return_value={self.thread: "Test"}), \
                    patch.object(agents, "writers", side_effect=[main]*switch + [both]):
                def send():
                    review.deliver("s", "b", 3, "hello", self.thread, transition=lambda phase: None)
                if switch < 4:
                    with self.assertRaisesRegex(ValueError, "Close /btw"):
                        send()
                else:
                    send()
                self.assertEqual([c.args[0][1] for c in run.call_args_list],
                                 [] if switch < 2 else ["send"] if switch < 4 else ["send", "send-key"])

    def test_duplicate_titles_and_moved_pane(self):
        panes = [self.pane, dict(self.pane, id="block:2", thread="other")]
        args = argparse.Namespace(thread=None, pane=None, target="Test")
        with self.assertRaisesRegex(ValueError, "Candidates"):
            cli.resolve(panes, args)
        args = argparse.Namespace(thread=None, pane="block:2", target=None)
        self.assertEqual(cli.resolve(panes, args)["thread"], "other")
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
                    patch.object(agents, "writers", return_value={3: agents.Writer("other", self.root)}), self.assertRaises(ValueError):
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
        src.write_text("https://github.com/example/app/pull/1234567\n" + "long line\n" * 900)
        calls = []
        def receive(args, **kwargs):
            calls.append(args[1])
            if args[1] == "send":
                self.text = kwargs["input"][6:-6]
                if len(calls) > 1:
                    return
                self.assertTrue(self.text.endswith("and only acknowledge."))
                copy = delivery.INBOX / Path(self.text.split()[1].rstrip(".")).name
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
            receipt = json.loads(out.getvalue())
            self.assertEqual(receipt["status"], "verified received")
            self.assertEqual(calls, ["send", "send-key"])
            self.assertIn(receipt["delivery_id"] + ".md", self.text)

            # The reviewer explicitly sends a second prompt after the composer clears.
            action = project_lead.review_action(1234567).replace("DELIVERY_ID", receipt["delivery_id"])
            self.text = None
            with patch.object(sys, "argv", ["rex-agent", "send", "--thread", receipt["thread"], "--wait", action]), \
                    patch("sys.stdout", new_callable=io.StringIO) as followup:
                cli.main()
            result = json.loads(followup.getvalue())
            self.assertEqual(result["status"], "verified received")
            self.assertNotEqual(result["delivery_id"], receipt["delivery_id"])
            self.assertFalse(result["handoff"])
            self.assertEqual(self.text, f"Fix per {receipt['delivery_id']}.md, test, push #1234567 for re-review. No merge.")
        self.assertEqual(calls, ["send", "send-key"] * 2)

    def test_interrupted_file_send(self):
        src = self.root / "input.md"
        src.write_text("Private notes")
        for fail, expected in [(1, "draft_possible"), (2, "unknown")]:
            with patch.object(sys, "argv", ["rex-agent", "send", "--thread", self.thread, "--file", str(src), "--wait"]), \
                    patch.object(att, "run", return_value="[]"), patch.object(agents, "annotate", return_value=[self.pane]), \
                    patch.object(review, "inspect_target") as inspect, \
                    patch.object(delivery.secrets, "token_hex", return_value=str(fail)*20), \
                    patch.object(subprocess, "run", side_effect=[None]*(fail-1) + [KeyboardInterrupt()]) as run, \
                    patch("sys.stdout", new_callable=io.StringIO) as out:
                inspect.side_effect = lambda *args: screen(run.call_args.kwargs["input"][6:-6] if run.called else None)
                with self.assertRaises(SystemExit):
                    cli.main()
                result = json.loads(out.getvalue())
                key = result["delivery_id"]
                self.assertEqual(delivery.status(key)["status"], expected)
                self.assertFalse(result["safe_to_retry"])
                copy = delivery.INBOX / (key + ".md")
                self.assertEqual(copy.read_bytes(), src.read_bytes())
                self.assertNotIn("Private notes", (delivery.INBOX / (key + ".json")).read_text())
                if fail == 2:
                    message = run.call_args_list[0].kwargs["input"][6:-6]
                    item = dict(role="user", content=[dict(type="input_text", text=message)])
                    self.pane["path"].write_text(json.dumps(dict(type="response_item", payload=item)) + "\n")
                    self.assertEqual(delivery.status(key)["status"], "verified received")
        with patch.object(delivery.time, "time", return_value=result["expires"] + 60):
            delivery.expire()
        self.assertFalse(list(delivery.INBOX.iterdir()))
        self.assertTrue(src.exists())

    def test_post_submit_output(self):
        def submit(*args, transition, **kwargs):
            for phase in ("draft_possible", "unknown", "submitted"):
                transition(phase)

        class BrokenOutput(io.StringIO):
            def write(self, text):
                raise OSError("output failed")

        self.pane["title"] = "Résumé"
        with patch.object(sys, "argv", ["rex-agent", "send", "--thread", self.thread, "Hi"]), \
                patch.object(att, "run", return_value="[]"), patch.object(agents, "annotate", return_value=[self.pane]), \
                patch.object(review, "deliver", side_effect=submit) as send, patch.object(delivery.time, "sleep"):
            raw = io.BytesIO()
            with patch("sys.stdout", io.TextIOWrapper(raw, encoding="ascii", write_through=True)):
                cli.main()
                result = json.loads(raw.getvalue())
                self.assertEqual(result["title"], "Résumé")
                self.assertEqual(result["status"], "submitted")
                self.assertFalse(result["safe_to_retry"])
            with patch("sys.stdout", BrokenOutput()), patch("sys.stderr", new_callable=io.StringIO) as err:
                with self.assertRaises(SystemExit):
                    cli.main()
                result = json.loads(err.getvalue())
                self.assertEqual(delivery.status(result["delivery_id"])["status"], "submitted")
                self.assertEqual(result["status"], "submitted")
                self.assertFalse(result["safe_to_retry"])
            self.assertEqual(send.call_count, 2)

    def test_pending_rename(self):
        with patch.object(att, "run", side_effect=['{"block":{"label":"shell"}}', '{"foreground":{"pid":3}}', KeyboardInterrupt()]):
            with self.assertRaises(KeyboardInterrupt):
                agents.sync_label(self.pane)
        with patch.object(att, "run") as run:
            agents.sync_label(dict(self.pane, label="Manual"))
            run.assert_not_called()
            run.side_effect = ['{"block":{"label":"Test"}}', '{"foreground":{"pid":3}}', ""]
            agents.sync_label(dict(self.pane, label="Test", title="Next"))
            self.assertEqual(run.call_args.args[-1], "Next")

    def test_resumed_terminal(self):
        # Sanitized VT capture from a resumed 80-column embedded Codex pane.
        rule = "\x1b[0m\x1b[38;2;128;128;128m" + "─"*80 + "\x1b[0m"
        rows = [rule, "\x1b[0m\x1b[1m›\x1b[0m \x1b[0m\x1b[2mAsk Codex to do anything\x1b[0m", rule,
                "  \x1b[0m\x1b[38;2;246;226;183mModel medium\x1b[0m · \x1b[0m\x1b[38;2;171;223;167m~/project\x1b[0m"
                " · \x1b[0m\x1b[38;2;137;180;250mExample\x1b[0m",
                "  \x1b[0m\x1b[1m←\x1b[0m for agents · \x1b[0m\x1b[1m?\x1b[1C\x1b[0mfor\x1b[1Cshortcuts\x1b[23C⚠"
                "\x1b[1C\x1b[0m\x1b[38;2;196;167;103m1 warning\x1b[1C\x1b[0m·\x1b[1Cf2 to view"]
        raw = "\r\n"*19 + "\r\n".join(rows) + "\x1b[21;3H"
        self.assertEqual(review.composer(raw), ("", 80))
        self.assertIsNone(review.composer(raw.replace("21;3H", "21;4H")))

    def test_receipt_scope(self):
        attempt = delivery.Delivery(self.pane, "message", None)
        def append(text):
            item = dict(role="user", content=[dict(type="input_text", text=text)])
            with self.pane["path"].open("a") as stream:
                stream.write(json.dumps(dict(type="response_item", payload=item)) + "\n")
        append("message")
        for phase in ("draft_possible", "unknown", "submitted"):
            attempt.transition(phase)
        append("another turn")
        append("message")
        self.assertEqual(delivery.status(attempt.key)["status"], "submitted")
        with self.assertRaises(ValueError):
            delivery.status("../invalid")

    def test_layout_diagnostics(self):
        for raw, reason in [(screen("draft"), "existing_draft"),
                            (screen().replace("2;3H", "2;5H"), "unsupported_layout"),
                            (screen().replace("Ask anything", "Ask anything\x1b[0m  extra"), "unsupported_layout")]:
            with patch.object(review, "inspect_target", return_value=raw), self.assertRaises(review.ComposerError) as err:
                review.deliver("s", "b", 3, None, self.thread, dry_run=True)
            self.assertEqual(err.exception.code, reason)

    def test_shared_session_setup_warning(self):
        rex = self.root / "rex"
        rex.write_text("""#!/bin/sh
case "$*" in
  *whoami*) echo '{"session_id":"s","block_id":"b","window_id":"w"}' ;;
  *' do '*) echo "[{\\"codex\\":$SIBLING}]" ;;
  'skill status --json') echo "$STATUS" ;;
  *) echo "$@"; echo; cat <<'END'
The Rex setup for this agent is out of date. Suggest running `rex skill setup`
to update it.
END
esac
""")
        rex.chmod(0o700)
        env = dict(HOME=str(self.root), PATH=str(self.root) + ":" + os.environ["PATH"],
                   REX_BLOCK="b", SIBLING="true")
        skill = dict(kind="skill", state="current")

        def run():
            env["STATUS"] = json.dumps(dict(harnesses=[dict(id="codex", session_naming=True, items=[skill])]))
            return subprocess.check_output(["sh", ROOT / ".config/rex/session-start.sh"], env=env, text=True)

        self.assertEqual(run(), "__internal session-start --agent codex --feature-session-naming=false\n")
        skill["state"] = "outdated"
        self.assertIn("rex skill setup", run())
        skill["state"] = "current"
        env["SIBLING"] = "false"
        self.assertIn("--agent codex\n\nThe Rex setup", run())

    def test_hook_without_rex_context(self):
        rex = self.root / "rex"
        rex.write_text('#!/bin/sh\necho "$@"\n')
        rex.chmod(0o700)
        output = subprocess.check_output(["/bin/sh", ROOT / ".config/rex/session-start.sh"],
                                         env={"PATH": str(self.root)}, text=True)
        self.assertEqual(output, "__internal session-start --agent codex\n")


if __name__ == "__main__":
    unittest.main()
