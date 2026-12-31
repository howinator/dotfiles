"""Offline checks for session handoffs. Run with python3 -B tests/task-poc/test_probe.py."""
import json
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import patch

import probe


class HistoryChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cwd = Path(tmp.name) / "new checkout"
        self.cwd.mkdir()
        (self.cwd / "data").write_text("fresh-value\n")

    def test_opencode_requires_actual_reply_and_linked_read(self):
        prompt = dict(role="user", content=[dict(type="text", text=json.dumps(probe.FIRST))])
        ack = dict(role="assistant", content=[dict(type="text", text="ACK")])
        request = dict(role="user", content=probe.NEXT)
        call = dict(role="assistant", content=[dict(type="tool_use", id="read", name="read",
                                                     input=dict(filePath="data"))])
        result = dict(type="tool_result", tool_use_id="read",
                      content=f"<path>{self.cwd / 'data'}</path>\n<content>1: fresh-value\n</content>")
        reply = dict(role="user", content=[result])
        history = [prompt, ack, request, call, reply]
        self.assertTrue(probe.matches_history(history, self.cwd, True))
        invalid = [
            [dict(role="user", content=probe.FIRST + probe.NEXT + "fresh-value")],
            [prompt, request, call, reply],
            [prompt, dict(ack, role="user"), request, call, reply],
            [prompt, dict(ack, content="no ACK"), request, call, reply],
            [prompt, ack, call, reply, request],
            history[:-1], history[:-1] + [dict(reply, role="assistant")],
            history[:3] + [dict(call, content=[dict(call["content"][0], input=dict(filePath="other"))]), reply],
        ]
        for change in (dict(is_error=True), dict(tool_use_id="other"), dict(content="stale"),
                       dict(type="text", text="fresh-value")):
            invalid.append(history[:-1] + [dict(reply, content=[dict(result, **change)])])
        for messages in invalid:
            with self.subTest(messages=messages):
                self.assertFalse(probe.matches_history(messages, self.cwd, True))

    def test_claude_requires_two_distinct_completed_reads(self):
        def read(name, value, call_id):
            call = dict(type="tool_use", name="Read", id=call_id, input=dict(file_path=name))
            result = dict(type="tool_result", tool_use_id=call_id, content=f"1\t{value}\n2\t")
            return [dict(role="assistant", content=[call]), dict(role="user", content=[result])]

        ack = dict(role="assistant", content="ACK")
        history = [dict(role="user", content=probe.FIRST), ack, dict(role="user", content="Read previous"),
                   *read("previous", "remembered", "past"), ack, dict(role="user", content=probe.NEXT),
                   *read("data", "fresh-value", "now")]
        self.assertTrue(probe.matches_history(history, self.cwd, True, "remembered"))
        for invalid in (
            history[:5] + history[6:],
            history[:5] + [dict(ack, role="user")] + history[6:],
            history[:5] + [dict(ack, content="missing")] + history[6:],
            history[:3] + read("previous", "stale", "past") + history[5:],
            history[:7] + read("data", "fresh-value", "past"),
            history[:7] + read("data", "stale", "now"),
        ):
            with self.subTest(invalid=invalid):
                self.assertFalse(probe.matches_history(invalid, self.cwd, True, "remembered"))

    def test_codex_requires_completed_absolute_read_before_answer(self):
        start = dict(type="thread.started", thread_id="thread")
        cmd = probe.read_command(self.cwd)
        read = dict(type="command_execution", status="completed", exit_code=0,
                    command=shlex.join(["/bin/zsh", "-lc", cmd]), aggregated_output="fresh-value\n")
        done = dict(type="item.completed", item=read)
        answer = dict(type="item.completed", item=dict(type="agent_message", phase="final_answer",
                                                       text="random-code fresh-value"))
        probe.verify_codex([start, done, answer], self.cwd, "thread", "random-code")
        invalid = [[start, answer], [start, answer, done], [start, dict(done, type="item.started"), answer],
                   [dict(start, thread_id="other"), done, answer],
                   [start, done, dict(answer, item=dict(answer["item"], text="fresh-value"))]]
        for change in (dict(status="failed"), dict(exit_code=1), dict(aggregated_output="wrong"),
                       dict(command="cat data"), dict(command="echo fresh-value"),
                       dict(command=cmd + " || true"), dict(command=probe.read_command(self.cwd.parent))):
            invalid.append([start, dict(done, item=dict(read, **change)), answer])
        for events in invalid:
            with self.subTest(events=events), self.assertRaises(RuntimeError):
                probe.verify_codex(events, self.cwd, "thread", "random-code")


