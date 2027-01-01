"""Resume verified review forks in a separate read-only tab on the requesting client."""

import fcntl
import json
from importlib import import_module
import os
import subprocess
import time
import unittest
from uuid import uuid4

board = import_module("rex-native-board")


class Chat(board.BoardFixture):
    def setUp(self):
        super().setUp()
        self.env["GIT_ALLOW_PROTOCOL"] = "file"
        (self.bin / "git").unlink()
        self.source = self.home / "source with spaces"
        self.source.mkdir()
        self.git("init", "-q", "-b", "main")
        self.git("commit", "--allow-empty", "-m", "Reviewed")
        self.head = self.git("rev-parse", "HEAD")
        self.git("commit", "--allow-empty", "-m", "Advanced")
        self.owner["repo"] = str(self.source)
        self.fork = str(uuid4())
        self.path = self.codex / f"sessions/2026/11/01/rollout-test-{self.fork}.jsonl"
        self.path.parent.mkdir(parents=True)
        self.meta = dict(id=self.fork, source="exec", forked_from_id=self.thread)
        self.put(self.path, dict(type="session_meta", payload=self.meta))
        self.lock = self.codex / "thread-writer-locks" / (self.fork + ".lock")
        self.job = dict(
            id="done",
            state="Passed",
            summary="Tests passed",
            thread=self.fork,
            url=board.URL,
            owners=["owner"],
            agent=self.agent,
            head=self.head,
            base="main",
            base_oid=board.reviews.BASE,
            merge=True,
            consumed=True,
        )
        self.p["reviews"] = dict(done=self.job)
        self.checkout = self.dir / "review-chats/done/checkout"

    def git(self, *args, root=None):
        return subprocess.check_output(
            ["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Test", *args],
            cwd=root or self.source,
            env=self.env,
            text=True,
            stderr=subprocess.PIPE,
        ).strip()

    def press(self, mode="pr"):
        self.before_open = len(self.calls("-C"))
        self.paste(mode, "c")

    def wait_open(self, ui):
        ui.see("✓ Opened reviewer chat")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            calls = self.calls("-C")[self.before_open :]
            if any(
                c[:4] == ["-C", "client:one", "do", "session.select"] and "window_id=window:new" in c
                for c in calls
            ):
                return
            time.sleep(0.05)
        self.fail("Reviewer was not selected on client:one")

    def new_windows(self):
        return [c for c in self.calls("window") if c[1] == "new"]

    def open_chat(self):
        ui = self.start()
        ui.send("\t")
        # Drain the PR repaint before polling for selection outside the PTY.
        ui.see("Open reviewer in Codex")
        self.press()
        self.wait_open(ui)
        self.assertTrue(any("window_id=window:new" in c for c in self.calls("-C")))
        return ui

    def test_reused_approval_opens_original_chat(self):
        self.job.update(merge=False)
        self.p["reviews"]["retry"] = dict(self.job, id="retry", merge=True,
                                         state="Merge blocked", reused_review="done",
                                         reviewed_head=self.head, reviewed_base_oid=self.job["base_oid"],
                                         head="c"*40, base_oid="d"*40)
        ui = self.open_chat()
        self.assertTrue(self.checkout.exists())
        self.assertFalse((self.dir / "review-chats/retry").exists())
        ui.send("q")
        self.finish(ui)

    def test_claude_chat_uses_original_session_and_model(self):
        self.job.update(settings=dict(provider="claude",model="opus"))
        (self.checkout.parent / "claude").mkdir(parents=True)
        ui = self.start()
        ui.send("\t")
        ui.see("Open reviewer in Claude")
        self.press()
        self.wait_open(ui)
        (args,) = self.new_windows()
        self.assertIn("--safe-mode", args)
        self.assertEqual(args[-3:], ["opus", "--resume", self.fork])
        self.assertFalse(self.checkout.exists())
        ui.send("q")
        self.finish(ui)

    def test_chat_handoff_only_explicit_user_messages(self):
        def append(kind, message):
            with self.path.open("a") as stream:
                stream.write("\n" + json.dumps(dict(type="event_msg", payload=dict(
                    type=kind, message=message))) + "\n")
        prefix = "Remember for next review: "
        append("user_message", prefix + "inherited")
        ui = self.open_chat()
        self.assertIn("Tests passed", (self.checkout.parent / "history.txt").read_text())
        append("agent_message", prefix + "assistant")
        append("user_message", "ordinary discussion")
        append("user_message", prefix + "keep checkout detached")
        note = self.invoke("project", "reviews", "--pr", board.URL, "--handoff")
        self.assertIn("keep checkout detached", note)
        for text in ["inherited", "ordinary discussion", "assistant"]:
            self.assertNotIn(text, note)
        ui.send("q")
        self.finish(ui)

    def test_history_verifies_each_chat_and_refreshes_ambiguous_paths(self):
        def add(name, parent):
            thread = str(uuid4())
            path = self.path.with_name(f"rollout-test-{thread}.jsonl")
            meta = dict(type="session_meta", payload=dict(id=thread, forked_from_id=parent))
            note = dict(type="event_msg", payload=dict(
                type="user_message", message=f"Remember for next review: note-{name}"))
            start = json.dumps(meta) + "\n"
            path.write_text(start + json.dumps(note) + "\n")
            self.p["reviews"][name] = dict(self.job, id=name, thread=thread, chat_start=len(start))
            return path

        add("first", self.thread)
        second = add("second", self.thread)
        add("wrong", str(uuid4()))
        self.put(self.index, dict(p=self.p))
        args = ("project", "reviews", "--pr", board.URL, "--full")
        history = self.invoke(*args)
        self.assertIn("note-first", history)
        self.assertIn("note-second", history)
        self.assertNotIn("note-wrong", history)
        duplicate = second.with_name(second.name.replace("test-", "duplicate-"))
        duplicate.write_bytes(second.read_bytes())
        history = self.invoke(*args)
        self.assertIn("note-first", history)
        self.assertNotIn("note-second", history)
        duplicate.unlink()
        duplicate.symlink_to(second)
        self.assertNotIn("note-second", self.invoke(*args))

    def existing(self):
        self.lock.touch()
        self.shell("ps", "echo '8 7 /usr/bin/codex'; echo '10 9 /usr/bin/codex'")
        self.shell("lsof", '''echo p8; cat "$HOME/writers"; echo p10; cat "$HOME/reviewer"''')
        (self.home / "reviewer").write_text(f"n{self.lock}\nn{self.path}\n")
        self.sessions[0]["panes"].append(
            dict(
                self.pane,
                id="block:reviewer",
                pid=9,
                window="window:new",
                window_id="window:new",
                cwd=str(self.checkout),
            )
        )
        self.put("sessions", self.sessions)

    def test_exact_fork_and_revision(self):
        ui = self.open_chat()
        (launch,) = self.new_windows()
        self.assertEqual(launch[4], f"Reviewer #3 · {self.head[:8]}")
        self.assertEqual(launch[-1], self.fork)
        # Load the actual dotfiles Zsh wrapper. It supplies --no-daemon in
        # ordinary sessions, while reviewer chat passes its own exact flags.
        self.shell("codex", 'printf "%s\\n" "$@"')
        (self.home / ".zshrc").write_text(
            'source "$REX_TOOLS_ROOT/.shell/functions.bash"\nexport PATH="$HOME/bin:$PATH"\n'
        )
        received = subprocess.check_output(
            launch[launch.index("/bin/zsh") :],
            env=dict(self.env, ZDOTDIR=str(self.home)),
            cwd=self.checkout,
            text=True,
            timeout=10,
        ).splitlines()
        self.assertEqual(received, launch[launch.index("rex-reviewer") + 1 :])
        self.assertEqual(received.count("--no-daemon"), 1)
        self.assertIn("resume", launch)
        self.assertIn("read-only", launch)
        self.assertIn("never", launch)
        for key in ("hooks", "apps", "plugins"):
            self.assertEqual(launch[launch.index(key) - 1], "--disable")
        self.assertEqual(self.git("rev-parse", "HEAD", root=self.checkout), self.head)
        self.assertEqual(self.git("branch", "--show-current", root=self.checkout), "")
        self.assertEqual(self.current()["reviews"]["done"], dict(self.job, chat_window="window:new", chat_start=self.path.stat().st_size))
        self.assertEqual(len(self.current()["tasks"]), 3)
        self.assertFalse(self.calls("send"))
        self.assertFalse((self.home / "merges").exists())
        self.assertTrue(all(c[1] == "client:one" for c in self.calls("-C")))
        ui.send("\t")
        self.mode("main")
        self.finish(ui)

    def test_reuse_requires_the_same_writer_and_no_draft_delivery(self):
        ui = self.open_chat()
        self.existing()
        ui.send("P")
        ui.see("Project PRs")
        self.press()
        self.wait_open(ui)
        self.assertTrue(any(c[2] == "focus" and c[-1] == "block:reviewer" for c in self.calls("-C")))
        # This headless conversation is eligible for navigation only.
        text = self.invoke("agent", "list", "--json")
        self.assertNotIn(self.fork, text)
        (self.home / "reviewer").write_text("")
        self.press()
        ui.see("Reviewer pane unavailable")
        self.assertEqual(len(self.new_windows()), 1)
        self.assertFalse(self.calls("send-key"))
        ui.send("q")
        self.finish(ui)

    def test_running_chat_waits_for_explicit_open(self):
        self.job.update(state="Reviewing", worker=os.getpid(), expires=time.time() + 600)
        ui = self.start()
        ui.send("P")
        ui.see("Codex after review")
        self.press()
        ui.see("Review in progress · Press c when finished")
        self.mode("pr")
        self.assertFalse(self.new_windows())
        # A real supervisor always holds the shared lock. Avoid racing a
        # simultaneous Overview read that recovers expired workers.
        with (self.projects / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            p = self.current()
            p["reviews"]["done"]["state"] = "Passed"
            self.put(self.index, dict(p=p))
        self.assertFalse(self.new_windows())
        # Press again immediately, before the background refresh.
        self.press()
        self.wait_open(ui)
        self.assertTrue(self.current()["reviews"]["done"]["chat_window"])
        ui.send("q")
        self.finish(ui)

    def test_open_chat_from_report(self):
        ui = self.start()
        ui.send("Pi")
        ui.see("Review report")
        ui.see("Open reviewer in Codex")
        self.press("i")
        self.wait_open(ui)
        self.assertEqual(len(self.new_windows()), 1)
        ui.send("qq")
        self.finish(ui)

    def test_changed_checkout_never_recreated_under_writer(self):
        ui = self.open_chat()
        self.existing()
        (self.checkout / "local").touch()
        self.press()
        ui.see("Reviewer checkout changed")
        self.checkout.rename(self.home / "moved")
        self.press()
        ui.see("Reviewer checkout missing")
        self.assertFalse(self.checkout.exists())
        self.assertEqual(len(self.new_windows()), 1)
        self.finish(ui)

    def test_unverified_fork_or_busy_writer(self):
        ui = self.start()
        ui.send("P")
        ui.see("Project PRs")
        ui.send("c")
        ui.see("No initiating device")
        self.put(self.path, dict(payload=dict(self.meta, forked_from_id=str(uuid4()))))
        self.press()
        ui.see("Reviewer thread missing or unverifiable")
        self.put(self.path, dict(payload=self.meta))
        with self.lock.open("w") as writer:
            fcntl.flock(writer, fcntl.LOCK_EX)
            self.press()
            ui.see("Reviewer thread in use")
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.new_windows())
        ui.send("q")
        self.finish(ui)

    def test_missing_revision(self):
        self.job["head"] = "f" * 40
        ui = self.start()
        ui.send("P")
        self.press()
        ui.see("Reviewed revision unavailable")
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.new_windows())
        ui.send("q")
        self.finish(ui)


if __name__ == "__main__":
    unittest.main()
