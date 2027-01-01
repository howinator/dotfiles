"""Exercise real safe removal and real keyboard input in disposable worktrees."""

import subprocess
import unittest
from rex_fixture import BIN, Native, Terminal


class Close(Native):
    def setUp(self):
        super().setUp()
        self.repo = self.home / "repo"
        self.root = self.home / ".worktrees/repo-topic"
        self.repo.mkdir()
        self.git(self.repo, "init", "-b", "main")
        (self.repo / ".gitignore").write_text("ignored\n")
        self.git(self.repo, "add", ".gitignore")
        self.git(
            self.repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "seed",
        )
        self.git(self.repo, "worktree", "add", "-b", "topic", str(self.root))
        self.shell("lsof", """printf 'p1\\0n/\\0' """)
        self.pane["cwd"] = str(self.root)
        self.put("sessions", self.sessions)
        self.t = dict(
            id="task1",
            name="Task",
            branch="topic",
            window="window:task",
            root=str(self.root),
            repo=str(self.repo),
            base="main",
            lead=True,
            after=[],
        )
        self.p = dict(
            id="p", sid=self.here["session_id"], repo=str(self.repo), name="Project", tasks=[self.t]
        )
        self.index = self.projects / "index.json"
        (self.projects / "p").mkdir()
        self.save()

    def git(self, cwd, *args):
        return subprocess.check_output(
            ["git", "-C", cwd, *args], text=True, env=self.env, stderr=subprocess.PIPE
        ).strip()

    def save(self):
        self.put(self.index, {"p": self.p})

    def tasks(self):
        return self.read(self.index)["p"]["tasks"]

    def plan(self, **fields):
        t = dict(
            id="plan",
            name="Plan",
            prompt="Fix",
            lead=False,
            after=[],
            repo=str(self.repo),
            branch="fix",
            base="main",
            claimed_by="task1",
        )
        t.update(fields)
        self.p["tasks"].append(t)
        self.save()
        return t

    def close_tab(self, keys="\n", ok=True):
        return self.invoke("project", "_close", text=keys, ok=ok, cwd=self.root)

    def ui(self):
        return Terminal(self, [BIN, "project", "_close"], self.root)

    def closed(self):
        return len([c for c in self.calls("window") if c[1] == "close"])

    def test_review_and_cancel(self):
        self.plan()
        text = self.close_tab()
        for msg in [
            "REMOVE  Project lead role",
            "CLAIM   Unfinished claim on Plan",
            "[a] Ask agent",
            "Overview opens first",
            "DELETE  Worktree",
            "KEEP    Branch · topic",
            "PANES IN THIS TAB",
        ]:
            self.assertIn(msg, text)
        self.assertEqual(self.closed(), 0)
        self.assertTrue(self.root.exists())

    def test_cached_task_only(self):
        for key, n in [("task:task1", 1), ("task:other", 2)]:
            folder = self.attention / key
            folder.mkdir(parents=True)
            self.put(
                folder / "snapshot.json",
                dict(
                    prs=[
                        dict(
                            state="OPEN",
                            title=f"Details {n}",
                            url=f"https://github.com/owner/project/pull/{n}",
                        )
                    ],
                    stale=True,
                ),
            )
        text = self.close_tab()
        self.assertIn("PULL REQUESTS · STALE", text)
        self.assertIn("Details 1", text)
        self.assertNotIn("Details 2", text)
        self.assertFalse((self.home / "unexpected").exists())

    def test_safe_removal_and_complete(self):
        self.plan()
        self.close_tab("y\nf\n")
        self.assertFalse(self.root.exists())
        self.assertEqual(
            self.git(self.repo, "rev-parse", "topic"), self.git(self.repo, "rev-parse", "HEAD")
        )
        self.assertEqual(self.closed(), 1)
        scans = [c for c in self.calls("do") if any(a.endswith("attention.lua") for a in c)]
        self.assertFalse(any(a.startswith("close_window=") for a in scans[0]))
        self.assertIn("close_window=window:task", scans[-1])
        actor, plan = self.tasks()
        self.assertFalse(actor["lead"])
        self.assertEqual([actor["finished"], plan["finished"]], ["finished"] * 2)
        self.assertEqual(self.read(self.index)["p"]["overview"], "window:new")

    def test_release(self):
        self.plan()
        self.close_tab("y\nr\n")
        actor, plan = self.tasks()
        self.assertNotIn("claimed_by", plan)
        self.assertNotIn("finished", plan)

    def test_standalone(self):
        self.put(self.index, {})
        self.close_tab("y\n")
        self.assertEqual(self.closed(), 1)
        self.assertFalse(self.root.exists())

    def test_coalesced_escape_never_confirms(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        ui = self.ui()
        ui.see("[y then Enter]")
        ui.send("y")
        ui.see("[Enter]")
        ui.send("\x1b\r")
        ui.wait(timeout=3)
        self.assertFalse(self.closed())
        self.assertTrue(self.root.exists())
        self.assertNotIn("finished", self.tasks()[0])

    def test_escape_with_release_key_preserves_claim(self):
        self.plan()
        ui = self.ui()
        ui.see("Unfinished claims")
        ui.send("y")
        ui.see("Outstanding claims")
        ui.send("\x1br")
        ui.wait(timeout=3)
        self.assertFalse(self.closed())
        self.assertTrue(self.root.exists())
        self.assertEqual(self.tasks()[1]["claimed_by"], "task1")

    def test_close_only(self):
        self.plan()
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        (self.root / "new").touch()
        ui = self.ui()
        ui.see("Unfinished claims")
        ui.see("[c] Close tab only")
        ui.send("c")
        ui.wait(timeout=3)
        self.assertEqual(self.closed(), 1)
        actor, plan = self.tasks()
        self.assertTrue(actor["lead"])
        self.assertNotIn("window", actor)
        self.assertNotIn("finished", actor)
        self.assertEqual(plan["claimed_by"], "task1")
        self.assertTrue((self.root / "new").is_file())

    def test_close_only_overrides_pending_finish(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        ui = self.ui()
        ui.see("[y then Enter] Interrupt Codex")
        ui.send("y")
        ui.see("[Enter] Interrupt Codex")
        ui.send("c\r")
        ui.wait(timeout=3)
        self.assertEqual(self.closed(), 1)
        actor = self.tasks()[0]
        self.assertNotIn("window", actor)
        self.assertNotIn("finished", actor)
        self.assertTrue(actor["lead"])
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "topic")

    def test_busy_and_dirty_are_explicit(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        (self.root / "new").touch()
        ui = self.ui()
        ui.see("[y then Enter] Interrupt Codex · Uncommitted changes")
        ui.send("y")
        ui.see("[Enter] Interrupt Codex")
        self.assertFalse(self.closed())
        ui.send("\r")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertTrue((self.root / "new").is_file())

    def test_ignored_is_preserved(self):
        (self.root / "ignored").write_text("private")
        ui = self.ui()
        ui.see("Ignored files only")
        ui.send("y")
        ui.wait()
        self.assertEqual((self.root / "ignored").read_text(), "private")

    def test_detached_head_and_changed_branch_keep_checkout(self):
        self.git(self.root, "switch", "--detach")
        self.assertIn("detached HEAD", self.close_tab())
        self.git(self.root, "switch", "-c", "elsewhere")
        self.assertIn("checkout changed", self.close_tab())
        self.assertTrue(self.root.exists())
        self.assertEqual(self.closed(), 0)

    def test_branch_changed_after_confirmation_screen(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.git(self.root, "switch", "-c", "other-branch")
        ui.send("y")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "other-branch")
        self.assertTrue(self.root.exists())

    def test_floating_layer_checks_identity_before_actions(self):
        self.here["block_id"] = "block:other"
        self.put("identity", self.here)
        ui = self.ui()
        ui.see("Checking worktree")
        ui.see("Run inside a local Rex pane")
        ui.send("\r")
        ui.wait(1)
        self.assertFalse(self.calls("window"))
        self.assertTrue(self.root.exists())

    def test_changed_pane(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.pane["pid"] = 42
        self.put("sessions", self.sessions)
        ui.send("y")
        ui.see("Panes or Codex activity changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_unreviewed_nonterminal(self):
        self.put(
            "windows", [self.tab("window:task", "Task", "block:agent", "block:caller", "block:other")]
        )
        self.close_tab("y\n", ok=False)
        self.assertFalse(self.closed())

    def test_changed_tree(self):
        ui = self.ui()
        ui.see("[y] Finish")
        (self.root / "late").touch()
        ui.send("y")
        ui.see("Git status changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_ignored_file_added_after_review_keeps_checkout(self):
        ui = self.ui()
        ui.see("[y] Finish")
        ignored = self.root / "ignored"
        ignored.write_text("late")
        ui.send("y")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertEqual(ignored.read_text(), "late")

    def test_changed_claim(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.plan()
        ui.send("y")
        ui.see("Claims changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_failed_close(self):
        self.plan()
        self.env["TEST_MODE"] = "fail_close"
        self.close_tab("y\nf\n", ok=False)
        self.assertEqual(self.tasks(), self.p["tasks"])
        self.assertTrue(self.root.exists())

    def test_missing_inventory(self):
        self.shell("lsof", "exit 1")
        self.close_tab("y\n")
        self.assertTrue(self.root.exists())

    def test_other_process(self):
        self.shell("lsof", '''printf 'p2\\0n%s\\0' "$HOME/.worktrees/repo-topic"''')
        self.close_tab("y\n")
        self.assertTrue(self.root.exists())

    def test_other_task(self):
        self.plan(claimed_by=None, root=str(self.root / "nested"))
        self.assertIn("registered task", self.close_tab("y\n"))
        self.assertTrue(self.root.exists())

    def test_link(self):
        links = self.home / ".config/rex"
        links.mkdir(parents=True)
        (links / "config").symlink_to(self.root / ".gitignore")
        self.assertIn("live link", self.close_tab("y\n"))
        self.assertTrue(self.root.exists())

    def test_claim_owner(self):
        self.writer()
        self.plan()
        self.close_tab("a\n\n")
        self.assertFalse(self.closed())
        self.assertEqual(len(self.calls("send-key")), 1)
        self.assertEqual(self.tasks()[1]["claimed_by"], "task1")

    def test_locked_checkout(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { touch "$HOME/ran"; }\n"$@"\n')
        self.git(self.repo, "worktree", "lock", str(self.root))
        self.close_tab("y\n")
        self.assertTrue(self.root.exists())
        self.assertFalse((self.home / "ran").exists())

    def test_files_created_by_destroy_hook_survive(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { echo data >"$1/ignored"; }\n"$@"\n')
        self.close_tab("y\n")
        self.assertEqual(self.closed(), 1)
        self.assertEqual((self.root / "ignored").read_text(), "data\n")
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "topic")
        self.assertIn("kept", self.read(self.index)["p"]["events"][-1]["message"].lower())


if __name__ == "__main__":
    unittest.main()
