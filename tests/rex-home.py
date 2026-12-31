"""PTY sessions, real Git checkouts and a separate fake Rex process."""

import subprocess
import time
import unittest
from rex_fixture import BIN, Native, REX, Terminal

CAPTURE = """
if args[0]=="capture": print("Example preview");sys.exit(0)
if args[0]=="new": print("session:new");sys.exit(0)
"""


class HomeFixture(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.fake("rex", CAPTURE + REX)
        self.shell("zoxide", 'echo "$HOME/primary"')
        self.fake(
            "fzf",
            """
items=sys.stdin.read().splitlines()
if "--filter" in args:
    for item in items:
        if args[-1].lower() in item.lower(): print(item)
elif (home/"choice").is_file():
    print((home/"choice").read_text())
elif "--print-query" in args:
    print(os.getenv("CHOOSE","My group"))
elif items: print(items[0])
""",
        )
        self.repo = self.home / "primary"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("commit", "--allow-empty", "-m", "Initial")
        self.pane["cwd"] = str(self.repo)
        self.put("sessions", self.sessions)
        self.env["REX_CLIENT"] = "client:two"
        self.prefs = self.attention / "home.json"

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid", *args],
            cwd=cwd or self.repo,
            env=self.env,
            stderr=subprocess.PIPE,
            text=True,
        )

    def open(self, *args, size=(24, 90)):
        return Terminal(self, [BIN, "home", *args], size=size)


