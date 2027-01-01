"""Real CLI invocations against local Git and fake Rex, gh and Codex."""

import fcntl
import json
import os
import subprocess
import time
import unittest
from uuid import uuid4
from pathlib import Path
from rex_fixture import BIN, ROOT, Native, REX, Terminal, git_dir


def private_bytes(path):
    import ctypes
    import struct

    # Darwin getattrlist, ATTR_CMNEXT_PRIVATESIZE with FSOPT_ATTR_CMN_EXTENDED.
    attrs = (ctypes.c_uint32 * 6)(5, 0, 0, 0, 0, 0x8)
    result = ctypes.create_string_buffer(12)
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.getattrlist(os.fsencode(path), attrs, result, len(result), 0x20):
        raise OSError(ctypes.get_errno(), str(path))
    return struct.unpack("=IQ", result.raw)[1]


class Project(Native):
    def setUp(self):
        super().setUp()
        self.repo = self.home / "primary"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git(
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "Seed",
        )
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.dir = self.projects / "demo"
        self.dir.mkdir()
        (self.dir / "brief.md").write_text("Shared context")
        (self.dir / "decisions.md").write_text("")
        self.pane["cwd"] = str(self.repo)
        self.put("sessions", self.sessions)
        self.thread = str(uuid4())
        self.env["CODEX_THREAD_ID"] = self.thread
        self.t = dict(
            id="task1",
            name="first",
            prompt="Original",
            window=self.here["window_id"],
            repo=str(self.repo),
            root=str(self.repo),
            branch="main",
            lead=True,
            after=[],
            seen=0,
            base="HEAD",
            main_agent=dict(block=self.here["block_id"], thread=self.thread, revision="first"),
        )
        self.p = dict(
            id="demo",
            sid=self.here["session_id"],
            name="Demo",
            repo=str(self.repo),
            tasks=[self.t],
            revision=0,
            extra=dict(unknown=True),
        )
        self.index = self.projects / "index.json"
        self.save()
        self.env["ZDOTDIR"] = str(self.home)
        # macOS login shells put the Xcode Git shim back ahead of the fixture PATH.
        self.env["TEST_GIT"] = str(git_dir() / "git")
        (self.home / ".zshrc").write_text(
            """gwt() { "$TEST_GIT" worktree add -b "$1" "$HOME/.worktrees/primary-$1" "$3"; }\n"""
        )

    def test_task_mention(self):
        self.t["tab"] = "Same title"
        self.p["tasks"].append(dict(id="123456abcdef", name="other-task", tab="Same title"))
        self.p["tasks"].insert(0, dict(id="old", name="archived", tab="archived", root="/old"))
        self.p["tasks"].append(dict(id="new", name="simple"))
        self.save()
        self.env.update(DRAFT="See @README.md and @agent", FZF_DEFAULT_OPTS="--select-1")
        self.fake("fzf", """
import re
assert "--nth=2" in args and "--with-nth=1,2" in args
assert "--ansi" in args and "--wrap" not in args and "FZF_DEFAULT_OPTS" not in os.environ
rows = re.sub(r"\\x1b\\[[0-9;]+m", "", sys.stdin.read()).splitlines()
assert rows[0].split("\\t") == ["Open     ", "Same title  · first", "first", "Same title", "task1"]
assert rows[1].split("\\t") == ["Planned  ", "Same title  · other-task", "other-task", "Same title", "123456abcdef"]
assert rows[2].split("\\t") == ["Planned  ", "simple", "simple", "", "new"]
assert rows[3].split("\\t") == ["Closed   ", "archived", "archived", "", "old"]
print(rows[1])
""")
        self.cli("_mention", "block:agent", "7")
        self.assertEqual(self.calls("send"), [["send", "-s", "session:project", "-b", "block:agent"]])
        self.assertEqual((self.home / "draft").read_text(), "[rex-task:123456abcdef]")
        self.assertFalse(self.calls("send-key"))
        self.assertEqual(json.loads(self.cli("show", "123456abcdef"))["name"], "other-task")

    def test_task_mention_registry_contention(self):
        self.shell("fzf", "head -1")
        with (self.projects / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            ui = Terminal(self, [BIN, "project", "_mention", "block:agent", "7"], cwd=self.repo)
            # Opening, selection, then a fresh pane check on retry.
            deadline = time.monotonic() + 5
            while sum(c[-2] == "format" for c in self.calls("block")) < 3:
                self.assertIsNone(ui.process.poll())
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.01)
            self.assertFalse(self.calls("send"))
        ui.wait()
        self.assertEqual(len(self.calls("send")), 1)
        self.assertEqual((self.home / "draft").read_text(), "[rex-task:task1]")
        self.assertFalse(self.calls("send-key"))

    def test_task_mention_busy_registry(self):
        self.shell("fzf", "head -1")
        with (self.projects / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            ui = Terminal(self, [BIN, "project", "_mention", "block:agent", "7"], cwd=self.repo)
            ui.see("Project busy")
            ui.wait(status=1)
        self.assertFalse(self.calls("send"))
        self.assertFalse(self.calls("send-key"))

    def test_task_mention_changed_draft_closes_without_input(self):
        self.env["DRAFT"] = "original"
        self.fake("fzf", """
selection = sys.stdin.read().splitlines()[0]
(home / "draft").write_text("edited elsewhere")
print(selection)
""")
        ui = Terminal(self, [BIN, "project", "_mention", "block:agent", "7"], cwd=self.repo)
        ui.see("Draft or cursor changed")
        ui.wait(status=1, timeout=6)
        self.assertNotIn(b"Press Enter or Esc", ui.data)
        self.assertEqual((self.home / "draft").read_text(), "edited elsewhere")
        self.assertFalse(self.calls("send"))
        self.assertFalse(self.calls("send-key"))

    def test_task_mention_cancels_or_rejects_changes(self):
        def pick(ok=False):
            self.cli("_mention", "block:agent", "7", ok=ok)
            self.assertFalse(self.calls("send"))
            self.assertFalse(self.calls("send-key"))
        self.p["tasks"].append(dict(id="other", name=self.t["id"]))
        self.save()
        self.shell("fzf", "head -1")
        pick()
        self.p["tasks"].pop()
        self.save()
        self.shell("fzf", "exit 130")
        pick(ok=True)
        self.shell("fzf", "echo forged")
        pick()
        self.shell("fzf", "cat")
        self.env["TEST_MODE"] = "cursor"
        pick()
        self.env.pop("TEST_MODE")
        self.fake("fzf", 'print(sys.stdin.read().strip()); (home/"draft").write_text("changed")')
        pick()
        self.env["TEST_MODE"] = "switched"
        pick()
        self.env.pop("TEST_MODE")
        self.fake("fzf", 'print(sys.stdin.read().strip()); put("windows", [])')
        pick()
        self.put("windows", [self.tab("window:task", "Task", "block:agent", "block:caller")])
        self.fake("fzf", f'print(sys.stdin.read().strip()); put({str(self.index)!r}, {{}})')
        pick()

    def save(self):
        self.put(self.index, {"demo": self.p})

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-C", self.repo, *args], env=self.env, text=True, stderr=subprocess.PIPE
        )

    def current(self):
        return self.read(self.index)["demo"]

    def cli(self, *args, **kw):
        return self.invoke("project", *args, cwd=self.repo, **kw).strip()

    def new_task(self, *options):
        self.p["overview"] = "window:board"
        self.put("windows", self.read("windows") + [self.tab("window:board", "Overview", "block:board")])
        self.save()
        return Terminal(self, [BIN, "project", "new", *options], cwd=self.repo)

    def test_graphite_tracks_new_branch_once_and_recovers(self):
        self.git("remote", "add", "origin", "https://github.com/example/app.git")
        self.git("branch", "parent")
        self.put(self.projects / "repositories.json", {"example/app": {"workflow":"graphite"}})
        child = self.cli("plan", "feature", "Implement", "--base", "parent")
        self.shell("gt", "exit 1")
        self.cli("launch", child, ok=False)
        task = self.current()["tasks"][-1]
        self.assertEqual(task["graphite_parent"], "parent")
        self.assertNotIn("window", task)
        self.fake("gt", """
if args[0]=="parent": sys.exit(1)
put("tracking",dict(args=args, root=str(Path.cwd())))
""")
        self.cli("launch", child)
        self.assertEqual(self.read("tracking"), dict(root=task["root"], args=[
            "track",task["branch"],"--parent","parent","--no-interactive"]))
        self.assertNotIn("graphite_parent", self.current()["tasks"][-1])

    def test_repository_cannot_supply_or_link_its_own_settings(self):
        self.git("remote", "add", "origin", "https://github.com/example/app.git")
        proposed = self.repo / "repositories.json"
        self.put(proposed, {"example/app": {"provider":"claude"}})
        local = self.projects / "repositories.json"
        local.symlink_to(proposed)
        self.cli("plan", "linked", "Reject", ok=False)
        local.unlink()
        for invalid in ({"provider":"custom"}, {"command":"run"}, {"model":"--help"}):
            self.put(local, {"example/app": invalid})
            self.cli("plan", "invalid", "Reject", ok=False)
        self.assertEqual(len(self.current()["tasks"]), 1)

    def test_trusted_repository_defaults_and_worktrees(self):
        self.git("remote", "add", "origin", "git@github.com:Example/App.git")
        self.git("update-ref", "refs/remotes/origin/develop", "HEAD")
        self.put(self.repo / "repositories.json", {"example/app": {"trunk":"develop"}})
        self.cli("plan", "plain", "Default")
        self.assertEqual(self.current()["tasks"][-1]["base"], "origin/main")
        self.put(self.projects / "repositories.json", {"example/app": {"workflow":"graphite","trunk":"develop"}})
        self.invoke("settings", "--init")
        linked = self.home / "linked"
        self.git("worktree", "add", "-b", "linked", linked)
        self.git("config", "extensions.worktreeConfig", "true")
        self.git("-C", linked, "config", "--worktree", "remote.origin.url", "git@github.com:example/other.git")
        inspected = json.loads(self.invoke("settings", cwd=linked))
        self.assertEqual(inspected["repository"], "example/app")
        self.assertEqual(inspected["trunk"], "develop")
        self.cli("plan", "stacked", "Stack", "--repo", str(linked))
        self.assertEqual(self.current()["tasks"][-1]["base"], "origin/develop")
        self.cli("plan", "explicit", "Override", "--base", "@first")
        self.assertEqual(self.current()["tasks"][-1]["base"], "main")
        self.assertIn("gt restack", self.cli("prompt"))

    def test_overview_task_survives_focus_and_resize_then_launches(self):
        (self.home / ".shell").mkdir()
        (self.home / ".shell/functions.bash").symlink_to(ROOT / ".shell/functions.bash")
        (self.home / ".zshrc").write_text("exit 42\n")
        self.here["window_id"] = "window:board"
        self.put("identity", self.here)
        self.p["overview"] = "window:board"
        self.put("windows", self.read("windows") + [self.tab("window:board", "Overview", "block:caller")])
        self.save()
        ui = Terminal(self, [BIN, "project", "board"], cwd=self.repo)
        ui.see("Tasks · ")
        marker = self.projects / "input-block:caller"
        token = marker.read_text().splitlines()[0]
        ui.send(f"\x1d{token} client:one n\x1d")
        ui.see("What should the agent do?")
        row, line = next((i, line) for i, line in enumerate(ui.screen.display)
                         if "What should the agent do?" in line)
        col = line.index("What should") - 2
        self.assertTrue(ui.screen.buffer[row][col].reverse)
        self.assertFalse(ui.screen.buffer[row][col + 1].reverse)
        self.assertFalse(marker.exists())
        self.assertIn("Tasks · ", "\n".join(ui.screen.display))
        ui.send("Fi UI\x1b[D\x1b[D\x1b[D\x1b[A\x1b[B")
        ui.see("Fi UI")
        ui.send("\x1b[O")
        ui.resize(10, 28)
        ui.see("Resize to continue")
        ui.resize(24, 90)
        ui.send("\x1b[I")
        ui.see("Fi UI")
        ui.send("x\x1b[C\x1b[200~new \x1b[201~")
        ui.see("Fix new UI")
        ui.send("\r")
        ui.see("Launched fix-new-ui", timeout=20)
        ui.send("q")
        ui.wait()
        _, new = self.current()["tasks"]
        self.assertEqual(new["prompt"], "Fix new UI")
        self.assertEqual(new["base"], "origin/main")
        self.assertEqual(new["window"], "window:new")
        self.assertEqual(sum("window_id=window:new" in a for a in self.calls("-C")), 1)

    def test_advanced_overrides_unfetched_trunk(self):
        self.git("remote", "add", "origin", "https://github.com/example/app.git")
        self.put(self.projects / "repositories.json", {"example/app": {"trunk": "develop"}})
        ui = self.new_task()
        ui.see("Task (/advanced for options)")
        ui.send("/advanced Fix UI\r")
        ui.see("1/3  Repository")
        ui.send("\r")
        ui.see("2/3  Start from [origin/develop]")
        ui.send("\r")
        ui.see("No local commit found")
        ui.see("2/3  Start from")
        ui.send("main\r")
        ui.see("3/3  Wait for")
        ui.send("first\r")
        ui.wait()
        self.assertEqual(self.current()["tasks"][-1]["base"], "main")

    def test_advanced_retries_and_separates_wait_from_base(self):
        ui = self.new_task()
        ui.see("Task (/advanced for options)")
        ui.send("/advanced Fix UI\r")
        ui.see("1/3  Repository")
        ui.send("does-not-exist\r")
        ui.see("Choose a local Git checkout")
        ui.see("1/3  Repository")
        ui.send("\r")
        ui.see("2/3  Start from [origin/main]")
        ui.send("@unknown\r")
        ui.see("Unknown task")
        ui.see("2/3  Start from")
        ui.send("1\r")
        ui.see("Using main.")
        ui.see("3/3  Wait for")
        ui.send("missing\r")
        ui.see("Unknown task")
        ui.see("3/3  Wait for")
        ui.send("first, 1\r")
        ui.wait()
        first, new = self.current()["tasks"]
        self.assertEqual(new["after"], [first["id"]])
        self.assertEqual(new["base"], "main")
        self.assertEqual(new["name"], "fix-ui")
        self.assertNotIn("root", new)
        self.assertFalse(self.calls("window"))
        self.assertTrue(any("window_id=window:board" in a for a in self.calls("-C")))

    def test_escape_discards_partial_advanced_prompt(self):
        ui = self.new_task("--advanced")
        ui.see("Task (/advanced for options)")
        ui.send("temporary\r")
        ui.see("1/3  Repository")
        ui.send("partial\x1b")
        ui.wait()
        self.assertEqual(self.current()["tasks"], [self.t])
        self.assertFalse(self.calls("window"))

    def test_blank_wait_launches_and_selects_once(self):
        ui = self.new_task("--advanced")
        ui.see("Task (/advanced for options)")
        ui.send("First\r")
        for label in ("1/3  Repository", "2/3  Start from", "3/3  Wait for"):
            ui.see(label)
            ui.send("\r")
        # This prompt creates a real Git worktree before the CLI exits.
        ui.wait(timeout=25)
        task = self.current()["tasks"][1]
        self.assertEqual(task["name"], "first-2")
        self.assertEqual(task["base"], "origin/main")
        self.assertEqual(task["after"], [])
        self.assertTrue(os.path.isdir(task["root"]))
        self.assertEqual(task["window"], "window:new")
        self.assertEqual(sum("window_id=window:new" in a for a in self.calls("-C")), 1)

    def test_standalone_promotion(self):
        self.put(self.index, {})
        self.fake(
            "rex",
            """
if args[:2]==["session","inspect"]: reply(dict(label="1 · repo/topic  ⟦●⟧",windows=read("windows")))
if args[:2] in (["session","rename"],["window","rename"]): reply(True)
"""
            + REX,
        )
        self.cli("init", "New project")
        (project,) = self.read(self.index).values()
        self.assertEqual(project["name"], "New project")
        (task,) = project["tasks"]
        self.assertEqual(task["window"], self.here["window_id"])
        self.assertEqual(task["name"], "topic")
        self.assertTrue(task["adopted"])
        self.assertEqual(project["overview"], "window:new")
        self.assertIn("Local fallback", project["handoff"])

    def test_move_round_trip(self):
        self.fake(
            "rex",
            """
if args[0]=="new": print("session:moved");sys.exit(0)
if args[:2]==["session","inspect"] and args[2]=="session:moved":
    reply(dict(windows=[dict(window_id="window:placeholder")]))
if args[:2] in (["window","rename"],["window","close"]): reply(True)
if args[:2]==["window","move"]:
    rows=read("sessions")
    dest=args[args.index("--to")+1]
    for s in rows:
        s["session_id"]=dest
        for pane in s["panes"]: pane["session_id"]=dest
    put("sessions",rows)
    reply(True)
if args[0]=="do" and any("project-cleanup.lua" in v for v in args): reply(True)
"""
            + REX,
        )
        self.t.pop("main_agent")
        self.t["lead"] = False
        self.p["tasks"].append(
            dict(id="planned", name="second", after=["task1"], claimed_by="task1", lead=False)
        )
        self.save()
        cache = self.attention / "task:task1"
        cache.mkdir(parents=True)
        (cache / "1.url").write_text("https://github.com/example/repo/pull/1")
        self.cli("detach", "first", ok=False)
        self.cli("ready")
        self.cli("detach", "first")
        moved, plan = self.current()["tasks"]
        self.assertEqual(moved["detached"], "session:moved")
        self.assertEqual(moved["finished"], "detached")
        self.assertNotIn("claimed_by", plan)
        self.assertNotIn("window", moved)
        folder = self.attention / "session:moved"
        self.assertEqual((folder / "1.url").read_text(), (cache / "1.url").read_text())
        (folder / "2.url").write_text("https://github.com/example/repo/pull/2")
        self.cli("bring", "session:moved", "window:task")
        back = self.current()["tasks"][0]
        self.assertEqual(back["id"], "task1")
        self.assertEqual(back["window"], "window:task")
        self.assertNotIn("detached", back)
        self.assertNotIn("finished", back)
        self.assertTrue((cache / "2.url").exists())
        self.assertTrue((cache / "pending").exists())
        self.assertFalse(self.calls("send"))
        self.assertEqual(len([c for c in self.calls("do") if "project-cleanup.lua" in str(c)]), 1)

    def test_refuse_multiple_session_tasks(self):
        self.sessions[0].update(session_id="session:from")
        self.sessions[0]["panes"].append(dict(self.pane, window="window:other"))
        self.put("sessions", self.sessions)
        self.cli("bring", "session:from", "window:task", ok=False)
        self.assertFalse(self.calls("window"))

    def test_restore_guard(self):
        self.cli("restore", "demo", ok=False)
        self.fake(
            "rex",
            """
if args[0]=="new": print("session:restored");sys.exit(0)
if args[0]=="ls": reply(dict(sessions=[]))
if args[:2]==["session","inspect"]: reply(dict(windows=[dict(window_id="window:board")]))
"""
            + REX,
        )
        self.cli("restore", "demo")
        p = self.current()
        self.assertEqual(p["sid"], "session:restored")
        self.assertEqual(p["overview"], "window:board")
        self.assertNotIn("window", p["tasks"][0])

    def test_automatic_and_manual_titles(self):
        self.writer()
        self.t["main_agent"] = dict(block=self.pane["id"], thread=self.thread, revision="start")
        self.save()
        self.fake("rex", """if args[:2]==["window","rename"]: reply(True)\n""" + REX)
        self.put("windows", [self.tab("window:task", "1 · 👑 first", "block:agent")])
        self.assertIn("♛ Lead · first · Idle", self.cli("status"))
        self.assertEqual(self.current()["tasks"][0]["tab"], "Task")
        self.assertEqual(self.calls("window")[-1][-1], "1 · 👑 Task")
        self.put("windows", [self.tab("window:task", "Manual title", "block:agent")])
        self.put(self.codex / "session_index.jsonl", dict(id=self.thread, thread_name="New"))
        self.pane["terminal"] = "New | dir"
        self.put("sessions", self.sessions)
        self.cli("tasks")
        self.assertEqual(len(self.calls("window")), 1)
        self.assertEqual(self.current()["tasks"][0]["tab"], "Task")

    def test_lead_creation_and_duplicate_guard(self):
        self.cli("lead", ok=False)
        self.assertEqual(len(self.current()["tasks"]), 1)
        self.t["lead"] = False
        self.save()
        self.cli("lead")
        actor, lead = self.current()["tasks"]
        self.assertFalse(actor["lead"])
        self.assertTrue(lead["lead"])
        self.assertEqual(lead["window"], "window:new")
        self.assertEqual(lead["base"], "origin/main")

    def test_overview_reuse_and_edit(self):
        self.cli("overview")
        self.assertEqual(self.current()["overview"], "window:new")
        self.cli("overview")
        self.assertEqual(sum(c[1] == "new" for c in self.calls("window")), 1)
        self.assertEqual(sum("window_id=window:new" in c for c in self.calls("-C")), 2)
        self.env["EDITOR"] = "nvim --clean"
        self.fake("nvim", 'put("edited",args)')
        self.cli("edit")
        self.assertEqual(self.read("edited"), ["--clean", str(self.dir / "brief.md")])

    def test_owner_rename_and_rejection(self):
        self.fake("rex", 'if args[:2]==["session","rename"]: reply(True)\n' + REX)
        self.cli("rename", "Updated")
        self.assertEqual(self.current()["name"], "Updated")
        self.env["CODEX_THREAD_ID"] = str(uuid4())
        self.cli("rename", "Unverified", ok=False)
        self.assertEqual(self.current()["name"], "Updated")
        self.assertEqual(self.calls("session"), [["session", "rename", "session:project", "Updated"]])

    def test_basics(self):
        self.assertEqual(self.cli("projects"), "demo Demo session:project")
        self.cli("update", "A status")
        self.cli("decide", "Use a native CLI")
        self.assertEqual((self.dir / "task1/status.md").read_text(), "A status\n")
        self.assertIn("Use a native CLI", self.cli("brief"))
        self.assertEqual(json.loads(self.cli("show", "task1"))["seen"], 1)
        self.assertTrue(self.current()["extra"]["unknown"])
        self.assertEqual(len(self.current()["events"]), 2)

    def test_hidden_questions_still_lead_status(self):
        self.writer()
        self.t["main_agent"].update(block=self.pane["id"], thread=self.thread)
        self.t["labels"] = ["quiet"]
        self.p["hidden_labels"] = ["Quiet"]
        self.p["tasks"].extend([
            dict(id="plan", name="visible", activity_at=1),
            dict(id="quiet", name="later", labels=["quiet"], activity_at=100),
            dict(id="past", name="archived", finished="finished", activity_at=200),
        ])
        self.save()
        self.pane["state"] = "blocked"
        self.put("sessions", self.sessions)
        rows = self.cli("status", "--compact").splitlines()
        self.assertIn("🙈 ♛ Lead · first · Needs input", rows[0])
        self.assertIn("visible", rows[1])
        self.assertIn("🙈 later", rows[2])
        self.assertIn("archived", rows[3])

    def test_scoped_claims_and_status(self):
        self.t.update(status="Long update\n" * 100, branch="feature-branch")
        self.p.update(revision=1)
        self.p["tasks"].extend([
            dict(id="plan", name="queued", prompt="Verbose request\n" * 100),
            dict(id="blocked", name="client", after=["task1"]),
            dict(id="mine", name="parser", claimed_by="task1"),
            dict(id="done", name="shipped", claimed_by="task1", finished="finished"),
            dict(id="closed", name="offline", root="/tmp/closed"),
            dict(id="theirs", name="other", claimed_by="closed"),
            dict(id="cancel", name="cancelled", finished="cancelled"),
        ])
        self.save()
        self.assertEqual(self.cli("claims", "--mine"), "parser")
        self.assertFalse(self.calls("do"))
        full = self.cli("status")
        self.assertEqual(full, self.cli("tasks"))
        self.assertIn("Long update\n", full)
        self.assertIn("Verbose request\n", full)
        self.assertIn("feature-branch", full)
        compact = self.cli("status", "--compact")
        active = self.cli("status", "--active")
        self.assertEqual(active, self.cli("status", "--active", "--compact"))
        self.assertEqual(len(compact.splitlines()), 8)
        self.assertEqual(len(active.splitlines()), 5)
        for text in (compact, active):
            self.assertIn("♛ Lead · first · unread decisions", text)
            self.assertIn("Wait for first", text)
            self.assertIn("Claimed by first", text)
            self.assertIn("Claimed by offline", text)
            self.assertIn("queued", text)
            for omitted in ("Verbose request", "Long update", "feature-branch"):
                self.assertNotIn(omitted, text)
        for name in ("shipped", "offline ·", "cancelled"):
            self.assertIn(name, compact)
            self.assertNotIn(name, active)
        self.assertEqual(self.current()["tasks"][0]["seen"], 0)
        self.here["window_id"] = "window:overview"
        self.put("identity", self.here)
        self.cli("claims", "--mine", ok=False)

    def migration(self):
        self.cli("plan", "rust", "Rewrite Rex tools")
        self.cli("plan", "domain", "Typed IDs", "--after", "rust")
        self.cli("plan", "ratatui", "Terminal", "--after", "rust")
        self.cli("plan", "cleanup", "Remove adapters", "--after", "domain", "--after", "ratatui")

    def test_dependency_graph_and_override(self):
        self.migration()
        report = self.cli("deps", "cleanup")
        self.assertEqual(report.count("rust"), 1)
        self.assertIn("via · finish · rust", report)
        self.assertEqual(report.count("direct"), 2)
        self.assertEqual(self.cli("deps", "rust").count("unlocks"), 2)
        initial = self.current()
        for name in ("rust", "cleanup", "missing"):
            self.cli("deps", "rust", "--after", name, ok=False)
        self.cli("plan", "cycle", "Cycle", "--after", "cycle", ok=False)
        self.cli("claim", "cleanup", ok=False)
        self.cli("launch", "cleanup", ok=False)
        self.cli("launch", "cleanup", "domain", "--override", ok=False)
        self.assertEqual(self.current(), initial)
        self.assertIn("Override for domain only", self.cli("claim", "domain", "--override"))
        self.cli("complete", "domain")
        self.assertIn("BLOCK · via · finish · rust", self.cli("deps", "cleanup"))
        self.cli("deps", "ratatui", "--clear")
        self.assertEqual(json.loads(self.cli("show", "ratatui"))["after"], [])
        self.assertIn("bypassed rust", self.cli("launch", "cleanup", "--override"))
        tasks = self.current()["tasks"]
        self.assertNotIn("finished", tasks[1])
        self.assertEqual(tasks[-1]["after"], initial["tasks"][-1]["after"])
        self.assertIn("dependency_override", tasks[-1])
        tasks[-1].pop("window")
        self.p["tasks"] = tasks
        self.save()
        self.cli("launch", "cleanup", ok=False)

    def test_tree_enrolls_existing_owner_claim(self):
        self.cli("plan", "A", "Prerequisite")
        root = self.cli("plan", "B", "Already claimed")
        self.cli("claim", "B")
        self.cli("deps", "B", "--after", "A")
        self.assertIn("B (wait for A)", self.cli("claim-tree", "B"))
        reserved = self.current()
        self.cli("complete", "B", ok=False)
        self.assertEqual(self.current(), reserved)
        self.assertEqual(reserved["tasks"][2]["claimed_by"], self.t["id"])
        self.assertEqual(reserved["tasks"][2]["tree_root"], root)
        self.cli("complete", "A")
        self.cli("complete", "B")

    def test_tree_resumes_partial_diamond(self):
        self.migration()
        queue = self.cli("claim-tree", "cleanup")
        self.assertEqual(queue.count("rust (start)"), 1)
        self.assertLess(queue.index("domain ("), queue.index("cleanup ("))
        self.cli("complete", "cleanup", ok=False)
        self.cli("complete", "domain", ok=False)
        self.cli("complete", "rust")
        self.cli("release", "domain")
        self.assertNotIn("rust", self.cli("claim-tree", "cleanup"))
        self.cli("complete", "domain")
        self.cli("complete", "cleanup", ok=False)
        self.cli("complete", "ratatui")
        self.cli("complete", "cleanup")
        self.assertTrue(all(t["finished"] == "finished" for t in self.current()["tasks"][1:]))

    def test_tree_conflicting_owner_is_atomic(self):
        self.migration()
        self.p = self.current()
        self.p["tasks"].append(dict(self.t, id="other", name="other", window="window:other", lead=False))
        self.p["tasks"][3]["claimed_by"] = "other"
        self.save()
        self.cli("claim-tree", "cleanup", ok=False)
        self.assertEqual(self.current(), self.p)

    def test_concurrent_trees_share_one_prerequisite(self):
        self.migration()
        self.p = self.current()
        other = dict(self.t, id="other", name="other", window="window:other", lead=False)
        self.p["tasks"].append(other)
        self.save()
        self.fake("rex", 'if args[0]=="whoami": reply(dict(read("identity"),window_id=os.environ["ACTOR"]))\n' + REX)
        processes = [subprocess.Popen([BIN, "project", "claim-tree", target], cwd=self.repo,
                        env=dict(self.env, ACTOR=actor["window"]), stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE, text=True)
                     for actor, target in [(self.t, "domain"), (other, "ratatui")]]
        results = [p.communicate(timeout=15) for p in processes]
        self.assertEqual(sum(p.returncode == 0 for p in processes), 1, results)
        tasks = self.current()["tasks"]
        self.assertEqual([t.get("claimed_by") for t in tasks[2:4]].count(tasks[1]["claimed_by"]), 1)
        self.assertEqual(sum("claimed_by" in t for t in tasks), 2)

    def test_plans_and_dependencies(self):
        child = self.cli("plan", "second", "Next", "--after", "first", "--base", "@first")
        self.assertEqual(len(child), 12)
        self.assertEqual(self.current()["tasks"][1]["base"], "main")
        self.cli("plan", "third", "Third", "--after", "first", "--after", child)
        self.assertEqual(self.current()["tasks"][-1]["after"], ["task1", child])
        self.cli("revise", "third", "Revised", "--base", "HEAD")
        self.cli("launch", "second", ok=False)
        self.cli("claim", child, ok=False)
        self.cli("ready")
        self.cli("claim", child, ok=False)
        self.cli("launch", child, ok=False)
        self.cli("deps", child, "--after", "ready:first")
        self.cli("claim", child)
        self.assertEqual(json.loads(self.cli("show", "second"))["claimant"], "first")
        self.cli("revise", "second", "conflict", ok=False)
        self.cli("launch", child, ok=False)
        self.cli("plan", "stack", "Stack", "--base", "@second", ok=False)
        self.cli("release", child)
        self.assertEqual(self.cli("claims", "--mine"), "No outstanding claims.")
        self.cli("claim", child)
        self.assertEqual(self.cli("claims", "--mine"), "second")
        self.cli("complete", child)
        self.assertEqual(self.cli("claims", "--mine"), "No outstanding claims.")
        self.assertEqual(self.current()["tasks"][1]["finished"], "finished")

    def use_stowed_gwt(self):
        (self.home / ".shell").symlink_to(ROOT / ".shell")
        helper = os.getenv("REX_TEST_COW")
        if helper:
            (self.bin / "git-cow-worktree").symlink_to(helper)
        return helper

    def test_project_checkout_bases(self):
        helper = self.use_stowed_gwt()
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.invalid")
        shared = self.repo / "shared"
        shared.write_bytes(os.urandom(1024 * 1024))
        for name in ("changed", "dirty", "staged"):
            (self.repo / name).write_bytes(b"a" * 65536)
        (self.repo / ".gitignore").write_text(".env\ntarget/\n.tmux-window.sh\n.claude/\n")
        self.git("add", ".")
        self.git("commit", "-m", "Remote")
        remote = self.git("rev-parse", "HEAD").strip()
        self.git("update-ref", "refs/remotes/origin/main", remote)
        (self.repo / "changed").write_bytes(b"b" * 65536)
        self.git("commit", "-am", "Named")
        self.git("branch", "named")
        (self.repo / "extra").touch()
        self.git("add", "extra")
        self.git("commit", "-m", "Local")
        (self.repo / "dirty").write_bytes(b"d" * 65536)
        (self.repo / "staged").write_bytes(b"s" * 65536)
        self.git("add", "staged")
        for name in (".env", "target/debug/build", ".tmux-window.sh", ".claude/settings.local.json"):
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"private" * 8192)
        original = self.git("status", "--porcelain")
        if helper:
            self.assertGreater(private_bytes(shared), 0)
        for name, base, ref in [
            ("default", None, "origin/main"),
            ("exact", remote, remote),
            ("ref", "named", "named"),
            ("stacked", "@ref", None),
        ]:
            self.fake("rex", REX.replace(":new", ":" + name))
            args = ["--base", base] if base else []
            child = self.cli("plan", name, "Test", *args)
            self.cli("launch", child)
            task = self.current()["tasks"][-1]
            root = Path(task["root"])
            if name == "stacked":
                ref = self.current()["tasks"][-2]["branch"]
            self.assertEqual(task["base"], ref)
            self.assertEqual(self.git("-C", root, "branch", "--show-current").strip(), task["branch"])
            self.assertEqual(self.git("-C", root, "rev-parse", "HEAD"), self.git("rev-parse", ref))
            branch_ref = "refs/heads/" + task["branch"]
            self.assertEqual(self.git("-C", root, "for-each-ref", "--format=%(upstream)", branch_ref), "\n")
            self.assertEqual(self.git("-C", root, "write-tree"), self.git("rev-parse", ref + "^{tree}"))
            self.assertEqual(self.git("-C", root, "status", "--porcelain", "--ignored"), "")
            self.assertEqual((root / "shared").read_bytes(), shared.read_bytes())
            if helper:
                self.assertEqual(private_bytes(root / "shared"), 0)
            if name == "ref":
                (root / "parent").touch()
                self.git("-C", root, "add", "parent")
                self.git("-C", root, "commit", "-m", "Sibling")
                (root / "parent").write_text("uncommitted")
        self.assertEqual(self.git("status", "--porcelain"), original)
        if helper:
            with (root / "shared").open("r+b") as out:
                out.write(b"x" * 65536)
            self.assertGreater(private_bytes(root / "shared"), 0)
            self.assertEqual(private_bytes(shared), 0)

    def test_launch_failure_and_reuse(self):
        self.use_stowed_gwt()
        child = self.cli("plan", "second", "New task", "--no-context")
        self.fake("rex", """if args[:2]==["window","new"]: sys.exit(1)\n""" + REX)
        self.cli("launch", child, ok=False)
        t = self.current()["tasks"][1]
        self.assertEqual(t["base"], "origin/main")
        self.assertTrue(os.path.isdir(t["root"]))
        self.assertNotIn("window", t)
        pending = Path(t["root"]) / "pending"
        pending.write_text("keep")
        self.git("-C", t["root"], "add", "pending")
        self.git("update-ref", "-d", "refs/remotes/origin/main")
        self.fake("rex", REX)
        self.cli("launch", child)
        self.assertEqual(pending.read_text(), "keep")
        self.assertEqual(self.git("-C", t["root"], "status", "--porcelain"), "A  pending\n")
        self.assertEqual(self.current()["tasks"][1]["main_agent"], {"launching": True})
        self.here.update(window_id="window:new", block_id="block:new")
        self.put("identity", self.here)
        self.env["REX_BLOCK"] = "block:new"
        text = self.cli("prompt")
        self.assertIn("New task", text)
        self.assertIn("Before coding, state the rule", text)
        self.assertIn("Base ref is origin/main", text)
        self.assertNotIn("Shared context", text)
        self.assertEqual(
            self.current()["tasks"][1]["main_agent"], dict(block="block:new", starting=True)
        )

    def test_scoped_launch_and_decision_cursor(self):
        self.fake("rex", 'if args[0]=="__internal": sys.exit(0)\n' + REX)
        self.t.update(after=["api"], prompt="Fix parser", source="api",
                      main_agent=dict(launching=True))
        self.p.update(revision=3, handoff="Project history")
        self.p["tasks"].extend([
            dict(id="api", name="schema", ready=True, branch="v2", window="window:other",
                 status="Use cursor pagination." + "界" * 350 + "tail marker"),
            dict(id="extra", name="unrelated", prompt="Sibling history" * 5000),
        ])
        self.save()
        self.fake("codex", """
put("unexpected-summary", args)
sys.exit(1)
""")
        decisions = self.dir / "decisions.md"
        decisions.write_text("- Shared context\n- Keep compatibility\n")
        text = self.cli("prompt")
        self.assertEqual(text.count("Shared context"), 1)
        self.assertIn("Keep compatibility", text)
        self.assertIn("schema (ready, v2)", text)
        self.assertIn("Use cursor pagination.", text)
        self.assertIn("… · rex-project show schema", text)
        self.assertNotIn("tail marker", text)
        self.assertIn("tail marker", self.cli("show", "schema"))
        self.assertFalse((self.home / "unexpected-summary").exists())
        self.assertIn("Saved project handoff\nProject history", text)
        self.assertNotIn("Sibling history", text)
        self.assertEqual(text.count("Use cursor pagination."), 1)
        self.assertEqual(self.current()["tasks"][0]["seen"], 3)
        self.assertNotIn("project lead", self.invoke("hook", "--session-start",
                         text=json.dumps(dict(session_id=self.thread))))
        self.p["revision"] = 4
        self.t.update(seen=3, after=[])
        self.save()
        decisions.write_text("- " + "long " * 2000 + "end decision")
        fallback = self.cli("prompt")
        self.assertIn("Source schema · Use cursor pagination.", fallback)
        self.assertNotIn("tail marker", fallback)
        self.assertFalse((self.home / "unexpected-summary").exists())
        self.assertIn("Read rex-project brief --notes-only", fallback)
        self.assertIn("Project history", fallback)
        self.assertEqual(fallback.count("Use cursor pagination."), 1)
        self.assertEqual(self.current()["tasks"][0]["seen"], 3)
        notes = self.cli("brief", "--notes-only")
        self.assertIn("Shared context", notes)
        self.assertIn("end decision", notes)
        self.assertNotIn("Sibling history", notes)
        self.assertNotIn("Project history", notes)
        self.assertEqual(self.current()["tasks"][0]["seen"], 4)
        self.assertIn("Project history", self.cli("brief"))

    def test_handoff(self):
        self.writer()
        self.t["main_agent"].update(block=self.pane["id"], thread=self.thread)
        self.save()
        with self.rollout.open("a") as f:
            for role, phase, text in [
                ("assistant", "commentary", "private"),
                ("user", None, "<env>"),
                ("user", None, "Original\n\nYou are working in Rex project Demo, task first. Old history"),
                ("user", None, "actual task"),
                ("assistant", "final_answer", "complete"),
            ]:
                part = dict(type="input_text" if role == "user" else "output_text", text=text)
                payload = dict(type="message", role=role, phase=phase, content=[part])
                print(json.dumps(dict(type="response_item", payload=payload)), file=f)
        self.fake(
            "codex",
            """
assert not any(key.startswith(("REX_","CODEX_THREAD_")) for key in os.environ)
assert "--ephemeral" in args and "read-only" in args and "shell_tool" in args
facts=json.loads(sys.stdin.read().splitlines()[-1])
put("facts",facts)
Path(args[args.index("-o")+1]).write_text("My handoff")
""",
        )
        self.assertEqual(self.cli("handoff", "A detail"), "My handoff")
        self.assertEqual(
            self.read("facts")["conversation"], [["user", "Original"], ["user", "actual task"], ["assistant", "complete"]]
        )
        self.assertEqual(self.current()["handoff"], "My handoff")
        self.shell("codex", "exit 2")
        self.assertIn("Local fallback · Demo", self.cli("handoff"))

    def test_original_agent_and_switch(self):
        self.writer()
        self.t["main_agent"].update(block=self.pane["id"], thread=self.thread)
        self.save()
        self.assertEqual(json.loads(self.cli("agent", "first"))["thread"], self.thread)
        self.pane.update(id="block:replacement", block_id="block:replacement")
        self.put("sessions", self.sessions)
        self.assertEqual(json.loads(self.cli("agent", "first"))["block"], "block:replacement")
        self.assertNotEqual(self.current()["tasks"][0]["main_agent"]["revision"], "first")
        self.pane["terminal"] = "Unbound | dir"
        self.put("sessions", self.sessions)
        self.assertEqual(json.loads(self.cli("agent", "first"))["thread"], self.thread)
        (self.home / "writers").write_text("")
        self.writer()
        self.cli("agent", "first", ok=False)


if __name__ == "__main__":
    unittest.main()
