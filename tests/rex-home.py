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
        self.assertRegex(frame, rb"\x1b\[(?:0;)?7m")
        self.assertNotIn(b"38;5;", frame)
        self.assertNotIn(b"48;5;", frame)
        ui.send("\x1b")
        ui.wait()

    def test_restores_terminal_on_exit_and_invalid_preferences(self):
        import sys

        # Hold the slave open and compare the actual terminal modes before
        # and after the client exits, including errors during initialization.
        wrapper = """
import subprocess, sys, termios
before = termios.tcgetattr(0)
status = subprocess.call([sys.argv[1], "home"])
after = termios.tcgetattr(0)
# Darwin may set the transient pending-input flag when restoring ICANON.
for modes in (before, after):
    modes[3] &= ~getattr(termios, "PENDIN", 0)
assert after == before, (before, after)
print("TTY restored")
sys.exit(status)
"""
        for invalid in (False, True):
            if invalid:
                self.attention.mkdir(exist_ok=True)
                self.put(self.prefs, [])
            ui = Terminal(self, [sys.executable, "-c", wrapper, BIN])
            ui.see("\x1b[?1049h")
            if not invalid:
                ui.see("Repositories")
                ui.send("q")
            for mode in ("7h", "2004l", "25h", "1049l"):
                ui.see("\x1b[?" + mode)
            if invalid:
                ui.see("Invalid Home preferences")
            ui.see("TTY restored")
            ui.wait(status=int(invalid))

    def test_narrow_focus_survives_resize_and_filter(self):
        ui = self.open(size=(18, 52))
        ui.see("Repositories")
        ui.send("\t/")
        ui.see("Type to filter")
        ui.send("Proj")
        ui.see("› Proj")
        ui.resize(24, 120)
        ui.see("Repositories")
        ui.see("› Proj")
        ui.resize(18, 52)
        ui.see("› Proj")
        ui.send("\x1b")
        ui.see("▸ Sessions")
        ui.send("\t")
        ui.see("Repositories")
        ui.send("q")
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
        ui.send("\t\x14\x07")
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
        ui.see("[Docs]")
        ui.send("\x14")
        ui.see("TAG · DOCS")
        ui.send("\x07")
        ui.see("Tags saved. Sidebar update unconfirmed.")
        # The tag row can precede the warning in the same repaint. see()
        # consumes everything through the warning, including that row.
        saved = "[Docs, Backburner, Straße]"
        if not any(saved in ui.rendered_row(i) for i in range(ui.screen.lines)):
            ui.see(saved)
        ui.send("\x1b")
        ui.wait()
        self.assertEqual(group.read_text(), "Docs\nBackburner\nStraße")
        self.assertEqual(sum("regroup=session:project" in c for c in self.calls("do")), 2)

    def test_filter_refresh_failure_keeps_saved_filter_and_warns(self):
        self.fake("rex", 'if "filters=all" in args: sys.exit(1)\n' + CAPTURE + REX)
        (self.home / "choice").write_text("Hide Backburner")
        ui = self.open("--attention", size=(32, 164))
        ui.see("1 · Project")
        ui.send("\x16")
        ui.see("Tags saved. Tab update unconfirmed.")
        ui.send("\x1b")
        ui.wait()
        self.assertEqual((self.attention / "hidden-tags").read_text(), "Backburner")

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
        self.assertTrue(any("filters=session:project" in c for c in self.calls("do")))
        self.assertTrue(any("filters=all" in c for c in self.calls("do")))
        self.assertFalse(any("regroup=session:project" in c for c in self.calls("do")))

    def test_dashboard_defaults_to_questions_across_tags(self):
        group = self.attention / "session:project/group"
        group.parent.mkdir(parents=True)
        group.write_text("Backburner")
        self.pane.update(state="blocked", updated_at="2026-01-01T00:00:00Z")
        sid = "session:busy"
        busy = dict(self.pane, id="block:busy", session_id=sid, state="working",
                    updated_at="2026-02-01T00:00:00Z", codex=False)
        self.sessions.append(dict(session_id=sid, label="Routine", panes=[busy]))
        self.put("sessions", self.sessions)
        ui = self.open("--attention", size=(30,155))
        ui.see("Answer agent")
        ui.see("Backburner")
        ui.see("Routine")
        ui.send("\x1b")
        ui.wait()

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
        ui.see("[Docs]")
        ui.send("\x14")
        ui.see("TAG · DOCS")
        ui.send("\x1b")
        ui.wait()
        self.assertEqual((self.attention / "hidden-tags").read_text(), "")

    def test_collapsed_project_uses_shared_pr_and_child_agents(self):
        url = "https://github.com/example/repo/pull/2"
        sibling = dict(self.pane, id="block:other", block_id="block:other", selected=False,
                       window="window:other", window_id="window:other")
        self.sessions[0]["panes"].append(sibling)
        self.put("sessions", self.sessions)
        tasks = [dict(id=name, name=name, window=pane["window"], root=str(self.repo), repo=str(self.repo))
                 for name, pane in zip(("one", "two"), (self.pane, sibling))]
        job = dict(id="job", url=url, state="Verify merge", head="a", activity_at=25)
        project = dict(id="p", sid=self.here["session_id"], name="Demo", repo=str(self.repo),
                       tasks=tasks, reviews=dict(job=job))
        self.put(self.projects / "index.json", dict(p=project))

        def check(expected):
            ui = self.open("--attention", size=(30, 155))
            ui.see("1 · Project  (2)")
            rows = (ui.rendered_row(y) for y in range(ui.screen.lines))
            row = next(row for row in rows if "1 · Project  (2)" in row)
            ui.send("\x1b")
            ui.wait()
            self.assertIn(expected + " ", row)
            if expected == "Merge ready":
                self.assertNotIn("PR alert", row)

        for expected, attempt in self.shared_pr_cases(tasks, url):
            project["reviews"] = dict(job=job) if attempt else {}
            self.put(self.projects / "index.json", dict(p=project))
            check(expected)
        project["reviews"] = dict(job=job)
        self.put(self.projects / "index.json", dict(p=project))
        original = dict(url=url, number=2, state="OPEN", headRefOid="b", githubObservedAt=26)
        copy = dict(state="OPEN", headRefOid="b", githubLookupAt=26)
        partial = dict(copy, url=url, number=2, incomplete=True, githubLookupAt=30,
                       checksState="FAILED", rexEvidence=[copy])
        for one, two in [(partial, original), (original, partial)]:
            self.put(self.attention / "task:one/snapshot.json", dict(prs=[one], stale=False))
            self.put(self.attention / "task:two/snapshot.json", dict(prs=[two], stale=False))
            project["merge_checks"] = {}
            self.put(self.projects / "index.json", dict(p=project))
            check("Verify merge")
            project["merge_checks"]["job"] = dict(url=url, state="OPEN", githubObservedAt=26)
            self.put(self.projects / "index.json", dict(p=project))
            check("Fix CI")
        project["reviews"] = {}
        self.put(self.projects / "index.json", dict(p=project))
        behind = dict(original, mergeStateStatus="BEHIND")
        gap = dict(copy, url=url, number=2, incomplete=True, githubLookupAt=30, reviewPending=True)
        self.put(self.attention / "task:one/snapshot.json", dict(prs=[behind], stale=False))
        self.put(self.attention / "task:two/snapshot.json", dict(prs=[gap], stale=False))
        check("Update base")
        old = dict(url=url, number=2, state="OPEN", headRefOid="a", githubObservedAt=10, checksState="FAILED")
        reopened = dict(url=url, number=2, state="OPEN", incomplete=True, githubLookupAt=30, rexClosedAt=20)
        self.put(self.attention / "task:one/snapshot.json", dict(prs=[old], stale=False))
        self.put(self.attention / "task:two/snapshot.json", dict(prs=[reopened], stale=False))
        check("Refresh PR")
        for draft, hint in [(False, "Review PR"), (True, "Draft")]:
            explicit = dict(url=url, number=2, state="OPEN", isDraft=draft, githubObservedAt=25)
            partial = dict(reopened, isDraft=not draft, rexDraftAt=21, reviewPending=True)
            self.put(self.attention / "task:one/snapshot.json", dict(prs=[explicit], stale=False))
            self.put(self.attention / "task:two/snapshot.json", dict(prs=[partial], stale=False))
            check(hint)
        sibling["state"] = "blocked"
        self.put("sessions", self.sessions)
        check("Answer agent")

    def test_narrow_home_retained_changes_label(self):
        task = dict(id="one", name="Web", window=self.here["window_id"],
                    root=str(self.repo), repo=str(self.repo))
        project = dict(id="p", sid=self.here["session_id"], name="Demo", repo=str(self.repo), tasks=[task])
        self.put(self.projects / "index.json", dict(p=project))
        folder = self.attention / "task:one"
        folder.mkdir(parents=True, exist_ok=True)
        pr = dict(url="https://github.com/example/repo/pull/2", number=2, state="OPEN",
                  headRefOid="a", incomplete=True, ci="CI ?", review="Review ?",
                  rexPriorAlerts=dict(headRefOid="a", reviewDecision="CHANGES_REQUESTED",
                                      review="Changes requested", attention=True))
        self.put(folder / "snapshot.json", dict(prs=[pr], stale=False))
        ui = self.open(size=(20, 48))
        ui.see("Repositories")
        ui.send("\t")
        ui.see("▸ 1 · Project")
        ui.send(" ")
        ui.see("↳ Web")
        rows = (ui.rendered_row(y) for y in range(ui.screen.lines))
        row = next(row for row in rows if "↳ Web" in row)
        ui.send("q")
        ui.wait()
        self.assertIn("Revise PR", row)
        self.assertIn("Changes", row)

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