class Home(HomeFixture):
    def test_native_icons_clear_on_exit(self):
        for args, icon, key in [((), "homey", "q"), (("--attention",), "btop", "\x1b")]:
            ui = self.open(*args)
            ui.see(f"\x1b]7501;state=idle:id=rex-tools:app={icon}\x1b\\")
            ui.see("1 · Project")
            ui.send(key)
            ui.see("\x1b]7501;state=clear:id=rex-tools\x1b\\")
            ui.wait()

    def test_no_program_status_outside_rex(self):
        self.env.pop("REX_BLOCK")
        ui = self.open()
        self.assertNotIn(b"\x1b]7501;", ui.see("1 · Project"))
        ui.send("q")
        ui.wait()

    def test_program_status_cleared_on_startup_error(self):
        self.attention.mkdir(exist_ok=True)
        self.prefs.write_text("[]")
        ui = self.open()
        ui.see("\x1b]7501;state=idle:id=rex-tools:app=homey\x1b\\")
        ui.see("\x1b]7501;state=clear:id=rex-tools\x1b\\")
        ui.see("Invalid Home preferences")
        ui.wait(status=1)

    def test_unavailable_preview_without_pane(self):
        self.sessions[0]["panes"] = []
        self.put("sessions", self.sessions)
        ui = self.open("--attention")
        ui.see("Preview unavailable")
        ui.send("\x1b")
        ui.wait()
        self.assertFalse(self.calls("capture"))

    def test_basic_terminal_selection(self):
        self.env["TERM"] = "xterm"
        ui = self.open("--attention")
        frame = ui.see("1 · Project")
        self.assertIn(b";7m", frame)
        self.assertNotIn(b"38;5;", frame)
        self.assertNotIn(b"48;5;", frame)
        ui.send("\x1b")
        ui.wait()

    def test_escape_with_trailing_key(self):
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\t/")
        ui.see("Type to filter")
        ui.send("\x1bq")
        ui.wait(timeout=3)
        ui = self.open("--attention")
        ui.see("1 · Project")
        ui.send("\x1b\r")
        ui.wait(timeout=3)
        self.assertFalse(self.calls("focus"))
        self.assertFalse(any("session.select" in args for args in self.calls()))

    def test_dashboard_paints_before_network_and_esc_is_immediate(self):
        self.git("switch", "-c", "feature")
        self.git("remote", "add", "origin", "git@github.com:example/repo.git")
        self.shell("gh", 'cat > "$HOME/query"; exec sleep 10')
        ui = self.open("--attention", size=(32, 130))
        ui.see("1 · Project")
        ui.see("Example preview")
        start = time.monotonic()
        while not (self.home / "query").exists() and time.monotonic() - start < 5:
            time.sleep(0.03)
        self.assertTrue((self.home / "query").exists())
        ui.send("zzz")
        ui.see("No matches", timeout=2)
        ui.send("\x15")
        ui.see("1 · Project", timeout=2)
        ui.send("\x1b")
        ui.wait(timeout=2)

    def test_jump_uses_client_and_marks_seen(self):
        ui = self.open("--attention")
        ui.see("1 · Project")
        ui.send("\r")
        ui.wait()
        self.assertTrue(
            any(
                a[:4] == ["-C", "client:two", "do", "session.select"] and "window_id=window:task" in a
                for a in self.calls()
            )
        )
        self.assertIn(["focus", "-s", "session:project", "block:agent"], self.calls("focus"))
        self.assertTrue(any("visit=session:project" in a for a in self.calls("do")))

    def test_hide_restore_pin_and_resize(self):
        self.attention.mkdir()
        self.put(self.prefs, dict(pins=[], recent=[str(self.repo)], hidden=[], extra="kept"))
        ui = self.open(size=(7, 34))
        ui.see("Enlarge")
        ui.resize(24, 66)
        ui.send("k")
        ui.see("RECENT")
        ui.send("*")
        ui.see("★ primary")
        ui.send("x")
        ui.see("X show hidden")
        ui.send("X")
        ui.see("× primary")
        ui.send("x")
        ui.see("★ primary")
        ui.send("q")
        ui.wait()
        self.assertEqual(
            self.read(self.prefs),
            dict(pins=[str(self.repo)], recent=[str(self.repo)], hidden=[], extra="kept"),
        )

    def test_discover_linked_and_launch(self):
        self.git("worktree", "add", "-b", "linked", str(self.home / "linked"))
        (self.repo / "dir").mkdir()
        self.shell("zoxide", 'echo "$HOME/linked"; echo "$HOME/primary/dir"')
        ui = self.open()
        ui.see("Repositories   1")
        ui.see("primary")
        ui.send("\r")
        ui.see("Home")
        ui.send("q")
        ui.wait()
        self.assertEqual(self.read(self.prefs)["recent"], [str(self.repo)])
        self.assertEqual(
            self.calls("new"),
            [["new", "-c", str(self.repo), "--shell=none", "--", "/bin/zsh", "-lic", "_rexwt_start"]],
        )

    def test_group_search_sort_and_preview(self):
        ui = self.open(size=(28, 110))
        ui.see("1 · Project")
        ui.send("\t\x07")
        ui.see("TAG · MY GROUP")
        ui.send("/group")
        ui.see("› group")
        ui.send("\x14")
        ui.see("OTHER SESSIONS")
        ui.send("\x1f")
        ui.see("Example preview")
        ui.send("\x1b")
        ui.see("Space expand")
        ui.send("q")
        ui.wait()
        self.assertEqual((self.attention / "session:project/group").read_text(), "My group")
        self.assertTrue(any("regroup=session:project" in r for r in self.calls("do")))

    def test_tags_use_first_line_and_retry_without_losing_intent(self):
        group = self.attention / "session:project/group"
        group.parent.mkdir(parents=True)
        group.write_text("Docs")
        self.fake("rex", 'if "regroup=session:project" in args: sys.exit(1)\n' + CAPTURE + REX)
        (self.home / "choice").write_text("docs, backburner, Straße, STRASSE")
        ui = self.open("--attention", size=(32, 164))
        ui.see("TAG · DOCS")
        ui.send("\x07")
        ui.see("Tags saved. Sidebar update unconfirmed.")
        ui.see("[Docs, Backburner, Straße]")
        ui.send("\x1b")
        ui.wait()
        self.assertEqual(group.read_text(), "Docs\nBackburner\nStraße")
        self.assertEqual(sum("regroup=session:project" in c for c in self.calls("do")), 2)

    def test_inherit_filter_search_and_update_task_tags(self):
        group = self.attention / "session:project/group"
        group.parent.mkdir(parents=True)
        group.write_text("Personal\nRex")
        index = self.projects / "index.json"
        task = dict(
            id="one",
            name="Frontend",
            window=self.here["window_id"],
            root=str(self.repo),
            repo=str(self.repo),
        )
        p = dict(id="p", sid=self.here["session_id"], name="Demo", repo=str(self.repo), tasks=[task])
        self.put(index, dict(p=p))
        choice = self.home / "choice"
        choice.write_text("docs, Backburner")
        ui = self.open(size=(30, 160))
        ui.see("▸ 1 · Project  [Personal, Rex]  (1)")
        ui.send("\t ")
        ui.see("↳ Frontend")
        ui.send("j\x07")
        ui.see("↳ Frontend  [docs, Backburner]")
        choice.write_text("Hide Backburner")
        ui.send("H")
        ui.see("(1, 1 hidden)")
        ui.send("/docs")
        ui.see("Frontend  [Personal, Rex, docs, Backburner] (hidden)")
        choice.write_text("× Clear tags")
        ui.send("\x07")
        ui.see("No matches")
        ui.send("\x1b")
        ui.see("↳ Frontend")
        ui.send("q")
        ui.wait()
        self.assertEqual(group.read_text(), "Personal\nRex")
        self.assertEqual(self.read(index)["p"]["tasks"][0]["labels"], [])
        self.assertEqual((self.attention / "hidden-tags").read_text(), "Backburner")
        self.assertFalse(any("regroup=session:project" in c for c in self.calls("do")))

    def test_dashboard_hidden_session_still_needs_attention(self):
        group = self.attention / "session:project/group"
        group.parent.mkdir(parents=True)
        group.write_text("Docs")
        self.pane["state"] = "blocked"
        self.put("sessions", self.sessions)
        choice = self.home / "choice"
        choice.write_text("Hide Docs")
        ui = self.open("--attention", size=(30, 155))
        ui.see("[Docs]")
        ui.send("\x16")
        ui.see("1 hidden · Attention 1")
        ui.see("Ctrl+V to show hidden tags")
        ui.send("D")
        ui.see("[Docs] (hidden)")
        ui.send("\x15")
        ui.see("Ctrl+V to show hidden tags")
        choice.write_text("Reset filters")
        ui.send("\x16")
        ui.see("TAG · DOCS")
        ui.send("\x1b")
        ui.wait()
        self.assertEqual((self.attention / "hidden-tags").read_text(), "")

    def test_expand_project_and_task_pr(self):
        task = dict(
            id="one",
            name="Frontend",
            window=self.here["window_id"],
            root=str(self.repo),
            repo=str(self.repo),
        )
        p = dict(id="p", sid=self.here["session_id"], name="Demo", repo=str(self.repo), tasks=[task])
        self.put(self.projects / "index.json", dict(p=p))
        ui = self.open()
        ui.see("▸ 1 · Project  (1)")
        ui.send("\t ")
        ui.see("↳ Frontend")
        ui.send("j\r")
        ui.see("\x1b[?1049h")
        ui.see("Home")
        ui.send("q")
        ui.wait()
        self.assertIn(["focus", "-s", "session:project", "block:agent"], self.calls("focus"))

    def test_fetch_and_pull_clean_primary_only(self):
        remote = self.home / "source"
        self.git("clone", str(self.repo), str(remote))
        self.git("remote", "add", "origin", str(remote))
        self.git("commit", "--allow-empty", "-m", "Update", cwd=remote)
        ui = self.open()
        ui.see("primary")
        ui.send("f")
        ui.see("Fetched origin/main")
        self.assertNotEqual(self.git("rev-parse", "HEAD"), self.git("rev-parse", "origin/main"))
        dirty = self.repo / "draft"
        dirty.touch()
        ui.send("p")
        ui.see("main has local changes")
        dirty.unlink()
        ui.send("p")
        ui.see("Updated main by 1 commit")
        self.git("switch", "-c", "new")
        ui.send("p")
        ui.see("primary checkout isn't on main")
        ui.send("q")
        ui.wait()
        self.assertEqual(self.git("rev-parse", "HEAD"), self.git("rev-parse", "origin/main"))
        self.assertEqual(self.git("branch", "--show-current").strip(), "new")


if __name__ == "__main__":
    unittest.main()
