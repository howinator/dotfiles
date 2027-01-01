"""Run the native sender as a separate process. No access to live panes."""

import fcntl
import json
import os
import subprocess
import time
import unittest
from uuid import uuid4
from rex_fixture import BIN, Native


class Agent(Native):
    def setUp(self):
        super().setUp()
        self.writer()

    def agent(self, *args, ok=True):
        return json.loads(self.invoke("agent", *args, ok=ok))

    def test_exact_match(self):
        rows = self.agent("list", "--json")
        self.assertEqual(rows[0]["thread"], self.thread)
        self.assertEqual(self.agent("inspect", "--thread", self.thread)["max_cells"], 97)
        self.sessions[0]["panes"].append(dict(self.pane, id="block:second"))
        self.put("sessions", self.sessions)
        self.assertIn("Candidates", self.agent("inspect", "Task", ok=False)["error"])
        self.assertEqual(
            self.agent("send", "--dry-run", "--pane", self.pane["id"], "Hello")["status"], "ready"
        )
        self.assertFalse(self.inbox.exists())
        self.assertFalse(self.calls("send"))

    def test_child_writers_and_guardians(self):
        child = str(uuid4())
        source = dict(subagent=dict(thread_spawn=dict(parent_thread_id=self.thread)))
        self.add_writer(child, parent_thread_id=self.thread, source=source)
        self.add_writer(uuid4(), parent_thread_id=child, source=dict(subagent=dict(other="guardian")))
        self.assertEqual(self.agent("list", "--json")[0]["thread"], self.thread)
        self.add_writer(uuid4(), parent_thread_id=str(uuid4()), source=source)
        self.assertIsNone(self.agent("list", "--json")[0]["thread"])

    def test_side_chat(self):
        self.add_writer(
            uuid4(), thread_source="tui_side_chat", attached_thread=True, forked_from_id=self.thread
        )
        self.assertEqual(self.agent("inspect", "Task", ok=False)["code"], "side_chat")
        self.assertFalse(self.calls("send"))

    def test_retained_side_writer(self):
        self.open_side_chat()
        self.env.update(TEST_MODE="retained", TITLE="Task | dir", DRAFT="keep")
        self.assertEqual(self.agent("inspect", self.thread, ok=False)["code"], "existing_draft")
        del self.env["DRAFT"]
        self.env["TITLE"] = "Other | dir"
        self.agent("inspect", self.thread, ok=False)
        self.assertFalse(self.calls("send"))
        self.env["TITLE"] = "Task | dir"
        row = self.agent("send", "--thread", self.thread, "--wait", "hello")
        self.assertEqual(row["status"], "verified received")
        self.assertEqual(len(self.calls("send-key")), 1)

    def test_side_footer_blocks_even_without_attachment(self):
        self.env["TEST_MODE"] = "side_visible"
        self.assertEqual(self.agent("inspect", self.thread, ok=False)["code"], "side_chat")
        self.assertFalse(self.calls("send"))

    def test_side_switch_before_enter(self):
        self.open_side_chat()
        self.env.update(TEST_MODE="side_switch", TITLE="Task | dir")
        row = self.agent("send", self.thread, "hello", ok=False)
        self.assertFalse(row["safe_to_retry"])
        self.assertEqual(len(self.calls("send")), 1)
        self.assertFalse(self.calls("send-key"))

    def test_side_chat_lifecycle(self):
        writers = self.home / "writers"
        original = writers.read_text()
        self.pane["terminal"] = self.env["TITLE"] = "dir"
        self.put("sessions", self.sessions)
        self.assertEqual(self.agent("list", "--json")[0]["thread"], self.thread)
        self.agent("send", self.thread, "hello", ok=False)
        self.open_side_chat()
        self.assertEqual(self.agent("list", "--json")[0]["thread"], self.thread)
        self.assertEqual(self.agent("send", self.thread, "hello", ok=False)["code"], "side_chat")
        writers.write_text(original)
        self.assertEqual(self.agent("list", "--json")[0]["thread"], self.thread)
        self.env.update(TITLE="Task | dir", DRAFT="keep this")
        self.assertEqual(self.agent("send", self.thread, "hello", ok=False)["code"], "existing_draft")
        self.assertFalse(self.calls("send"))
        self.assertFalse(self.calls("send-key"))

    def test_unknown_writer(self):
        with (self.home / "writers").open("a") as file:
            print("n" + str(self.codex / "thread-writer-locks" / "unexpected.lock"), file=file)
        self.assertIsNone(self.agent("list", "--json")[0]["thread"])
        self.agent("send", "Task", "text", ok=False)
        self.assertFalse(self.calls("send"))

    def test_foreground_guards(self):
        for env, code in [
            ({"DRAFT": "draft"}, "existing_draft"),
            ({"TEST_MODE": "cursor"}, "unsupported_layout"),
            ({"TEST_MODE": "working"}, "rejected"),
            ({"TEST_MODE": "blocked"}, "rejected"),
            ({"TEST_MODE": "unknown"}, "rejected"),
            ({"TITLE": "Action Required | dir"}, "rejected"),
            ({"CODEX_THREAD_ID": self.thread}, "rejected"),
            ({"REX_BLOCK": self.pane["id"]}, "rejected"),
        ]:
            old = self.env
            self.env = dict(old, **env)
            with self.subTest(env=env):
                row = self.agent("send", self.thread, "test", ok=False)
                self.assertEqual(row["code"], code)
                self.assertTrue(row["safe_to_retry"])
            self.env = old
        self.assertFalse(self.calls("send"))

    def test_exclusive(self):
        folder = self.attention / "agents"
        folder.mkdir(parents=True)
        with (folder / (self.pane["id"] + ".lock")).open("a") as file:
            fcntl.flock(file, fcntl.LOCK_EX)
            self.assertIn("Another sender", self.agent("inspect", "Task", ok=False)["error"])

    def test_message_guards(self):
        for msg in ("/quit", "a\nb", "a\x1b", " x", "x ", "x›", "a\u200bb", "界" * 49):
            with self.subTest(msg=msg):
                self.assertEqual(self.agent("send", "Task", msg, ok=False)["status"], "rejected")
        self.assertFalse(self.calls("send"))

    def test_message_width(self):
        message = "界" * 48 + "a"
        self.assertEqual(self.agent("send", "--dry-run", "Task", message)["status"], "ready")
        row = self.agent("send", "Task", message + "b", ok=False)
        self.assertIn("98 cells, 97 available", row["error"])
        self.assertFalse(self.calls("send"))

    def test_single_submission(self):
        source = self.home / "notes.md"
        source.write_text("Very private notes")
        row = self.agent("send", "--file", str(source), "--thread", self.thread, "--wait")
        self.assertEqual(row["status"], "verified received")
        key = row["delivery_id"]
        path = self.inbox / (key + ".md")
        self.assertEqual(path.read_text(), source.read_text())
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.inbox.stat().st_mode & 0o777, 0o700)
        receipt = self.inbox / (key + ".json")
        self.assertNotIn("Very private", receipt.read_text())
        self.assertNotIn("Read ", receipt.read_text())
        self.assertEqual(self.agent("status", key)["status"], "verified received")
        self.assertEqual(len(self.calls("send")), 1)
        self.assertEqual(len(self.calls("send-key")), 1)
        for path in (path, receipt):
            stamp = time.time() - 8 * 86400
            os.utime(path, (stamp, stamp))
        self.assertEqual(self.agent("status"), [])
        self.assertFalse(path.exists())
        self.assertFalse(self.agent("status", key, ok=False)["safe_to_retry"])
        self.agent("status", "../unsafe", ok=False)

    def test_changed_after_paste(self):
        for mode in ("paste_error", "switched", "mismatch"):
            self.env["TEST_MODE"] = mode
            row = self.agent("send", "Task", "text", ok=False)
            self.assertEqual(row["status"], "draft_possible")
            self.assertFalse(row["safe_to_retry"])
            (self.home / "draft").unlink()
        self.assertEqual(len(self.calls("send")), 3)
        self.assertFalse(self.calls("send-key"))

    def test_lost_response(self):
        self.env["TEST_MODE"] = "lost"
        row = self.agent("send", "Task", "test", ok=False)
        self.assertEqual(row["status"], "unknown")
        self.assertFalse(row["safe_to_retry"])
        self.assertEqual(self.agent("status", row["delivery_id"])["status"], "verified received")
        self.assertEqual(len(self.calls("send-key")), 1)

    def test_mismatched_first_turn(self):
        self.env["TEST_MODE"] = "other"
        row = self.agent("send", "Task", "test")
        self.assertEqual(row["status"], "submitted")
        self.assertEqual(self.agent("status", row["delivery_id"])["status"], "submitted")
        self.assertEqual(len(self.calls("send-key")), 1)

    def test_closed_output(self):
        reader, writer = os.pipe()
        os.close(reader)
        try:
            result = subprocess.run(
                [BIN, "agent", "send", "Task", "test"],
                stdout=writer,
                stderr=subprocess.PIPE,
                env=self.env,
                cwd=self.home,
                timeout=8,
            )
        finally:
            os.close(writer)
        row = json.loads(result.stderr)
        self.assertFalse(row["safe_to_retry"])
        self.assertEqual(row["status"], "verified received")
        self.assertEqual(len(self.calls("send-key")), 1)


if __name__ == "__main__":
    unittest.main()
