"""Real terminal input and drawing with a fake Rex app and a disposable registry."""

import fcntl
import os
import time
import unittest
from rex_fixture import BIN, Native, REX, ROOT, Terminal
from importlib import import_module

reviews = import_module("rex-native-reviews")
URL = reviews.URL


class BoardFixture(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.here["window_id"] = "window:board"
        self.env["REX_CLIENT"] = "client:stale"
        self.put("identity", self.here)
        self.env["CHOOSE"] = "First"
        self.shell("fzf", 'cat > "$HOME/options"; echo "$CHOOSE"')
        self.fake(
            "rex",
            """
if args[0]=="ls":
    # No network refresh should replace the fixtures.
    reply(dict(sessions=[]))
if args[:2]==["window","rename"]: reply(True)
if args[0]=="capture": print("Preview available");sys.exit(0)
"""
            + REX,
        )
        self.fake("gh", reviews.GH)
        self.fake("codex", reviews.CODEX)
        # A background remote lookup can outlive the terminal and race HOME cleanup.
        # Model a clean checkout. Successful read-tree must also create
        # the private index that the subsequent status checks.
        self.shell("git", """
case " $* " in
    *" read-tree "*) touch "${GIT_INDEX_FILE:?}" ;;
esac
""")
        self.put("fork", str(reviews.uuid4()))
        self.pr = dict(
            url=URL,
            number=3,
            state="OPEN",
            title="Improve search",
            headRefOid=reviews.HEAD,
            baseRefName="main",
            baseRefOid=reviews.BASE,
            isDraft=False,
            mergeStateStatus="CLEAN",
            reviewDecision=None,
            reviewRequests=dict(totalCount=0),
            latestReviews=dict(totalCount=0, nodes=[]),
            commits=dict(
                nodes=[dict(commit=dict(oid=reviews.HEAD, statusCheckRollup=dict(state="SUCCESS")))]
            ),
        )
        self.put("github", self.pr)
        self.index = self.projects / "index.json"
        self.marker = self.projects / ("input-" + self.env["REX_BLOCK"])
        self.dir = self.projects / "p"
        self.dir.mkdir()
        self.addCleanup(self.stop_review_daemon)
        (self.dir / "brief.md").write_text("Example brief\n")
        (self.dir / "decisions.md").write_text("- Example decision\n")
        self.agent = dict(thread=self.thread, block=self.pane["id"], revision="saved")
        t = dict(
            window="window:task",
            repo=str(self.home),
            root=str(self.home),
            base="main",
            prompt="An original task",
            branch="topic",
            lead=True,
            after=[],
            seen=0,
        )
        self.lead = dict(t, activity_at=1800000000, id="lead", name="First", main_agent=self.agent, tab="Task")
        self.owner = dict(t, id="owner", name="Owner", window="window:owner", lead=False)
        self.plan = dict(
            id="plan",
            seen=0,
            name="Plan",
            repo=str(self.home),
            base="HEAD",
            prompt="a plan",
            branch="new",
            lead=False,
            after=[],
        )
        self.p = dict(
            id="p",
            name="Sample Project",
            sid=self.here["session_id"],
            repo=str(self.home),
            revision=1,
            tasks=[self.lead, self.plan, self.owner],
            events=[dict(at=100, message="Launched First")],
            overview=self.here["window_id"],
        )
        self.pane.update(cwd=str(self.home))
        self.sessions[0]["panes"].append(
            dict(
                id="block:writer",
                window="window:owner",
                session_id=self.here["session_id"],
                selected=False,
                codex=False,
                state="shell",
                rank=7,
                cwd=str(self.home),
            )
        )
        self.put("sessions", self.sessions)
        self.put(
            "windows",
            [
                self.tab("window:task", "Task", "block:agent"),
                self.tab("window:owner", "Owner", "block:writer"),
                self.tab("window:board", "Overview", "block:caller"),
            ],
        )
        (self.attention / "task:owner").mkdir(parents=True)
        self.items = [
            dict(
                self.pr,
                createdAt="2026-10-18T11:00:00Z",
                ci="Checks passed",
                review="Approved",
                stale=False,
            ),
            dict(
                self.pr, number=1, url=URL[:-1] + "1", title="Closed work", state="MERGED", stale=False
            ),
        ]

    def stop_review_daemon(self):
        # A review can finish before the daemon writes its final feedback.
        # Retire the disposable project and wait for the daemon to release it
        # before TemporaryDirectory removes the registry.
        fifo = self.dir / "daemon.fifo"
        if not fifo.is_fifo():
            return
        with (self.projects / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.index.unlink(missing_ok=True)
        with fifo.open("r+b", buffering=0) as wake:
            wake.write(b"!")
        with (self.dir / "daemon.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)

    def seed(self):
        self.put(self.index, dict(p=self.p))
        self.put(self.attention / "task:owner/snapshot.json", dict(prs=self.items, stale=False))

    def start(self, size=(34, 136)):
        self.seed()
        ui = self.ui = Terminal(self, [BIN, "project", "board"], size=size)
        ui.see("Tasks · ")
        return ui

    def mode(self, expected):
        import select

        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                fields = self.marker.read_text().splitlines()
            except FileNotFoundError:
                if expected is None:
                    return None
            else:
                if len(fields) == 2 and fields[1] == expected:
                    return fields[0]
            if select.select([self.ui.fd], [], [], 0.03)[0]:
                self.ui.receive(os.read(self.ui.fd, 65536))
        self.fail(f"Did not switch to {expected}. Last frame {self.ui.data[-350:]}")

    def tag(self, mode, key):
        return f"\x1d{self.mode(mode)} client:one {key}\x1d"

    def paste(self, mode, key):
        frame = self.tag(mode, key)
        # Rex wraps paste only for terminals that enabled bracketed paste.
        if self.ui.bracketed:
            frame = "\x1b[200~" + frame + "\x1b[201~"
        self.ui.send(frame)

    def current(self):
        return self.read(self.index)["p"]

    def finish(self, ui):
        ui.send("q")
        ui.wait()
        self.assertFalse(self.marker.exists())


class Board(BoardFixture):
    def shortcut(self, window, size=(24, 90), command=None):
        self.here["window_id"] = window
        self.put("identity", self.here)
        self.seed()
        ui = self.ui = Terminal(self, command or [BIN, "attention", "--tab-prs"], size=size)
        ui.see("Project PRs  ·  Open")
        return ui

    def test_shortcut_reads_cache_until_refresh(self):
        (self.dir / "brief.md").unlink()  # Overview-only data must not gate the picker.
        ui = self.shortcut(self.owner["window"])
        ui.see("Cached · r to refresh")
        ui.send("\t")
        ui.see("Closed work")
        self.assertFalse(self.calls("session"))
        self.assertFalse(self.calls("do"))
        self.assertFalse(self.calls("ls"))
        self.assertNotIn('"gh"', self.log.read_text())
        ui.send("r")
        ui.see("Refreshing checks")
        ui.see("Cached · r to refresh")
        self.assertTrue(self.calls("ls"))
        self.finish(ui)

    def test_graphite_shortcut_orders_cached_parent_before_task_child(self):
        self.put(self.projects / "repositories.json", {"example/repo": {"workflow": "graphite"}})
        self.items[0].update(headRefName="child", baseRefName="base")
        parent = dict(self.items[0], url=URL[:-1]+"2", number=2, title="Parent",
                      headRefName="base", baseRefName="main")
        folder = self.attention / "task:lead"
        folder.mkdir()
        self.put(folder / "snapshot.json", dict(prs=[parent], stale=False))
        ui = self.shortcut(self.owner["window"], (34, 136))
        ui.see("base → main")
        ui.send("j")
        ui.see("child → base")
        self.assertNotIn('"gh"', self.log.read_text())
        self.finish(ui)

    def test_graphite_shortcut_keeps_parent_first_when_child_ci_fails(self):
        self.put(self.projects / "repositories.json", {"example/repo": {"workflow": "graphite"}})
        child = self.items[0]
        child.update(headRefName="child", baseRefName="base", checksState="PENDING")
        self.items.append(dict(child, url=URL[:-1]+"2", number=2, title="Parent",
                               headRefName="base", baseRefName="main"))
        ui = self.shortcut(self.p["overview"], (34, 136))
        ui.see("base → main")
        child.update(checksState="FAILED", title="Child failed")
        self.put(self.attention / "task:owner/snapshot.json", dict(prs=self.items, stale=False))
        ui.see("Child failed · Fix CI", timeout=14)
        frame = "\n".join(ui.rendered_row(i) for i in range(ui.screen.lines))
        self.assertLess(frame.index("Parent"), frame.index("Child failed"))
        self.assertIn("1/2", frame)
        self.finish(ui)

    def test_shortcut_lead_without_pr(self):
        ui = self.shortcut(self.lead["window"], (11, 32))
        ui.see("Improve search")
        ui.send("\t")
        ui.see("Closed work")
        ui.send("\t")
        ui.see("Improve search")
        self.paste("pr", "t")
        ui.wait()
        self.assertTrue(any("window_id=window:owner" in call for call in self.calls("-C")))

    def test_shortcut_dismissal(self):
        for key in ("\x1b", "q", "P"):
            ui = self.shortcut(self.owner["window"])
            ui.send(key)
            ui.wait()
            self.assertFalse(self.marker.exists())
        self.assertFalse(self.calls("do"))

    def test_shortcut_queued_report_escape(self):
        import signal
        import subprocess

        command = subprocess.check_output(
            ["luajit", "tests/rex-navigation.lua", "--pr-command"], cwd=ROOT, text=True
        ).split("\0")
        tool = self.home / ".local/bin/rex-tools"
        tool.parent.mkdir(exist_ok=True)
        tool.symlink_to(BIN)

        self.p["reviews"] = dict(review=dict(
            id="review", url=URL, state="Changes requested", summary="Saved report",
        ))
        ui = self.shortcut(self.owner["window"], (34, 136), command)
        token = self.mode("pr")
        os.killpg(ui.process.pid, signal.SIGSTOP)
        try:
            os.waitpid(ui.process.pid, os.WUNTRACED)
            ui.send("i")
            self.assertEqual(self.mode("pr"), token)
            ui.send("\x1b")
        finally:
            os.killpg(ui.process.pid, signal.SIGCONT)
        ui.see("Review report")
        ui.see("Project PRs  ·  Open")
        self.assertEqual(self.mode("pr"), token)
        self.assertIsNone(ui.process.poll())
        self.assertFalse(self.calls("do"))
        ui.send("\x1b")
        ui.wait()
        self.assertEqual([call[-1] for call in self.calls("do")], ["dismiss_picker=block:caller"])

    def test_shortcut_task_first(self):
        other = dict(self.items[0], url=URL[:-1] + "9", number=9, title="Newest elsewhere",
                     createdAt="2026-11-01")
        folder = self.attention / "task:lead"
        folder.mkdir()
        self.put(folder / "snapshot.json", dict(prs=[other, self.items[0]], stale=False))
        self.items.append(dict(self.items[0], url=URL[:-1] + "4", number=4, title="Older local",
                               createdAt="2026-09-01"))
        ui = self.shortcut(self.owner["window"])
        ui.see("1/3")
        ui.see("Improve search")
        ui.see("Older local")
        ui.see("Newest elsewhere")
        ui.send("j")
        ui.see("2/3")
        ui.send("\t")
        ui.see("Closed work")
        ui.send("\t")
        ui.see("2/3")
        ui.send("\x1b")
        ui.wait()
        ui = self.shortcut(self.p["overview"])
        ui.see("Newest elsewhere")
        ui.see("Improve search")
        self.finish(ui)

    def test_legacy_verification_requires_a_recorded_check(self):
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Verify merge", merge=True
        ))
        self.items[0].update(githubObservedAt=time.time() - 60, reviewPending=False,
                             checksState="PASSED", mergeable="MERGEABLE")
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Verify merge")
        self.finish(ui)
        self.items[0]["githubObservedAt"] = time.time() + 60
        self.p["merge_checks"] = dict(job=dict(url=URL, state="OPEN", after=100, githubObservedAt=101))
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Merge ready")
        for y in range(ui.screen.lines):
            self.assertNotIn("Verify merge", ui.rendered_row(y))
        self.finish(ui)

    def test_verified_open_pr_clears_live_warning_but_keeps_report(self):
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Verify merge", merge=True,
            activity_at=100, review_outcome="Approved"
        ))
        self.items[0].update(githubObservedAt=101, reviewPending=False,
                             checksState="PASSED", mergeable="MERGEABLE")
        self.p["merge_checks"] = dict(job=dict(url=URL, state="OPEN", after=100, githubObservedAt=101))
        ui = self.shortcut(self.owner["window"], (20, 150))
        ui.see("Improve search · Merge ready")
        for y in range(ui.screen.lines):
            self.assertNotIn("Verify merge", ui.rendered_row(y))
        ui.send("i")
        ui.see("Review report")
        ui.see("Verify merge on GitHub")
        ui.send("i")
        ui.see("Project PRs")
        self.finish(ui)

    def assert_preview(self, ui, badge, action):
        title = f"Improve search · {action}"
        ui.see(title)
        rows = (ui.rendered_row(y) for y in range(ui.screen.lines))
        self.assertIn(badge, next(row for row in rows if title in row))

    def test_unresolved_merge_blocks_ready_badge_until_verified(self):
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Verify merge",
            merge=True, activity_at=100
        ))
        self.items[0].update(reviewPending=False, checksState="PASSED", mergeable="MERGEABLE")
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "🟡 #3", "Verify merge")
        self.finish(ui)
        self.items[0]["githubObservedAt"] = 101
        self.p["merge_checks"] = dict(job=dict(url=URL, state="OPEN", after=100, githubObservedAt=101))
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "🟢 #3", "Merge ready")
        self.finish(ui)

    def test_delivered_fix_does_not_hide_independent_failures(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Changes requested", activity_at=100,
            feedback={"lead": dict(state="verified received", thread=self.thread)}
        ))
        for checks, mergeable, action in [
            ("FAILED", "MERGEABLE", "Fix CI"),
            ("PASSED", "CONFLICTING", "Fix conflict"),
            ("PASSED", "MERGEABLE", "Agent fixing"),
        ]:
            self.items[0].update(checksState=checks, mergeable=mergeable, reviewPending=False)
            ui = self.shortcut(self.owner["window"], (20, 110))
            cached = "Revise PR" if action == "Agent fixing" else action
            ui.see(f"Improve search · {cached}")
            self.finish(ui)
            ui = self.start(size=(38, 172))
            self.assert_preview(ui, "🟡 #3", action)
            self.finish(ui)

    def test_retained_details_agree_across_pr_layouts(self):
        pr = self.items[0]
        prior = dict(state="OPEN", headRefOid=reviews.HEAD, githubLookupAt=10,
                     checksState="FAILED", ci="CI failed", reviewDecision="CHANGES_REQUESTED",
                     review="Changes requested")
        pr.update(incomplete=True, githubLookupAt=20, checksState="PASSED",
                  ci="CI passed", review="Approved", rexEvidence=[prior])
        for shortcut in (False, True):
            ui = self.shortcut(self.owner["window"], (36, 168)) if shortcut else self.start(size=(38, 184))
            ui.see("Fix CI")
            with self.subTest(shortcut=shortcut):
                rows = [ui.rendered_row(i) for i in range(ui.screen.lines)]
                top = next(i for i, row in enumerate(rows) if "Improve search" in row)
                self.assertIn("Last known CI failed", rows[top])
                self.assertIn("Last known Changes", rows[top + 1])
                if shortcut:
                    self.assertNotIn("CI passed", "".join(rows))
                    self.assertNotIn("Approved", "".join(rows))
            if shortcut:
                ui.resize(30, 54)
                ui.see("Fix CI · Last known")
            self.finish(ui)

        prior.update(checksState="PASSED", ci="CI passed")
        ui = self.shortcut(self.owner["window"], (36, 168))
        ui.see("Revise PR")
        ui.see("Last known Changes requested")
        self.finish(ui)
        pr.update(checksState="FAILED", ci="CI failed")
        ui = self.shortcut(self.owner["window"], (36, 168))
        ui.see("Fix CI")
        self.assertFalse(any("Last known CI" in ui.rendered_row(i) for i in range(ui.screen.lines)))
        self.finish(ui)
        pr.update(incomplete=False, checksState="PASSED", ci="CI passed",
                  reviewPending=False, mergeable="MERGEABLE")
        ui = self.shortcut(self.owner["window"], (36, 168))
        ui.see("Merge ready")
        ui.see("Approved")
        self.assertFalse(any("Last known" in ui.rendered_row(i) for i in range(ui.screen.lines)))
        self.finish(ui)

    def test_preview_original_lookup_survives_tied_copy(self):
        self.p["reviews"] = dict(job=dict(id="job", url=URL, head="a", state="Verify merge",
                                          merge=True, activity_at=15))
        original = dict(self.items[0], headRefOid="b", githubObservedAt=20)
        self.p["merge_checks"] = dict(job=dict(url=URL, state="OPEN", after=100, githubObservedAt=101))
        copy = dict(state="OPEN", headRefOid="b", githubLookupAt=20)
        partial = dict(self.items[0], headRefOid="b", githubLookupAt=30, incomplete=True,
                       checksState="FAILED", ci="CI failed", rexEvidence=[copy])
        folder = self.attention / "task:lead"
        folder.mkdir(parents=True, exist_ok=True)
        for lead, owner in [(partial, original), (original, partial)]:
            self.put(folder / "snapshot.json", dict(prs=[lead], stale=False))
            self.items[0] = owner
            ui = self.start(size=(38, 172))
            self.assert_preview(ui, "#3", "Fix CI")
            self.finish(ui)

    def test_base_update_remains_actionable_through_partial_refresh(self):
        for base, partial, review, expected in [
            ("BEHIND", False, False, "Update base"),
            ("BEHIND", True, False, "Update base"),
            ("BEHIND", True, True, "Update base"),
            ("BEHIND", False, True, "Update base"),
            ("CLEAN", True, True, "Review PR"),
        ]:
            self.items[0].update(mergeStateStatus=base, checksState="PENDING", ci="CI pending",
                                 incomplete=partial, reviewPending=review)
            ui = self.shortcut(self.owner["window"], (20, 110))
            with self.subTest(base=base, partial=partial, review=review):
                ui.see(" · " + expected)
            self.finish(ui)

    def test_preview_preserves_base_update_until_explicit_clean(self):
        prior = dict(state="OPEN", headRefOid=reviews.HEAD, githubLookupAt=10,
                     mergeStateStatus="BEHIND")
        pr = self.items[0]
        pr.pop("mergeStateStatus")
        pr.update(githubLookupAt=20, incomplete=True, reviewPending=True,
                  rexEvidence=[prior], checksState="PENDING", ci="CI pending")
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "#3", "Update base")
        self.finish(ui)
        pr["mergeStateStatus"] = "CLEAN"
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "#3", "Review PR")
        self.finish(ui)

    def test_reopened_preview_ignores_sibling_before_close(self):
        folder = self.attention / "task:lead"
        folder.mkdir(parents=True, exist_ok=True)
        old = dict(self.items[0], githubObservedAt=10, reviewDecision="CHANGES_REQUESTED")
        self.put(folder / "snapshot.json", dict(prs=[old], stale=False))
        self.items[0].update(incomplete=True, githubLookupAt=30, rexClosedAt=20)
        self.items[0].pop("headRefOid", None)
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "#3", "Refresh PR")
        self.finish(ui)

    def test_preview_uses_latest_explicit_draft_across_heads(self):
        folder = self.attention / "task:lead"
        folder.mkdir(parents=True, exist_ok=True)
        original = self.items[0].copy()
        for draft, hint in [(False, "Review PR"), (True, "Draft")]:
            explicit = dict(original, githubObservedAt=20, headRefOid="b", isDraft=draft)
            self.put(folder / "snapshot.json", dict(prs=[explicit], stale=False))
            self.items[0].update(incomplete=True, githubLookupAt=30, reviewPending=True,
                                 isDraft=not draft, rexDraftAt=10)
            ui = self.start(size=(38, 172))
            self.assert_preview(ui, "#3", hint)
            self.finish(ui)

    def test_record_stale_blocks_ready_badge_and_hint(self):
        self.items[0].update(stale=True, reviewPending=False, checksState="PASSED",
                             mergeable="MERGEABLE")
        ui = self.start(size=(38, 172))
        self.assert_preview(ui, "#3", "Refresh PR")
        self.assertFalse(any("🟢 #3" in ui.rendered_row(y) for y in range(ui.screen.lines)))
        self.finish(ui)
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Refresh PR")
        self.finish(ui)

    def test_missing_head_preserves_unresolved_merge_warning(self):
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Verify merge",
            merge=True, activity_at=100
        ))
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Verify merge")
        self.finish(ui)

        self.items[0].pop("headRefOid")
        self.items[0]["incomplete"] = True
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Verify merge")
        self.assertIn("Verify merge on GitHub", ui.rendered_row(1))
        self.finish(ui)

    def test_partial_refresh_does_not_reopen_settled_merge_warning(self):
        job = dict(id="job", url=URL, head=reviews.HEAD, state="Verify merge",
                   merge=True, activity_at=100)
        self.p["reviews"] = {"job": job}
        self.items[0].update(githubObservedAt=101, reviewPending=False,
                             checksState="PASSED", mergeable="MERGEABLE")
        self.p["merge_checks"] = dict(job=dict(url=URL, state="OPEN", after=100, githubObservedAt=101))
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Merge ready")
        self.finish(ui)

        # The native tab must be able to read the recorded settlement
        # after the original GitHub observation disappears from the snapshot.
        self.invoke("project", "update", "Checked PR")
        entry, = self.current()["review_badges"]
        self.assertEqual(entry["id"], job["id"])
        self.assertTrue(entry["resolved"])

        self.items[0].pop("githubObservedAt")
        self.items[0]["incomplete"] = True
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Refresh PR")
        for y in range(ui.screen.lines):
            self.assertNotIn("Verify merge", ui.rendered_row(y))
            self.assertNotIn("Merge ready", ui.rendered_row(y))
        ui.send("i")
        ui.see("Review report")
        ui.see("Verify merge on GitHub")
        ui.send("i")
        ui.see("Project PRs")
        self.finish(ui)

        self.items[0]["headRefOid"] = None
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Refresh PR")
        self.finish(ui)

        self.items[0]["headRefOid"] = reviews.HEAD
        self.p["reviews"]["retry"] = dict(job, id="retry", activity_at=102)
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Verify merge")
        self.finish(ui)

    def test_partial_refresh_preserves_same_head_local_findings(self):
        self.items[0].update(reviewPending=False, checksState="PASSED", mergeable="MERGEABLE")
        finding = dict(id="finding", url=URL, head=reviews.HEAD,
                       state="Changes requested", activity_at=100)
        self.p["reviews"] = {"finding": finding}

        def check_action(action):
            ui = self.shortcut(self.owner["window"], (20, 110))
            ui.see(f"Improve search · {action}")
            self.finish(ui)

        check_action("Revise PR")
        self.items[0]["incomplete"] = True
        check_action("Revise PR")
        self.p["reviews"]["approval"] = dict(finding, id="approval", state="Passed", activity_at=101)
        check_action("Refresh PR")
        self.items[0]["incomplete"] = False
        check_action("Merge ready")

    def test_cancelled_review_keeps_outstanding_changes_on_same_head(self):
        self.items[0].update(reviewPending=False, checksState="PASSED", mergeable="MERGEABLE")
        finding = dict(id="finding", url=URL, head=reviews.HEAD,
                       state="Changes requested", activity_at=100)
        self.p["reviews"] = {"finding": finding}
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Revise PR")
        self.finish(ui)
        later = dict(finding, id="later", state="Cancelled", merge=False, activity_at=101)
        self.p["reviews"]["later"] = later
        finding["summary"] = "Outstanding findings"
        ui = self.shortcut(self.owner["window"], (32, 150))
        ui.see("Improve search · Revise PR")
        ui.send("i")
        ui.see("Review report")
        ui.see("Outstanding findings", timeout=2)
        ui.send("i")
        self.mode("pr")
        self.finish(ui)
        self.p["reviews"]["approval"] = dict(later, id="approval", state="Passed", activity_at=102)
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Merge ready")
        self.finish(ui)

    def test_cancelled_review_does_not_clear_merge_verification(self):
        job = dict(id="uncertain", url=URL, head=reviews.HEAD, state="Verify merge", merge=True)
        self.p["reviews"] = {"uncertain": job}
        for attempt in [None, dict(job, id="later", state="Cancelled", merge=False)]:
            if attempt:
                self.p["reviews"]["later"] = attempt
            ui = self.shortcut(self.owner["window"], (20, 110))
            ui.see("Improve search · Verify merge")
            self.finish(ui)

    def test_report_follows_warning_until_settled(self):
        warning = dict(id="warn", url=URL, head=reviews.HEAD, state="Verify merge",
                       merge=True, activity_at=100, summary="Uncertain submission")
        self.items[0].update(checksState="PASSED", reviewPending=False, mergeable="MERGEABLE")
        for shortcut, state in [(True, "Cancelled"), (False, "Passed")]:
            later = dict(id="later", url=URL, head=reviews.HEAD, state=state,
                         activity_at=102, summary="Subsequent review")
            # Settlement receipts are durable per attempt.
            key = "first" if shortcut else "second"
            self.p["reviews"] = {key: dict(warning, id=key), "later": later}
            for settled in (False, True):
                self.items[0]["githubObservedAt"] = 101 if settled else 99
                self.p["merge_checks"] = {key: dict(url=URL, state="OPEN", githubObservedAt=101)} if settled else {}
                if shortcut:
                    ui = self.shortcut(self.owner["window"], (32, 150))
                else:
                    ui = self.start(size=(32, 150))
                    ui.send("P")
                    self.mode("pr")
                ui.see("Improve search · " + ("Merge ready" if settled else "Verify merge"))
                ui.send("i")
                ui.see("Review report")
                with self.subTest(state=state, settled=settled):
                    ui.see("Subsequent review" if settled else "Uncertain submission", timeout=1)
                ui.send("i")
                self.mode("pr")
                if not shortcut:
                    ui.send("q")
                    self.mode("main")
                self.finish(ui)

    def test_warning_report_does_not_redirect_cancellation(self):
        active = self.busy_reviews(count=1)["0"]
        active.update(url=URL, head=reviews.HEAD)
        warning = dict(id="warn", url=URL, head=reviews.HEAD, state="Verify merge",
                       merge=True, summary="Uncertain submission")
        self.p["reviews"] = {"warn": warning, "0": active}
        ui = self.shortcut(self.owner["window"], (32, 150))
        ui.see("Improve search · Verify merge")
        ui.send("i")
        ui.see("Review report")
        ui.see("Uncertain submission", timeout=2)
        ui.send("i")
        self.mode("pr")
        ui.send("X")
        ui.see("Cancelled 0")
        jobs = self.current()["reviews"]
        self.assertEqual(jobs["0"]["state"], "Cancelled")
        self.assertEqual(jobs["warn"]["state"], "Verify merge")
        self.finish(ui)

    def test_shortcut_incomplete_pr_still_needs_merge_verification(self):
        self.p["reviews"] = dict(job=dict(
            id="job", url=URL, head=reviews.HEAD, state="Verify merge", merge=True
        ))
        self.items[0]["incomplete"] = True
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Verify merge")
        self.finish(ui)

    def test_shortcut_review_required_while_checks_run(self):
        self.items[0].update(reviewDecision="REVIEW_REQUIRED", checksState="PENDING")
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Review PR")
        self.finish(ui)

    def test_shortcut_review_of_previous_head_keeps_failure_visible(self):
        self.p["reviews"] = self.busy_reviews(count=1)
        self.p["reviews"]["0"].update(url=URL, head=reviews.HEAD)
        self.items[0].update(headRefOid="c" * 40, checksState="FAILED")
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Improve search · Fix CI")
        self.assertFalse(any("👀 #3" in ui.rendered_row(y) for y in range(ui.screen.lines)))
        self.finish(ui)

    def test_shortcut_failure_beats_local_draft(self):
        self.items[0]["isDraft"] = True
        other = dict(self.items[0], number=9, url=URL[:-1]+"9", title="Sibling",
                     isDraft=False, checksState="FAILED")
        folder = self.attention / "task:lead"
        folder.mkdir()
        self.put(folder / "snapshot.json", dict(prs=[other], stale=False))
        ui = self.shortcut(self.owner["window"], (20, 110))
        ui.see("Sibling · Fix CI")
        ui.see("Improve search · Draft")
        ui.resize(20, 32)
        ui.see("Sibling")
        ui.see("Fix CI")
        self.finish(ui)

    def test_shortcut_merge_requires_confirmation(self):
        ui = self.shortcut(self.lead["window"], (34, 136))
        ui.send("M")
        ui.see("y Send request")
        self.assertIn('"gh", "api", "graphql"', self.log.read_text())
        ui.send("n")
        self.mode("pr")
        self.finish(ui)
        self.assertFalse(self.current().get("reviews"))
        self.assertFalse((self.home / "merges").exists())

    def test_shortcut_no_open_prs(self):
        self.items.pop(0)
        ui = self.shortcut("window:shell", (12, 32))
        ui.see("No open PRs · Tab history")
        ui.send("\t")
        ui.see("Closed work")
        self.finish(ui)

    def approved(self, **updates):
        pr = dict(self.pr, reviewDecision="APPROVED", isCrossRepository=False)
        pr.update(updates)
        pr["latestReviews"] = dict(totalCount=1, nodes=[
            dict(state="APPROVED", commit=dict(oid=pr["headRefOid"]))])
        pr["commits"] = dict(nodes=[dict(commit=dict(oid=pr["headRefOid"], statusCheckRollup=dict(state="SUCCESS")))])
        return pr

    def test_remote_merge_without_local_approval_or_plan(self):
        self.p["reviews"] = dict(local=dict(id="local", state="Changes requested", url=URL,
                                              blocking="Local concern", merge=False,
                                              head=self.pr["headRefOid"], owners=["owner"],
                                              feedback=dict(owner=dict(state="verified received"))))
        self.put("github", self.approved())
        self.shell("codex", 'touch "$HOME/unexpected"; exit 1')
        ui = self.start()
        ui.send("Pv")
        ui.see("Unchanged head")
        self.assertEqual(list(self.current()["reviews"]), ["local"])
        ui.send("m")
        ui.see("GitHub approved · CI passed")
        ui.see("Skip local review")
        ui.send("n")
        ui.see("Cancelled")
        self.assertEqual(list(self.current()["reviews"]), ["local"])
        ui.send("m")
        ui.see("y Send request")
        ui.send("y")
        ui.see("✓ Started #3")
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            job = list(self.current()["reviews"].values())[-1]
            if job["state"] == "Merged":
                break
            time.sleep(.05)
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["route"], "remote")
        self.assertEqual(self.current()["reviews"]["local"]["feedback"]["owner"],
                         dict(state="verified received"))
        self.assertNotIn("thread", job)
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")
        self.assertFalse((self.home / "unexpected").exists())
        self.finish(ui)

    def test_remote_merge_requires_current_approval(self):
        stale = self.approved()
        stale["latestReviews"]["nodes"][0]["commit"]["oid"] = "f"*40
        self.put("github", stale)
        ui = self.start()
        ui.send("\tm")
        ui.see("GitHub approval of this head")
        self.assertFalse(self.current().get("reviews"))
        self.finish(ui)

    def graphite_stack(self, blocked=False, select_parent=False, local_parent="main", trunk="main",
                       switch_branch=False):
        self.put(self.projects / "repositories.json", {"example/repo":{"workflow":"graphite"}})
        base = self.approved(number=2, url=URL[:-1]+"2", headRefName="base",
                             headRefOid=reviews.BASE, baseRefOid="c"*40, title="First part")
        child = self.approved(headRefName="child", baseRefName="base", title="Second part")
        if blocked:
            base["reviewDecision"] = "REVIEW_REQUIRED"
        self.items = [child,base]
        self.put("chain", {"3":child,"2":base})
        self.fake("gh", """
assert "--method" not in args
n=next(x.split("=")[1] for x in args if x.startswith("number="))
reply(dict(data=dict(repository=dict(pullRequest=read("chain")[n]))))
""")
        self.shell("git", """case "$1" in
            remote) echo https://github.com/example/repo.git;;
            branch) cat "$HOME/checkout";;
            rev-parse) case "$*" in *heads/base) echo %s;; *) echo %s;; esac;;
            merge-base) exit 0;;
            *) exit 1;;
        esac""" % (reviews.BASE, reviews.HEAD))
        (self.home/"checkout").write_text("child")
        self.put("gt-local", dict(parent=local_parent, trunk=trunk, switch=switch_branch))
        self.fake("gt", """
if args[0]=="parent": print("base"); sys.exit(0)
if args[0]=="trunk": print(read("gt-local")["trunk"]); sys.exit(0)
if args[0]=="info":
    assert args == ["info","--branch=base","--no-interactive"]
    if read("gt-local")["switch"]: (home/"checkout").write_text("other")
    print("base\\n8 seconds ago\\n\\nParent: "+read("gt-local")["parent"]+"\\nChildren:\\n\\ncommit abc\\n    Parent: main")
    sys.exit(0)
put("gt-args",args)
""")
        for opener in ("open", "xdg-open"):
            self.fake(opener, 'put("opened",args)')
        ui = self.start()
        ui.send("P")
        ui.see("Merge stack")
        screen = "\n".join(ui.rendered_row(i) for i in range(ui.screen.lines))
        self.assertIn("↳ #2", screen)
        self.assertIn("base → main", screen)
        if not select_parent:
            ui.send("j")
            ui.see("child → base")
        ui.send("m")
        return ui

    def test_graphite_partial_stack_does_not_merge_checked_out_child(self):
        ui = self.graphite_stack(select_parent=True)
        ui.see("Confirm through #2")
        self.assertEqual(self.read("opened"), ["https://app.graphite.com/github/pr/example/repo/2"])
        self.assertFalse((self.home/"gt-args").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_stack_uses_graphite_confirmation(self):
        ui = self.graphite_stack()
        ui.see("Confirm through #3")
        self.assertEqual(self.read("opened"), ["https://app.graphite.com/github/pr/example/repo/3"])
        self.assertFalse((self.home/"gt-args").exists())
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_checkout_switch_preserves_selected_pr(self):
        ui = self.graphite_stack(switch_branch=True)
        ui.see("Confirm through #3")
        self.assertEqual((self.home/"checkout").read_text(), "other")
        self.assertEqual(self.read("opened"), ["https://app.graphite.com/github/pr/example/repo/3"])
        self.assertFalse((self.home/"gt-args").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_stack_parent_must_be_approved(self):
        ui = self.graphite_stack(blocked=True)
        ui.see("#2 · GitHub review decision")
        self.assertFalse((self.home/"gt-args").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_stack_rejects_wrong_parent_below_tip(self):
        ui = self.graphite_stack(local_parent="other")
        ui.see("Graphite parent mismatch for base")
        self.assertFalse((self.home/"gt-args").exists())
        self.assertFalse((self.home/"opened").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_stack_rejects_different_local_trunk(self):
        ui = self.graphite_stack(trunk="other")
        ui.see("Graphite trunk mismatch")
        self.assertFalse((self.home/"gt-args").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_graphite_preview_and_dependent_merge(self):
        self.put(self.projects / "repositories.json", {"example/repo": dict(
            workflow="graphite", provider="claude", trunk="develop")})
        ui = self.start()
        ui.send("P")
        ui.see("Claude opus · Graphite")
        ui.send("M")
        ui.see("Parent main first")
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_attention_selection_follows_identity_after_reordering(self):
        self.pane.update(state="blocked", updated_at="2025-01-01T00:00:00Z")
        self.put("sessions", self.sessions)
        self.items[0].update(checksState="FAILED")
        self.items.append(dict(self.items[0], number=4, url=URL[:-1]+"4",
                               checksState="PENDING", title="Another change"))
        ui = self.start(size=(38, 172))
        ui.see("Answer agent")
        ui.see("Fix CI")
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        ui.see("Tasks · 2 of 3", timeout=14)
        ui.see("Working")
        ui.send("\t")
        ui.see("1/2")
        self.items[0]["checksState"] = "PENDING"
        self.items[-1]["checksState"] = "FAILED"
        self.put(self.attention / "task:owner/snapshot.json", dict(prs=self.items, stale=False))
        ui.see("2/2", timeout=14)
        ui.send("P")
        ui.see("Project PRs")
        ui.see("CI pending")
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_sidebar_positions_include_unrelated_tabs(self):
        lead, owner, board = self.read("windows")
        shells = [self.tab(f"window:s{i}", "Shell", f"block:s{i}") for i in range(7)]
        self.put("windows", [board, owner, *shells, lead])
        self.p["tasks"].insert(0, dict(self.owner, id="gone", name="Gone", window="window:gone"))
        ui = self.start()
        ui.see("10 Lead · Task")
        ui.see(" 2 Owner")
        ui.see("Plan")
        ui.see("Gone")
        self.finish(ui)

    def test_finish_selects_next_ranked_task(self):
        self.owner["activity_at"] = 1900000000
        lead, owner, board = self.read("windows")
        self.put("windows", [owner, lead, board])
        ui = self.start()
        ui.send("x")
        ui.see("[y] Finish")
        ui.send("")
        ui.see("Tasks · 1 of 3")
        ui.send("x")
        ui.see("[y] Finish")
        ui.send("y")
        ui.see("Finished Owner")
        ui.see("Kept worktree")
        screen = " ".join(ui.rendered_row(i).strip() for i in range(ui.screen.lines))
        self.assertIn("git worktree remove", screen)
        ui.send("x")
        ui.see("Project lead role")
        ui.send("\x1b")
        ui.see("Tasks · 1 of 3")
        self.finish(ui)

    def test_finish_last_row_selects_previous_task(self):
        self.p["tasks"].remove(self.plan)
        ui = self.start()
        ui.send("j")
        ui.see("Tasks · 2 of 2")
        ui.send("x")
        ui.see("[y] Finish")
        ui.send("y")
        ui.see("Finished Owner")
        ui.send("x")
        ui.see("Project lead role")
        ui.send("\x1b")
        ui.see("Tasks · 1 of 2")
        self.finish(ui)

    def test_details_actions_and_decision(self):
        ui = self.start()
        ui.see("Project activity")
        ui.see("Latest decision")
        ui.send("?")
        ui.see("More actions")
        ui.see("Review task closure")
        ui.send("?v")
        ui.see("Project details  ·  Sample Project")
        self.mode(None)
        ui.send("c")
        ui.see("Decision ›")
        ui.send("Private test decision\r")
        ui.see("Private test decision")
        ui.send("\x1b")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(self.current()["revision"], 2)
        self.assertIn("Private test decision", (self.dir / "decisions.md").read_text())

    def test_initiating_app_required(self):
        ui = self.start()
        ui.send("\r")
        ui.see("No connected initiating Rex app")
        self.assertFalse(self.calls("-C"))
        ui.send("\x1b[200~\x1dbad client:one enter\x1d\x1b[201~")
        self.paste("main", "enter")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(
            self.calls("-C"),
            [
                [
                    "-C",
                    "client:one",
                    "do",
                    "session.select",
                    "session_id=session:project",
                    "window_id=window:task",
                ]
            ],
        )

    def test_partial_repaint_over_hidden_marker(self):
        ui = Terminal(self, ["cat"], size=(3, 20))
        ui.receive("🙈 Task".encode())
        self.assertIn("🙈 Task", ui.rows)
        # The terminal can split a repaint after overwriting the first cell.
        ui.receive(b"\rX")
        self.assertIn("X  Task", ui.rows)
        ui.receive(b"Y")
        self.assertIn("XY Task", ui.rows)

    def test_uncertain_merge_survives_base_change(self):
        self.check_uncertain_merge("MERGEABLE", "CLEAN")

    def test_uncertain_merge_precedes_new_conflict(self):
        self.check_uncertain_merge("CONFLICTING", "DIRTY")

    def test_older_unsettled_submission_in_both_views(self):
        self.check_uncertain_merge("CONFLICTING", "DIRTY", settled="later")

    def test_newer_unsettled_submission_in_both_views(self):
        self.check_uncertain_merge("CONFLICTING", "DIRTY", settled="prior")

    def check_uncertain_merge(self, mergeable, status, settled=None):
        self.items[0].update(baseRefOid="c"*40, mergeable=mergeable, mergeStateStatus=status)
        self.p["reviews"] = {"prior": dict(id="prior", url=URL, state="Verify merge", merge=True,
            head=reviews.HEAD, base="main", base_oid=reviews.BASE)}
        if settled:
            self.p["reviews"]["later"] = dict(self.p["reviews"]["prior"], id="later")
            self.p["merge_checks"] = {settled: dict(url=URL, state="OPEN", after=10, githubObservedAt=20)}
        ui = self.start(size=(32, 150))
        ui.see("Project activity")
        preview = "\n".join(ui.rendered_row(i) for i in range(10))
        ui.send("P")
        ui.see("Project PRs")
        ui.see("Improve search")
        banner = ui.rendered_row(1)
        action = ui.rendered_row(2)
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertIn("Verify merge on GitHub", preview)
        self.assertIn("Verify merge on GitHub", banner)
        if settled:
            unresolved = "prior" if settled == "later" else "later"
            self.assertIn("rex-project reviews " + unresolved, banner)
        self.assertNotIn("Review again", preview)
        self.assertNotIn("confirm again", banner)
        self.assertNotIn("rex-project rebase", action)

    def test_resolved_submission_clears_same_revision_banner(self):
        self.p["reviews"] = {"prior": dict(id="prior", url=URL, state="Verify merge", merge=True,
            head=reviews.HEAD, base="main", base_oid=reviews.BASE, activity_at=10)}
        self.p["merge_checks"] = {"prior": dict(url=URL, state="OPEN", githubObservedAt=20)}
        ui = self.start(size=(32, 150))
        ui.see("Project activity")
        preview = "\n".join(ui.rendered_row(i) for i in range(10))
        ui.send("P")
        ui.see("Project PRs")
        ui.see("Improve search")
        self.assertNotIn("Verify merge", preview + ui.rendered_row(1))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_conflict_refresh_same_revision(self):
        self.check_conflict_refresh("UNKNOWN", "Mergeability unknown")

    def test_conflict_cleared_same_revision(self):
        self.check_conflict_refresh("CLEAN", "Conflict cleared")

    def test_conflict_cleared_with_unsettled_submission(self):
        self.check_conflict_refresh("CLEAN", "Verify merge on GitHub", uncertain=True)

    def test_conflict_refresh_with_unsettled_submission(self):
        self.check_conflict_refresh("UNKNOWN", "Verify merge on GitHub", uncertain=True)

    def test_base_change_with_unsettled_submission(self):
        self.items[0].update(baseRefOid="c"*40)
        self.check_conflict_refresh("CLEAN", "Verify merge on GitHub", uncertain=True)

    def check_conflict_refresh(self, status, expected, uncertain=False):
        self.items[0].update(mergeable="MERGEABLE", mergeStateStatus=status, githubObservedAt=20)
        self.p["reviews"] = {}
        if uncertain:
            self.p["reviews"]["prior"] = dict(id="prior", url=URL, state="Verify merge",
                merge=True, activity_at=30, head=reviews.HEAD, base="main", base_oid=reviews.BASE)
        self.p["reviews"]["attempt"] = dict(id="attempt", url=URL, state="Failed", merge=True,
            head=reviews.HEAD, base="main", base_oid=reviews.BASE, conflict=True,
            merge_block="Merge blocked by conflicts with main · Rebase needed")
        ui = self.start(size=(32, 150))
        ui.see("Project activity")
        preview = "\n".join(ui.rendered_row(i) for i in range(10))
        ui.send("P")
        ui.see("Project PRs")
        ui.see("Improve search")
        banner, action = ui.rendered_row(1), ui.rendered_row(2)
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.seed()
        plan = self.invoke("project", "rebase", "Owner")
        for surface, text in [("preview", preview), ("banner", banner), ("CLI", plan)]:
            with self.subTest(surface=surface):
                self.assertIn(expected, text)
                self.assertNotIn("updated", text.lower())
        self.assertNotIn("rex-project rebase", action)

    def test_updated_base_clears_old_conflict_in_preview_and_list(self):
        self.items[0].update(baseRefOid="c"*40, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
        self.p["reviews"] = {"prior": dict(id="prior", url=URL, state="Failed", merge=True,
            head=reviews.HEAD, base="main", base_oid=reviews.BASE, conflict=True,
            merge_block="Merge blocked by conflicts with main · Rebase needed")}
        ui = self.start(size=(32, 150))
        ui.see("Updated · Review again")
        ui.send("P")
        ui.see("PR updated · Review and confirm again")
        ui.see("Improve search")
        self.assertNotIn("Rebase", "\n".join(ui.rendered_row(i) for i in range(8)))
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.seed()
        self.assertIn("PR updated · Review and confirm again", self.invoke("project", "rebase", "Owner"))

    def test_m_explains_one_owner_rebase(self):
        self.owner["main_agent"] = dict(block="block:writer", thread=str(reviews.uuid4()))
        self.put("github", dict(self.pr, mergeable="MERGEABLE", headRefName="topic",
                                isCrossRepository=False))
        ui = self.start(size=(32,150))
        ui.send("PM")
        ui.see("y Send request")
        # The confirmation wraps inside its frame regardless of terminal width.
        text = " ".join(" ".join(ui.rendered_row(i).replace("│", " ")
                                for i in range(32)).split())
        self.assertIn("one owner rebase", text)
        self.assertIn("without a second review", text)
        ui.send("n")
        self.mode("pr")
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_conflict_visible_without_opening_report(self):
        self.items[0].update(mergeable="CONFLICTING", mergeStateStatus="DIRTY")
        self.p["reviews"]={"attempt":dict(id="attempt",url=URL,state="Failed",merge=True,
            head=reviews.HEAD, base="main",base_oid=reviews.BASE,approve=True,passed=True,
            review_outcome="Passed",merge_outcome="Blocked",conflict=True,files=["shared.rs"],
            merge_block="Merge blocked by conflicts with main · Rebase needed")}
        ui=self.start(size=(32,150))
        ui.see("Conflicts · Rebase · Owner")
        self.assertIn("Review passed", "\n".join(ui.rendered_row(i) for i in range(10)))
        ui.send("P")
        ui.see("Review passed · Merge blocked by conflicts with main · Rebase needed")
        ui.see("shared.rs")
        # Once the daemon discovers the conflict the action is the existing
        # request. Do not prompt for a second delivery.
        if "rex-project rebase rb-" not in ui.rendered_row(2):
            ui.see("rex-project rebase rb-")
        self.assertIn("Owner", ui.rendered_row(2))
        self.assertNotIn("--request", ui.rendered_row(2))
        ui.send("i")
        ui.see("Conflict files · shared.rs")
        ui.send("iq")
        self.mode("main")
        self.finish(ui)

    def test_preview_and_task_shortcut(self):
        # Navigation by PR must still reach owners with hidden tags.
        self.owner["labels"] = ["Backburner"]
        self.p["hidden_labels"] = ["backburner"]
        ui = self.start(size=(25, 88))
        ui.see("1 hidden")
        ui.send("\t")
        ui.see("1/1")
        ui.send(self.tag("pr", "t"))
        ui.see("Tasks · ")
        ui.send("P")
        ui.see("Project PRs  ·  Active")
        ui.see("Improve search")
        ui.send("\t")
        ui.see("History")
        ui.see("Closed work")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertTrue(any("window_id=window:owner" in call for call in self.calls("-C")))

    def test_overview_edit_and_restore_task_visibility(self):
        self.env["CHOOSE"] = "Hide Docs"
        self.p["tasks"] = [self.lead, self.owner, self.plan]
        self.owner["labels"] = ["Docs"]
        self.plan["labels"] = ["docs"]
        self.items[0]["attention"] = True
        self.pane["state"] = "blocked"
        self.put("sessions", self.sessions)
        ui = self.start(size=(34, 180))
        ui.send("#")
        ui.see("Type to find or create")
        ui.send("dOcS, Docs, backburner\r")
        ui.see("✓ Backburner")
        ui.send("\x1b")
        ui.see("[Docs, Backburner]")
        self.assertEqual(self.current()["tasks"][0]["labels"], ["Docs", "Backburner"])
        ui.send("H")
        ui.see("3 hidden · Attention 2")
        ui.see("🙈 ◆ Lead · Task")
        ui.see("🙈 Owner")
        ui.see("🙈 Plan")
        self.assertEqual(self.current()["hidden_labels"], ["Docs"])
        self.shell("fzf", "cat >/dev/null; echo 'Reset filters'")
        ui.send("H")
        ui.see("1 of 3")
        ui.send("#")
        ui.see("Type to find or create")
        ui.send("\r\x1b[B\r")
        ui.see("· Docs")
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)
        self.assertFalse(self.current()["tasks"][0]["labels"])
        self.assertEqual(self.current()["hidden_labels"], [])

    def test_hidden_tab_number_after_visible_plan(self):
        lead, owner, board = self.read("windows")
        shells = [self.tab(f"window:s{i}", "Shell", f"block:s{i}") for i in range(7)]
        self.put("windows", [board, owner, *shells, lead])
        self.lead["labels"] = ["Straße"]
        self.p["hidden_labels"] = ["STRASSE"]
        ui = self.start()
        ui.see(" 2 Owner")
        ui.see("Plan")
        ui.see("10 🙈 Lead · Task")
        self.finish(ui)

    def test_hidden_tasks_stay_selectable_above_finished_tasks(self):
        self.lead["labels"] = ["Docs"]
        past = dict(self.plan, id="past", name="Past", finished="done", labels=["Docs"])
        self.p["tasks"] = [past, self.lead, self.owner, self.plan]
        self.env["CHOOSE"] = "Hide Docs"
        ui = self.start()
        ui.see("Lead · Task")
        ui.send("H")
        ui.see("3 of 4 · 2 hidden")
        ui.see("Owner")
        ui.see("Plan")
        ui.see("🙈 Lead · Task")
        ui.see("🙈 Past")
        ui.send("#")
        ui.see("✓ Docs")
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)

    def test_inline_tag_search_stays_in_place(self):
        self.lead["labels"] = [f"Tag{i}" for i in range(12)]
        ui = self.start(size=(24, 90))
        ui.send("#")
        ui.see("1/13")

        def background(label):
            row = next(i for i in range(ui.screen.lines) if label in ui.rendered_row(i))
            col = ui.rendered_row(row).index(label)
            return ui.screen.buffer[row][col].bg

        selected = background("· Backburner")
        self.assertNotEqual(selected, "default")
        self.assertEqual(background("✓ Tag0"), "default")
        ui.send("\x1b[B")
        ui.see("2/13")
        self.assertEqual(background("· Backburner"), "default")
        self.assertEqual(background("✓ Tag0"), selected)
        ui.send("\x15\x7f")
        ui.send("z")
        repaint = ui.see("+ Create z")
        self.assertNotIn("Tags · Task".encode(), repaint)
        self.assertNotIn(b"1/13", repaint)
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)

    def test_inline_tags_keep_selection_on_resize(self):
        self.lead["labels"] = ["Docs"]
        ui = self.start()
        ui.send("#")
        ui.see("✓ Docs")
        self.mode(None)
        ui.send("\x1b[B")
        ui.see("2/2")
        ui.resize(12, 45)
        ui.send("\r")
        ui.see("· Docs")
        self.assertEqual(self.current()["tasks"][0]["labels"], [])
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)

    def test_inline_tags_preserve_concurrent_edits_and_share_names(self):
        self.lead["labels"] = ["Docs"]
        self.plan["labels"] = ["Review"]
        group = self.attention / "session:other"
        group.mkdir()
        (group / "group").write_text("Shared\n")
        ui = self.start()
        ui.send("#")
        ui.see("✓ Docs")
        ui.send("\x1b[B")
        ui.see("2/4")
        p = self.current()
        p["tasks"][0]["labels"].append("Work")
        self.put(self.index, dict(p=p))
        ui.send("\r\x1b[B\rsha\r")
        ui.see("✓ Shared")
        ui.send("bad!\r")
        ui.see("Use 1–24 letters")
        ui.send("\x15New tag")
        ui.see("+ Create New tag")
        ui.send("\r")
        ui.see("✓ New tag")
        self.assertEqual(self.current()["tasks"][0]["labels"], ["Work", "Review", "Shared", "New tag"])
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)

    def test_project_filter_reset_preserves_global_visibility(self):
        self.lead["labels"] = ["All"]
        self.p["hidden_labels"] = ["ALL", "all", "Other"]
        self.env["CHOOSE"] = "Show All"
        (self.attention / "hidden-tags").write_text("Docs")
        self.plan["labels"] = ["docs"]
        ui = self.start()
        ui.see("2 hidden")
        ui.send("H")
        ui.see("1 hidden")
        self.finish(ui)
        self.assertEqual(self.current()["hidden_labels"], ["Other"])
        self.assertEqual((self.attention / "hidden-tags").read_text(), "Docs")

    def test_slow_merge_lookup_and_recheck(self):
        self.fake("gh", """
import time
query=next(arg for arg in args if arg.startswith("query="))
assert "baseRefOid" in query and "latestReviews" not in query
gate="second" if (home/"first").exists() else "first"
(home/gate).touch()
while not (home/(gate+"-release")).exists():
    time.sleep(.01)
""" + reviews.GH)
        ui = self.start()
        ui.send("PMy")
        ui.see("Checking #3 and lead")
        self.assertFalse(self.current().get("reviews"))
        (self.home / "first-release").touch()
        ui.see("y Send request")
        self.assertFalse((self.home / "second").exists())
        ui.send("y")
        ui.see("Verifying review request for #3")
        self.mode("main")
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        ui.see("Still verifying")
        ui.send("P")
        ui.see("Project PRs")
        self.put("github", dict(self.pr, headRefOid="c" * 40))
        (self.home / "second-release").touch()
        ui.see("PR changed.")
        self.mode("pr")
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def check_pending_menu_quit(self, merge):
        self.env["TEST_MODE"] = "fork_error"
        self.fake("gh", """
import time
while (home/"hold").exists():
    time.sleep(.01)
""" + reviews.GH)
        ui = self.start()
        if merge:
            ui.send("PM")
            ui.see("y Send request")
        hold = self.home / "hold"
        hold.touch()
        ui.send("y" if merge else "Pv")
        ui.see("Verifying review request")
        ui.send("?")
        ui.see("More actions")
        ui.send("q")
        ui.see("Still verifying")
        self.assertFalse(self.current().get("reviews"))
        ui.send("?P")
        ui.see("Project PRs")
        ui.send("q")  # Back must still work while the request is pending.
        self.mode("main")
        hold.unlink()
        ui.see("✓ Started #3")
        self.finish(ui)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            (job,) = self.current()["reviews"].values()
            if job["state"] == "Failed":  # fake supervisor has stopped
                break
            time.sleep(.05)
        self.assertEqual(job["state"], "Failed")
        self.assertEqual(job["merge"], merge)
        self.assertFalse((self.home / "merges").exists())

    def test_menu_quit_during_review_only(self):
        self.check_pending_menu_quit(False)

    def test_menu_quit_during_confirmed_merge(self):
        self.check_pending_menu_quit(True)

    def simulate_lead_move(self):
        self.env["INPUT_MARKER"] = str(self.marker)
        self.fake("rex", """
if args[0]=="ls": reply(dict(sessions=[]))
if args[0]=="do" and "exclude=" in args and (home/"move").exists() and not Path(os.environ["INPUT_MARKER"]).exists():
    panes = read("sessions")[0]["panes"]
    panes[0]["id"] = panes[0]["block_id"] = "block:temporary"
    (home/"move").rename(home/"observed")
    reply(panes)
""" + REX)

    def reconcile_with_key(self, key):
        self.simulate_lead_move()
        self.fake("gh", """
with (home/"lookups").open("a") as log:
    print("lookup", file=log)
""" + reviews.GH)
        ui = self.start()
        log = self.home / "lookups"
        with (self.projects / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            (self.home / "move").touch()
            ui.send("PM")
            ui.see("Checking #3 and lead")
            deadline = time.monotonic() + 3
            while not (log.exists() and (self.home / "observed").exists()):
                self.assertLess(time.monotonic(), deadline)
                time.sleep(.01)
            # Let both lookups return while the moved pane cannot be saved.
            time.sleep(.4)
            ui.send(key)
        return ui, log

    def test_merge_esc_during_registry_reconciliation(self):
        ui, log = self.reconcile_with_key("\x1b")
        ui.see("Cancelled")
        screen = "\n".join(ui.screen.display)
        self.assertNotIn("y Send request", screen)
        self.assertNotIn("squash-merge", screen)
        self.assertEqual(log.read_text().splitlines(), ["lookup"])
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_merge_discards_y_during_registry_reconciliation(self):
        ui, log = self.reconcile_with_key("y")
        ui.see("y Send request")
        self.assertEqual(self.current()["tasks"][0]["main_agent"]["block"], "block:temporary")
        with self.assertRaises(AssertionError):
            ui.see("Verifying review request", timeout=.3)
        self.assertEqual(log.read_text().splitlines(), ["lookup"])
        self.assertFalse(self.current().get("reviews"))
        self.put("github", dict(self.pr, headRefOid="c" * 40))
        ui.send("y")
        ui.see("PR changed.")
        self.assertEqual(log.read_text().splitlines(), ["lookup", "lookup"])
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_repeated_cancel_drains_merge_lookup(self):
        # Only the cancelled lookup observes this thread in a different pane.
        self.simulate_lead_move()
        self.fake("gh", """
import time
with (home/"lookups").open("a") as log:
    print("lookup", file=log)
pr = read("github")
deadline = time.monotonic() + 5
while not (home/"release").exists() and time.monotonic() < deadline:
    time.sleep(.01)
reply(dict(data=dict(repository=dict(pullRequest=pr))))
""")
        ui = self.start()
        (self.home / "move").touch()
        ui.send("PM")
        ui.see("Checking #3 and lead")
        log = self.home / "lookups"
        deadline = time.monotonic() + 3
        observed = self.home / "observed"
        while not (log.exists() and observed.exists()) and time.monotonic() < deadline:
            time.sleep(.01)
        self.assertTrue(log.exists() and observed.exists())
        for cancel in ("n", "\x1b", "n"):
            ui.send(cancel)
            ui.see("Cancelled")
            ui.send("M")
            ui.see("Checking #3 and lead")
        self.put("github", dict(self.pr, headRefOid="c" * 40))
        (self.home / "release").touch()
        ui.see("cccccccccccc → main")
        ui.see("y Send request")
        ui.send("n")
        ui.see("Cancelled")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertEqual(log.read_text().splitlines(), ["lookup", "lookup"])
        self.assertFalse(self.current().get("reviews"))
        self.assertEqual(self.current()["tasks"][0]["main_agent"], self.agent)

    def test_cancel_while_checking_lead(self):
        self.fake("gh", "import time; time.sleep(.5)\n" + reviews.GH)
        ui = self.start()
        ui.send("PM")
        ui.see("Checking #3 and lead")
        ui.send("n")
        ui.see("Cancelled")
        self.mode("pr")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertFalse(self.current().get("reviews"))

    def test_only_confirmed_merge(self):
        ui = self.start()
        ui.send("PM")
        ui.see("y Send request")
        self.mode(None)
        for cancel in ("\x1by", "n"):
            ui.send(cancel)
            ui.see("Cancelled")
            self.assertFalse(self.current().get("reviews"))
            ui.send("M")
            ui.see("y Send request")
        self.put("github", dict(self.pr, baseRefOid="c" * 40))
        ui.send("y")
        ui.see("PR changed.")
        self.assertFalse(self.current().get("reviews"))
        self.assertFalse((self.home / "merges").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_verification_blocked_in_pr_list_and_report(self):
        self.p["reviews"] = dict(review=dict(
            id="review", url=URL, state="Tests incomplete or failed",
            verification_blocker="gwt timed out twice", passed=False, merge=True,
        ))
        ui = self.start()
        ui.send("P")
        ui.see("Verification blocked · Reviewer assessment")
        ui.send("i")
        ui.see("No push requested")
        ui.see("gwt timed out twice")
        ui.send("iq")
        self.mode("main")
        self.finish(ui)

    def test_report_prioritizes_actions_and_findings(self):
        self.p["reviews"] = {
            "review": dict(
                id="review", url=URL, state="Changes requested", summary="Summary here",
                head="a"*40, base="main", base_oid="b"*40,
                blocking="Wrong checkout", suggestions="Improve wording",
                resolved="Verified identity", tests="Tests passed",
                feedback=dict(owner=dict(name="Owner", state="verified received")),
            )
        }
        ui = self.start()
        ui.send("Pi")
        ui.see("Review report")
        ui.see("Owner · verified received")
        ui.see("Wrong checkout")
        ui.see("Non-blocking")
        ui.see("Since last review")
        ui.send("iq")
        self.mode("main")
        self.finish(ui)

    def test_pending_feedback_with_unavailable_daemon(self):
        (self.dir / "daemon.fifo").mkdir()  # Block daemon startup without breaking PR refresh.
        self.p["reviews"] = {
            "pending": dict(
                id="pending", url=URL, state="Changes requested", summary="Saved report",
                feedback=dict(owner=dict(name="Owner", state="pending", reason="existing draft")),
            )
        }
        ui = self.start()
        ui.see("Review daemon unavailable")
        self.assertIn("#3 blocked · Owner · existing draft · 0m00s · Finish draft", ui.rendered_row(1))
        self.plan["name"] = "Updated plan"
        self.put(self.index, dict(p=self.p))
        ui.send("r")
        ui.see("Updated plan")
        ui.send("P")
        ui.see("TITLE / TASK")
        self.assertIn("Owner · existing draft · 0m00s · Finish draft", ui.rendered_row(1))
        ui.send("i")
        ui.see("Review report")
        ui.see("Saved report")
        ui.send("iq")
        self.mode("main")
        self.finish(ui)

    def test_unreceived_findings_survive_newer_review(self):
        self.p["reviews"] = dict(
            prior=dict(id="prior", url=URL, state="Changes requested", owners=["owner"],
                       blocking="Earlier finding", head="e"*40,
                       feedback=dict(owner=dict(name="Owner", state="unknown"))),
            old=dict(id="old", url=URL, state="Changes requested", owners=["owner"],
                     blocking="Broken", head=reviews.HEAD,
                     feedback=dict(owner=dict(name="Owner", state="superseded", since=time.time()-180))),
            newer=dict(id="newer", url=URL, state="Passed", head="d"*40))
        ui = self.start()
        self.assertIn("#3 blocked · Owner · 3m · superseded · Read old", ui.rendered_row(1))
        ui.send("P")
        ui.see("TITLE / TASK")
        self.assertIn("superseded · Read old", ui.rendered_row(1))
        ui.send("i")
        # The Changes action opens the matching head directly and links older findings.
        ui.see("Outstanding feedback · rex-project reviews prior")
        ui.see("Broken")
        ui.send("iv")
        ui.see("Unchanged head")
        self.assertEqual(len(self.current()["reviews"]), 3)
        self.assertFalse((self.home / "merges").exists())
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_background_review_and_report(self):
        self.check_review_and_report("P")

    def test_configured_codex_goes_through_daemon(self):
        self.put(self.projects / "repositories.json", {"example/repo":{"model":"fixture-model"}})
        self.fake("codex", reviews.CODEX.replace("gpt-6.2-sol", "fixture-model"))
        self.check_review_and_report("P")
        (job,) = self.current()["reviews"].values()
        self.assertEqual(job["settings"]["model"], "fixture-model")

    def test_changed_settings_cancel_confirmed_merge(self):
        ui = self.start()
        ui.send("PM")
        ui.see("Codex gpt-6.2-sol · GitHub")
        ui.see("y Send request")
        self.put(self.projects / "repositories.json", {"example/repo":{"workflow":"graphite"}})
        ui.send("y")
        ui.see("settings changed")
        self.assertFalse(self.current().get("reviews"))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_preview_review_and_report(self):
        self.check_review_and_report("\t")

    def check_review_and_report(self, entry):
        self.env["REX_SERVER"] = "fake"
        ui = self.start()
        ui.send(entry + "v")
        ui.see("✓ Started #3")
        self.check_review_focus(ui, entry)
        deadline = time.monotonic() + 17
        while time.monotonic() < deadline:
            (job,) = self.current()["reviews"].values()
            if job["state"] not in ["Queued", "Queued with settings", "Starting", "Reviewing"]:
                break
            time.sleep(0.1)
        self.assertEqual(job["state"], "Passed", job)
        self.assertFalse(job["merge"])
        ui.send("P")
        ui.see("Passed")
        ui.send("i")
        ui.see("Review report")
        ui.see("Review summary")
        ui.send("i")
        ui.see("Project PRs")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertFalse((self.home / "merges").exists())
        # The daemon has a server but no REX_BLOCK. Both transitions must refresh tabs.
        badges = [call for call in self.calls("do") if "badges=session:project" in call]
        self.assertGreaterEqual(len(badges), 2)

    def test_dependency_diamond_and_framed_enter(self):
        self.lead["tab"] = "Rust"
        self.plan.update(name="Types", after=["lead"], ready_after=[])
        self.p["tasks"] = [
            self.lead, self.plan, dict(self.plan, id="ui", name="UI"),
            dict(self.plan, id="last", name="Cleanup", after=["plan", "ui"]),
        ]
        ui = self.start(size=(18, 52))
        ui.send("T")
        ui.see("[Rust] → Types → Cleanup")
        ui.see("[Rust] → UI → Cleanup")
        ui.see("b Blocked by")
        screen = "\n".join(ui.screen.display)
        self.assertNotIn("+0", screen)
        self.assertEqual(screen.count("Blocked · 1"), 2)
        self.assertIn("Blocked · 3", screen)
        self.paste("tasks", "enter")
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)
        self.assertTrue(any("window_id=window:task" in call for call in self.calls("-C")))

    def test_two_way_dependency_typeahead(self):
        self.lead.update(tab="API", ready=True)
        self.plan.update(issue=dict(identifier="UX-42", title="Design"))
        self.owner.update(title="UI")
        self.p["tasks"].append(dict(self.plan, id="db8", name="Docs", issue=None))
        ui = self.start(size=(24, 86))
        ui.see("T Tasks  P PRs")
        ui.see("# Tags")
        ui.send("T")
        self.mode("tasks")
        ui.see("Add a link with b or B")
        ui.send("b")
        self.mode(None)
        ui.see("Find by title or ID")
        ui.send("no-match")
        ui.see("No matching tasks")
        ui.send("\x15dEsIg")
        ui.see("1 match")
        ui.send("\r")
        ui.see("Design → [API]")
        ui.send("B")
        ui.see("Blocks · API")
        ui.send("own")
        ui.see("1 match")
        ui.send("\r")
        ui.see("Design → [API] → UI")
        ui.send("B")
        ui.see("✓ finish")
        ui.send("db8\r")
        ui.see("[API] → Docs")
        ui.send("b")
        ui.see("Blocked by · API")
        ui.send("ux-42\x12")
        ui.see("ready · Plan")
        self.assertEqual(self.current()["tasks"][0]["ready_after"], ["plan"])
        ui.send("B")
        ui.see("Blocks · API")
        ui.send("design\r")
        ui.see("Dependency cycle")
        ui.send("\x1b")
        self.mode("tasks")
        self.assertFalse(self.current()["tasks"][1]["after"])
        ui.send("B")
        ui.see("Blocks · API")
        ui.send("\x1b[B\r")
        ui.see("Removed · API → Docs")
        self.assertEqual(self.current()["tasks"][3]["after"], [])
        ui.send("b")
        ui.see("✓ ready")
        ui.send("\r")
        ui.see("[API] → UI")
        self.assertEqual(self.current()["tasks"][0]["after"], [])
        ui.send("j")
        ui.see("API → [UI]")
        ui.send("\x1b")
        self.mode("main")
        ui.see("Tasks · 2 of 4")
        self.finish(ui)

    def test_link_picker_cancels_and_rechecks_live_edges(self):
        self.p["tasks"].remove(self.owner)
        self.plan["after"] = ["lead"]
        ui = self.start(size=(18, 52))
        ui.send("jTb")
        ui.see("✓ ready")
        ui.send("first\x1b")
        self.mode("tasks")
        self.assertNotIn("ready_after", self.current()["tasks"][1])
        ui.send("b")
        ui.see("✓ ready")
        p = self.current()
        p["tasks"][1]["ready_after"] = []
        self.put(self.index, dict(p=p))
        ui.send("\r")
        ui.see("Task finished or dependencies changed")
        ui.send("\x1b")
        self.mode("tasks")
        ui.send("T")
        self.finish(ui)
        self.assertEqual(self.current()["tasks"][1]["after"], ["lead"])

    def test_dependency_navigation_and_editing(self):
        self.p["tasks"].remove(self.owner)
        self.lead["ready"] = True
        self.plan.update(after=["lead"], ready_after=[])
        ui = self.start(size=(20, 80))
        ui.send("T")
        ui.see("[Task] → Plan")
        ui.see("b Blocked by")
        ui.send("\x1b[C")
        ui.see("BLOCK · direct · finish · First · ready")
        ui.send("\r")
        ui.see("Waiting for First")
        ui.send("!")
        ui.see("Override for Plan only")
        ui.send("n\r")
        ui.see("b Blocked by")
        ui.send("e")
        ui.see("Replace direct prerequisites")
        ui.send("ready:First\r")
        ui.see("met · direct · ready · First")
        ui.send("\x1b")
        ui.see("Tasks · ")
        ui.send("T")
        ui.see("Task → [Plan]")
        ui.send("e")
        ui.see("Replace direct prerequisites")
        ui.send("-\r")
        ui.see("No dependencies")
        ui.send("T")
        self.finish(ui)
        self.assertEqual(self.current()["tasks"][1]["after"], [])

    def test_dependency_editor_repairs_missing_prerequisite(self):
        self.p["tasks"].remove(self.owner)
        self.plan.update(after=["missing"], ready_after=[])
        ui = self.start()
        ui.send("jT")
        ui.see("Missing prerequisite missing")
        ui.send("e")
        ui.see("Replace direct prerequisites")
        ui.send("First\r")
        ui.see("BLOCK · direct · finish · First")
        ui.send("T")
        self.finish(ui)
        self.assertEqual(self.current()["tasks"][1]["after"], ["lead"])

    def test_tree_reservation_from_overview(self):
        self.p["tasks"].remove(self.owner)
        self.env["CHOOSE"] = "Task · First"
        self.p["tasks"].append(dict(self.plan, id="rust", name="Rust", branch="rust-base"))
        self.plan.update(after=["rust"], ready_after=[])
        ui = self.start()
        ui.send("j\r")
        ui.see("Waiting for Rust")
        ui.send("TY")
        ui.see("tree in order")
        ui.see("Reserved · 1 waiting")
        ui.send("T")
        self.finish(ui)
        for task in self.current()["tasks"][1:]:
            self.assertEqual(task["claimed_by"], "lead")
            self.assertEqual(task["tree_root"], "plan")
            self.assertNotIn("finished", task)

    def test_claim_and_release(self):
        self.p["tasks"].remove(self.owner)
        self.env["CHOOSE"] = "Task · First"
        ui = self.start()
        ui.send("jC")
        ui.see("Claimed by First")
        ui.send("C")
        ui.see("Release Plan claimed by First?")
        self.mode(None)
        ui.send("y\r")
        ui.see("Planned")
        self.finish(ui)
        self.assertNotIn("claimed_by", self.current()["tasks"][1])

    def busy_reviews(self, count=10):
        return {
            str(i): dict(
                id=str(i),
                url=URL[:-1] + str(i + 10),
                state="Reviewing",
                worker=os.getpid(),
                expires=time.time() + 600,
            )
            for i in range(count)
        }

    def test_merge_rechecks_capacity_after_prompt(self):
        self.put(self.projects / "review-tests.json", {"example/repo": [["echo", "test"]]})
        ui = self.start()
        ui.send("\tM")
        ui.see("y Send request")
        project = self.current()
        project["reviews"] = self.busy_reviews()
        self.put(self.index, dict(p=project))
        ui.send("y")
        ui.see("No request queued")
        self.assertEqual(len(self.current()["reviews"]), 10)
        self.assertFalse((self.home / "merges").exists())
        self.finish(ui)

    def test_tenth_review_can_be_queued(self):
        self.put(self.projects / "review-tests.json", {"example/repo": [["echo", "test"]]})
        self.p["reviews"] = self.busy_reviews(9)
        ui = self.start()
        ui.send("PM")
        ui.see("y Send request")
        ui.send("y")
        ui.see("✓ Started #3")
        self.assertEqual(len(self.current()["reviews"]), 10)
        self.check_review_focus(ui, "P")
        self.finish(ui)

    def test_full_project_skips_merge_prompt(self):
        self.p["reviews"] = self.busy_reviews()
        ui = self.start()
        ui.send("PM")
        ui.see("No request queued")
        self.assertEqual(len(self.current()["reviews"]), 10)
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_auto_waiting_for_fix_restores_ci_badge_and_keeps_reservation(self):
        self.items[0].update(checksState="FAILED", attention=True, ci="CI failed")
        self.p["reviews"] = self.busy_reviews(1)
        job = self.p["reviews"]["0"]
        job.update(url=URL, head=reviews.HEAD, merge=True, owners=["owner"], auto=dict(
            round=1, limit=6, seen=[reviews.HEAD], step="Running",
            until=time.time()+3600, poll=time.time()+1800, attempts=0))
        ui = self.shortcut(self.owner["window"], (24, 100))
        ui.see("👀 #3")
        thread = str(reviews.uuid4())
        job.update(state="Preflight blocked", failure_reason="CI failed",
                   recipients=dict(owner=thread),
                   feedback=dict(owner=dict(name="Owner", thread=thread, state="verified received")))
        job["auto"]["step"] = "Fix"
        self.put(self.index, dict(p=self.p))
        ui.send("r")
        ui.see("waiting for fix")
        rows = [ui.rendered_row(y) for y in range(ui.screen.lines)]
        self.assertIn("Auto 1/6",rows[1])
        self.assertIn("rex-project review-ready 0 FULL_SHA",rows[2])
        self.assertTrue(any("#3" in row and "CI failed" in row for row in rows), rows)
        self.assertFalse(any("👀" in row for row in rows), rows)
        ui.send("M")
        ui.see("Review already running")
        self.assertEqual(list(self.current()["reviews"]), ["0"])
        self.finish(ui)

    def test_cancel_review_and_parallel_limit(self):
        self.p["reviews"] = self.busy_reviews()
        ui = self.start()
        ui.send("Pv")
        ui.see("10 reviews running")
        self.p["reviews"]["1"].update(url=URL, head=reviews.HEAD)
        self.put(self.index, dict(p=self.p))
        ui.send("r")
        ui.see("Cancel review")
        self.assertTrue(any("👀 #3" in ui.rendered_row(y) for y in range(ui.screen.lines)))
        ui.send("M")
        ui.see("Review already running")
        ui.send("X")
        ui.see("Cancelled 1")
        self.assertEqual(self.current()["reviews"]["1"]["state"], "Cancelled")
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def check_review_focus(self, ui, entry):
        if entry == "\t":
            # The full-width footer divider replaces the launch receipt.
            ui.see("─" * 120)
            self.mode("pr")
            ui.send("\t")
        self.mode("main")

    def test_review_with_attached_chat(self):
        self.open_side_chat()
        self.check_confirmed_merge("P")
        (job,) = self.current()["reviews"].values()
        self.assertEqual(job["agent"], self.agent)
        self.assertFalse(self.calls("send"))

    def test_undelivered_merge_stays_visible_after_pr_leaves_preview(self):
        self.p["reviews"] = {"merged": dict(id="merged", url=URL[:-1] + "1", merge=True,
            state="Merged", commit="c" * 40, feedback={"@lead": dict(state="receipt unavailable")})}
        ui = self.start()
        self.assertIn("#1 · Merged · merged · Check delivery", ui.rendered_row(1))
        self.finish(ui)

    def test_blocked_merge_preview_and_list(self):
        self.p["reviews"] = {"blocked": dict(id="blocked", url=URL, merge=True,
            state="Failed", review_outcome="Approved", merge_outcome="Blocked", failure_reason="Lead unverified")}
        ui = self.start()
        line = "Approved · Merge blocked · Lead unverified"
        ui.see("Follow-up")
        self.assertIn(line, ui.rendered_row(5))
        ui.send("P")
        ui.see("TITLE / TASK")
        self.assertIn("#3 · " + line, ui.rendered_row(1))
        ui.send("q")
        self.mode("main")
        self.finish(ui)

    def test_confirmed_merge_from_preview(self):
        self.check_confirmed_merge("\t")

    def test_confirmed_merge_from_pr_list(self):
        self.check_confirmed_merge("P")

    def test_auto_merge_confirm(self):
        self.env["REX_AUTO_MERGE_ROUNDS"] = "4"
        self.owner["main_agent"] = dict(block="block:writer", thread="812bfafc-a527-46b5-86ca-a59fa40c1454")
        self.check_confirmed_merge("P", automatic=True)
        (job,) = self.current()["reviews"].values()
        self.assertEqual(job["auto"]["limit"], 4)
        self.assertEqual(job["auto"]["step"], "Merged")

    def check_confirmed_merge(self, entry, automatic=False):
        self.put(self.projects / "review-tests.json", {"example/repo": [["echo", "test"]]})
        ui = self.start()
        ui.send(entry + ("A" if automatic else "M"))
        ui.see("aaaaaaaaaaaa → main @ bbbbbbbbbbbb")
        if automatic:
            ui.see("Auto-merge up to 4 rounds")
        ui.see("y Send request")
        self.assertFalse(self.current().get("reviews"))
        self.mode(None)
        ui.send("y")
        ui.see("✓ Started #3")
        self.check_review_focus(ui, entry)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            (job,) = self.current()["reviews"].values()
            if job["state"] not in ["Queued", "Queued with settings", "Starting", "Reviewing", "Merging"]:
                break
            time.sleep(0.05)
        self.assertEqual(job["state"], "Merged", job)
        self.assertTrue(job["merge"])
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")
        self.finish(ui)

    def test_independent_lead_required(self):
        self.owner["lead"] = True
        self.lead["lead"] = False
        ui = self.start()
        ui.send("Pv")
        ui.see("Choose an independent lead")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertFalse(self.current().get("reviews"))

    def test_set_main_agent_requires_verification(self):
        self.lead["main_agent"] = {}
        self.shell("fzf", "head -1")
        ui = self.start()
        ui.send("B")
        ui.see("invalidate pending reviews")
        self.mode(None)
        ui.send("y\r")
        ui.see("Tasks · ")
        self.finish(ui)
        main = self.current()["tasks"][0]["main_agent"]
        self.assertEqual(main["thread"], self.thread)
        self.assertEqual(main["block"], self.pane["id"])
        self.assertTrue(main["revision"])

    def test_pr_spacing_in_overview_and_table(self):
        self.items = [
            dict(self.items[0], number=i, url=URL[:-1] + str(i), title=f"Change {i:02d}")
            for i in range(1, 10)
        ]
        ui = self.start(size=(42, 168))
        ui.see("Project activity")

        def titles():
            return [i for i in range(ui.screen.lines) if "Change " in ui.rendered_row(i)]

        def check_columns(header, rows):
            labels = ui.rendered_row(header)
            title = labels.index("TITLE / TASK")
            checks = labels.index("CHECKS / REVIEW")
            for row in rows:
                top = ui.rendered_row(row)
                bottom = ui.rendered_row(row + 1)
                self.assertEqual(top.index("Change "), title)
                self.assertEqual(bottom.rindex("Owner"), title)
                self.assertEqual(top.index("Checks passed"), checks)
                self.assertEqual(bottom.index("Approved"), checks)

        rows = titles()[:9]
        self.assertEqual(rows, list(range(4, 30, 3)))
        check_columns(3, rows)
        for row in rows[:-1]:
            self.assertFalse(ui.rendered_row(row + 2).split("│")[-2].strip())
        ui.send("P")
        ui.see("CHECKS / REVIEW")
        ui.see("History")
        rows = list(range(3, 29, 3))
        self.assertEqual(titles(), rows)
        check_columns(2, rows)
        for row in rows[:-1]:
            self.assertFalse(ui.rendered_row(row + 2).strip())
        ui.resize(18, 52)
        ui.see("History")
        ui.send("j" * 8)
        ui.see("9/9")
        self.assertIn("▸", ui.rendered_row(titles()[-1]))
        self.assertEqual(titles()[-1] - titles()[-2], 4)
        ui.send("q")
        self.finish(ui)

    def test_short_preview_keeps_details_and_scrolls_to_last_pr(self):
        self.items = [
            dict(self.items[0], number=i, url=URL[:-1] + str(i + 10), title=f"Change {i:02d}")
            for i in range(1, 14)
        ]
        ui = self.start(size=(18, 52))
        ui.see("Open PRs")
        ui.see("11 more")
        ui.see("Selected task")
        ui.send("\t")
        ui.see("1/13")
        ui.send("j" * 12)
        ui.see("13/13")
        ui.send("\t")
        self.finish(ui)

    def test_task_columns_stay_put_when_many_prs_scroll_out(self):
        self.items = [
            dict(self.pr, number=i, url=f"https://github.com/example/{self.home.name}/pull/{i}")
            for i in range(1, 6)
        ]
        self.p["tasks"].extend(
            dict(self.plan, id=f"plan{i}", name=f"Plan {i}") for i in range(12)
        )
        ui = self.start(size=(20, 170))
        ui.see("+2")
        owner = ui.rendered_row(5).split("│")[1]
        self.assertIn("Owner", owner)
        self.assertEqual(owner.count("#"), 3)
        self.assertIn("+2", owner)
        header = ui.rendered_row(3).split("│")[1]
        ui.send("j" * 14)
        ui.see("15 of 15")
        # The PR pane still shows its owner. Check only the scrolled task pane.
        task_row = ui.rendered_row(5).split("│")[1]
        self.assertIn("Plan", task_row)
        self.assertNotIn("Owner", task_row)
        self.assertEqual(ui.rendered_row(3).split("│")[1], header)
        self.finish(ui)

    def test_narrow_and_scroll(self):
        self.lead["tab"] = "A very long custom label " + "z" * 40
        self.lead["main_agent"] = {"ambiguous": True}
        ui = self.start(size=(14, 42))
        ui.send("\x1b[C")
        ui.see("d · A ve")  # Offscreen PRs still reserve their column.
        ui.resize(8, 28)
        ui.send("j")
        ui.see("Resize")
        self.finish(ui)


if __name__ == "__main__":
    unittest.main()