class ClaudeHandoff(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cwd = Path(tmp.name) / "replacement" / "src"
        self.cwd.mkdir(parents=True)
        (self.cwd / "data").write_text("edit-456\n")
        self.state = Path(tmp.name) / "new-claude"
        self.home = Path(tmp.name) / "live"
        self.record = dict(id="fixture", messages=[dict(uuid="first"), dict(uuid="reply")])

    def history(self, path="data", **changes):
        context = dict(sessionId="fixture", cwd=str(self.cwd))
        call = dict(type="tool_use", id="read", name="Read", input=dict(file_path=path))
        result = dict(type="tool_result", tool_use_id="read")
        file = dict(filePath=path, content="edit-456\n")
        request = dict(context, type="assistant", message=dict(content=[call]))
        response = dict(context, type="user", message=dict(content=[result]),
                        toolUseResult=dict(file=file))
        response.update(changes)
        return [request, response]

    def test_requires_matching_read(self):
        for path in ("data", str(self.cwd / "data")):
            probe.verify_claude_read(self.history(path), self.cwd, "fixture")
        for bad in (
            self.history("../data"),
            self.history(sessionId="unrelated"),
            self.history(cwd=str(self.cwd.parent)),
            self.history(toolUseResult=dict(file=dict(filePath="data", content="stage-381\n"))),
            self.history(toolUseResult=dict(file=dict(filePath="../data", content="edit-456\n"))),
            self.history(message=dict(content=[dict(type="tool_result", tool_use_id="other")])),
            self.history(message=dict(content=[dict(type="tool_result", tool_use_id="read", is_error=True)])),
            self.history(type="api-request-blob"),
        ):
            with self.subTest(result=bad), self.assertRaises(RuntimeError):
                probe.verify_claude_read(bad, self.cwd, "fixture")

    def test_only_previous_read_is_exported(self):
        question = f"Read {self.cwd / 'previous'}"
        value = "12ab34cd56ef7890"
        ack = [dict(type="text", text="ACK")]
        call = dict(type="tool_use", id="call", name="Read",
                    input=dict(file_path=str(self.cwd / "previous")))
        result = dict(type="tool_result", tool_use_id="call", content=f"1\t{value}\n2\t")
        log = []
        for i, content in enumerate([probe.FIRST, ack, question, [call], [result], ack]):
            role = "assistant" if i % 2 else "user"
            log.append(dict(type=role, uuid=str(i), sessionId="fixture", local="private",
                            message=dict(role=role, content=content)))
        seed = probe.claude_messages(log, self.cwd, question, value)
        self.assertEqual([m["parentUuid"] for m in seed], [None, "0", "1", "2", "3", "4"])
        self.assertEqual(seed[4]["message"]["content"], [result])
        self.assertEqual(json.dumps(seed).count(value), 1)
        self.assertNotIn(str(self.cwd), json.dumps(seed))
        self.assertNotIn("private", json.dumps(seed))

        for change in (dict(tool_use_id="other"), dict(is_error=True), dict(content="unrelated")):
            log[4]["message"]["content"] = [dict(result, **change)]
            with self.subTest(change=change), self.assertRaises(AssertionError):
                probe.claude_messages(log, self.cwd, question, value)

    def test_live_after_loopback_never_overwrites_history(self):
        self.state.mkdir()
        path = probe.claude_path(self.home, self.cwd, "fixture")

        def complete(cwd, prompt, sid):
            with path.open("a") as f:
                for row in self.history():
                    print(json.dumps(row), file=f)
            return sid, "parrot-313 edit-456"

        with patch.object(probe, "claude_home", return_value=self.home), \
                patch.object(probe, "run", return_value='{"loggedIn":true}'), \
                patch.object(probe, "claude_turn", side_effect=complete) as cli:
            probe.resume("claude", self.record, self.state, self.cwd, live=True)
            before = path.read_bytes()
            with self.assertRaises(FileExistsError):
                probe.resume("claude", self.record, self.state, self.cwd, live=True)
            self.assertEqual(path.read_bytes(), before)
            cli.assert_called_once()

    def test_live_retry_only_with_byte_identical_untouched_seed(self):
        path = probe.claude_path(self.home, self.cwd, "fixture")
        with patch.object(probe, "claude_home", return_value=self.home), \
                patch.object(probe, "run", return_value='{"loggedIn":true}'), \
                patch.object(probe, "claude_turn", side_effect=TimeoutError) as cli:
            for _ in range(2):
                with self.assertRaises(TimeoutError):
                    probe.resume_claude(self.record, self.state, self.cwd, live=True)
            seed = path.read_bytes()
            for modified in (seed + b"\n", seed[:-1], seed.replace(b"first", b"other"), b""):
                path.write_bytes(modified)
                with self.assertRaises(FileExistsError):
                    probe.resume_claude(self.record, self.state, self.cwd, live=True)
                self.assertEqual(path.read_bytes(), modified)
            path.unlink()
            other = self.cwd / "other"
            other.write_bytes(seed)
            path.symlink_to(other)
            with self.assertRaises(FileExistsError):
                probe.resume_claude(self.record, self.state, self.cwd, live=True)
            self.assertEqual(cli.call_count, 2)

    def test_signed_out_leaves_no_project_file(self):
        with patch.object(probe, "claude_home", return_value=self.home), \
                patch.object(probe, "run", return_value='{"loggedIn":false}'), \
                self.assertRaises(RuntimeError):
            probe.resume("claude", self.record, self.state, self.cwd, live=True)
        self.assertFalse(self.home.exists())


if __name__ == "__main__":
    unittest.main()
