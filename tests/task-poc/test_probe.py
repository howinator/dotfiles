"""Offline checks for the Claude handoff. Run with python3 -B tests/task-poc/test_probe.py."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import probe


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

    def test_signed_out_leaves_no_project_file(self):
        with patch.object(probe, "claude_home", return_value=self.home), \
                patch.object(probe, "run", return_value='{"loggedIn":false}'), \
                self.assertRaises(RuntimeError):
            probe.resume("claude", self.record, self.state, self.cwd, live=True)
        self.assertFalse(self.home.exists())


if __name__ == "__main__":
    unittest.main()
