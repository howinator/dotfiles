import json
from uuid import uuid4
import subprocess
import unittest
from rex_fixture import BIN, Native, REX, ROOT


class Hook(Native):
    def setUp(self):
        super().setUp()
        self.t = dict(id="one", name="Task", lead=False, window="window:task", adopted=True)
        self.p = dict(id="p", name="Demo", sid="session:project", tasks=[self.t], revision=0)
        (self.projects / "p").mkdir()
        self.index = self.projects / "index.json"
        self.save()
        self.thread = str(uuid4())
        self.payload = dict(session_id=self.thread)
        self.fake("rex", """if args[0]=="__internal": reply(args)\n""" + REX)

    def save(self):
        self.put(self.index, {"p": self.p})

    def hook(self, *args, ok=True):
        return self.invoke("hook", *args, text=json.dumps(self.payload), ok=ok)

    def test_merge_block_notice_keeps_diagnostics_in_report(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        self.p["reviews"] = dict(blocked=dict(id="blocked", state="Failed", merge=True,
            review_outcome="Approved", failure_reason="Lead unverified", error="primary thread changed"))
        self.save()
        text = self.hook("--joined")
        self.assertIn("Approved · Merge blocked · Lead unverified", text)
        self.assertNotIn("primary thread changed", text)
        self.assertNotIn("Lead unverified", self.hook("--joined"))

    def test_lead_sees_conflict_and_pending_rebase(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        self.p["reviews"] = dict(failed=dict(
            id="failed", state="Failed", merge=True, approve=True, passed=True,
            merge_block="Merge blocked by conflicts with main · Rebase needed",
            owner_names="feature", files=["src/example.rs"], conflict=True))
        self.p["rebases"] = dict(pending=dict(
            id="rb-demo", name="feature", owners=["feature"], state="Blocked",
            url="https://github.com/example/repo/pull/2", note="owner unavailable"))
        self.save()
        text = self.hook("--joined")
        self.assertIn("Review passed · Merge blocked by conflicts with main · Rebase needed",text)
        self.assertIn("feature src/example.rs",text)
        self.assertIn("#2 feature · Blocked · owner unavailable",text)
        self.assertNotIn("Review passed",self.hook("--joined"))

    def test_reports_only_consumed_once_by_the_lead(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        self.p["reviews"] = dict(
            one=dict(
                id="one",
                url="https://github.com/example/repo/pull/3",
                state="Passed",
                head="a" * 40,
                summary="Review summary",
                findings="None",
                tests="Two passed",
            ),
            two=dict(id="two", state="Reviewing"),
            blocked=dict(id="blocked", state="Failed", error="GitHub merge state: BLOCKED",
                         summary="Passed code review", verification="tests passed"),
            failed=dict(id="failed", state="Supervisor tests failed", tests="Reviewer passed",
                        verification="exit 1 · Cargo unavailable in supervisor environment"),
        )
        self.save()
        self.assertNotIn("Review summary", self.hook("--session-start"))
        self.payload["session_id"] = str(uuid4())
        self.assertNotIn("Review summary", self.hook("--joined"))
        self.payload["session_id"] = self.thread
        text = self.hook("--joined")
        self.assertIn("Review summary", text)
        self.assertIn("GitHub merge state: BLOCKED", text)
        self.assertIn("Cargo unavailable", text)
        self.assertNotIn("Reviewer passed", text)
        self.assertIn("rex-project reviews one", text)
        self.assertNotIn("reviews two", text)
        self.assertNotIn("Review summary", self.hook("--joined"))

    def test_daemon_merge_never_injected_even_with_other_reports(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        merged = dict(state="Merged", merge=True, commit="a" * 40)
        self.p["reviews"] = {
            "old": dict(merged, id="old", feedback="legacy"),
            "new": dict(merged, id="new", feedback={"@lead": dict(state="pending")}),
            "dup": dict(merged, id="dup", feedback={"@lead": dict(state="duplicate")}),
            "done": dict(merged, id="done", feedback={"@lead": dict(state="verified received")}),
        }
        self.save()
        text = self.hook("--joined")
        self.assertIn("rex-project reviews old", text)
        self.assertEqual(text.count("Rex review"), 1)
        self.assertNotIn("Rex review", self.hook("--joined"))

    def test_shared_guide_preserves_identity_and_unknown_text(self):
        guide = (ROOT / "rex-tools/src/session-guide.txt").read_text()
        self.fake("rex", 'if args[0]=="__internal": print(read("native")); sys.exit(0)\n' + REX)
        self.put("native", "REX_BLOCK=demo\n" + guide + "New warning")
        start = self.hook("--session-start")
        self.assertIn("REX_BLOCK=demo", start)
        self.assertIn("New warning", start)
        self.assertLess(len(start), len(guide))

    def test_current_rex_skill_and_real_warnings(self):
        self.put(self.index, {})
        self.fake(
            "rex",
            """
if args[0]=="__internal":
    print(*args)
    print()
    print("The Rex setup for this agent is out of date. Suggest running `rex skill setup`")
    print("to update it.")
    sys.exit(0)
if args[0]=="skill": reply(read("status"))
"""
            + REX,
        )
        skill = dict(kind="skill", state="current")
        status = dict(harnesses=[dict(id="codex", session_naming=True, items=[skill])])
        self.put("status", status)
        self.assertEqual(
            self.hook("--session-start"),
            "__internal session-start --agent codex --feature-session-naming=false\n",
        )
        skill["state"] = "outdated"
        self.put("status", status)
        self.assertIn("rex skill setup", self.hook("--session-start"))
        skill["state"] = "current"
        self.put("status", status)
        self.pane["codex"] = False
        self.put("sessions", self.sessions)
        self.assertIn("rex skill setup", self.hook("--session-start"))

    def test_role_notification_requires_current_address(self):
        self.writer()
        self.t.update(
            lead=True,
            role_change="role-1",
            main_agent=dict(block=self.pane["id"], thread=self.thread, revision="saved"),
        )
        self.save()

        def notify(change, thread):
            self.invoke("notify", "p", "one", change, self.pane["id"], "7", thread)
            return self.read(self.index)["p"]["tasks"][0].get("role_notice")

        self.assertIsNone(notify("old", self.thread))
        self.assertEqual(notify("role-1", str(uuid4())), "deferred")
        self.assertFalse(self.calls("send"))
        self.assertEqual(notify("role-1", self.thread), "received")
        self.assertEqual(len(self.calls("send-key")), 1)
        self.assertIn("project lead", (self.home / "draft").read_text())

    def test_coordination_snapshot_is_bounded_and_lead_only(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread))
        self.p["tasks"].extend(dict(id=f"t{i}", name=f"open-{i}", window=f"window:{i}",
                                    status="Verbose history" * 300) for i in range(12))
        self.p["tasks"].extend([
            dict(id="claimed", name="frontend", claimed_by="t0"),
            dict(id="blocked", name="client", after=["t1"]),
            dict(id="done", name="old-task", finished="finished"),
        ])
        self.save()
        self.assertNotIn("open-0", self.hook("--session-start"))
        self.t.update(lead=True, role_change="new-lead")
        self.save()
        notice = self.hook("--joined")
        self.assertIn("frontend · Claimed by open-0", notice)
        self.assertIn("client · Wait for open-1", notice)
        self.assertIn("open-2 · open", notice)
        self.assertIn("4 more · rex-project status --active", notice)
        self.assertNotIn("Verbose history", notice)
        self.assertNotIn("old-task", notice)
        self.assertIn("Coordination", self.hook("--session-start"))
        self.assertEqual(self.hook("--joined"), "")

    def test_changes_requested_prefers_current_blockers(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        self.p["reviews"] = dict(
            new=dict(id="new", state="Changes requested", blocking="Fix parser", findings="Old issue"),
            old=dict(id="old", state="Changes requested", findings="Legacy blocker"),
        )
        self.save()
        notice = self.hook("--joined")
        self.assertIn("Fix parser", notice)
        self.assertIn("Legacy blocker", notice)
        self.assertNotIn("Old issue", notice)

    def test_blocked_reviews_keep_stage_and_one_diagnostic(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        jobs = self.p["reviews"] = {str(i): dict(id=str(i), state="Passed") for i in range(4)}
        jobs["a"] = dict(id="a", state="Tests incomplete or failed",
                         verification_blocker="gwt timed out twice", tests="long test log")
        jobs["b"] = dict(id="b", state="Preflight blocked", error="GitHub draft")
        jobs["c"] = dict(id="c", state="Merge blocked", review_outcome="Approved", failure_reason="CI pending", error="GitHub checks pending")
        self.save()
        notice = self.hook("--joined")
        for label, reason in [("Verification blocked", "gwt timed out twice"),
                              ("Review skipped", "GitHub draft"),
                              ("Approved · Merge blocked", "CI pending")]:
            self.assertLess(notice.index(label), notice.index("Passed"))
            self.assertEqual(notice.count(reason), 1)
        self.assertNotIn("long test log", notice)

    def test_failure_precedes_success_and_keeps_failing_check(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        jobs = self.p["reviews"] = {str(i): dict(id=str(i), state="Passed") for i in range(4)}
        jobs["z"] = dict(id="z", state="Supervisor tests failed",
                         verification="green (exit 0)\n" * 40 + "cargo test " + "界"*400 + " (exit 1) · missing pyte")
        jobs["x"] = dict(id="x", state="Failed", error="Rebase needed", verification="green")
        self.save()
        notice = self.hook("--joined")
        self.assertLess(notice.index("Rebase needed"), notice.index("Passed"))
        self.assertLess(notice.index("cargo test"), notice.index("Passed"))
        self.assertIn("(exit 1) · missing pyte", notice)
        self.assertNotIn("green", notice)
        self.assertEqual(self.hook("--joined").count("Passed"), 2)

    def test_guard(self):
        self.payload["tool_input"] = dict(command=" ".join(["rex", "session", "rename", "name"]))
        self.hook("--guard-rename")
        self.t["main_agent"] = dict(block=self.here["block_id"], thread=self.thread)
        self.save()
        self.hook("--guard-rename")
        self.payload["session_id"] = str(uuid4())
        r = subprocess.run(
            [BIN, "hook", "--guard-rename"],
            input=json.dumps(self.payload),
            env=self.env,
            cwd=self.home,
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode, 2)
        self.assertIn("Cannot rename", r.stderr)
        self.payload["tool_input"]["command"] = "rex window rename test"
        self.hook("--guard-rename")
        self.assertFalse(self.calls("session"))

    def test_start_reservation_and_notices(self):
        self.t["main_agent"] = dict(block=self.here["block_id"], starting=True)
        self.save()
        out = self.hook("--session-start")
        self.assertIn("--feature-session-naming=false", out)
        self.assertIn("You are not project lead", out)
        self.assertEqual(self.read(self.index)["p"]["tasks"][0]["main_agent"]["thread"], self.thread)
        self.assertEqual("", self.hook("--joined"))
        self.assertEqual("", self.hook("--joined"))
        self.payload["session_id"] = str(uuid4())
        self.assertIn("Secondary pane", self.hook("--joined"))
        self.assertEqual("", self.hook("--joined"))
        self.assertIn("Secondary pane", self.hook("--session-start"))

    def test_existing_implementer_gets_guidance_once(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread))
        self.save()
        (self.projects/"p/one.notified").write_text(self.t["window"])
        self.assertIn("Before coding, state the rule", self.hook("--joined"))
        self.assertEqual("", self.hook("--joined"))
        self.assertIn("Test neighboring cases", self.hook("--session-start"))

    def test_existing_session_joins_then_changes_role(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread))
        self.save()
        self.assertIn("This session is shared", self.hook("--joined"))
        self.assertEqual("", self.hook("--joined"))
        self.t.update(lead=True, role_change="lead")
        self.save()
        self.assertIn("explicit approval", self.hook("--joined"))
        self.assertEqual("", self.hook("--joined"))
        self.assertIn("project lead", self.hook("--session-start"))
        self.assertEqual("", self.hook("--joined"))

    def test_review_batches_leave_omitted_jobs_pending(self):
        self.t.update(main_agent=dict(block=self.here["block_id"], thread=self.thread), lead=True)
        self.p["reviews"] = {str(i): dict(id=str(i), state="Passed", summary="x"*1200)
                             for i in range(7)}
        self.save()
        first = self.hook("--joined")
        self.assertIn("More reviews pending", first)
        self.assertLess(len(first), 1200)
        jobs = self.read(self.index)["p"]["reviews"]
        self.assertEqual(sum(bool(job.get("reported")) for job in jobs.values()), 4)
        for key, job in jobs.items():
            self.assertEqual(f"rex-project reviews {key} " in first, bool(job.get("reported")))
        second = self.hook("--joined")
        self.assertEqual(second.count("rex-project reviews "), 3)
        self.assertEqual("", self.hook("--joined"))

    def test_secondary_and_non_rex(self):
        self.put(self.index, {})
        self.assertIn("--feature-session-naming=false", self.hook("--session-start"))
        self.env.pop("REX_BLOCK")
        self.assertNotIn("--feature-session-naming=false", self.hook("--session-start"))
        self.assertEqual(self.hook("--joined"), "")

    def test_detached_and_claims(self):
        self.t["main_agent"] = dict(block=self.here["block_id"], thread=self.thread)
        self.p["claim_change"] = dict(id="later", message="claim update")
        self.save()
        notice = self.hook("--joined")
        self.assertIn("claim update", notice)
        self.assertIn("rex-project claims --mine", notice)
        self.assertIn("rex-project status --compact", notice)
        self.assertEqual(self.hook("--joined"), "")
        self.t.update(detached="session:away", detached_window=self.t.pop("window"))
        self.save()
        self.here["session_id"] = "session:away"
        self.put("identity", self.here)
        self.assertIn("You left Rex project Demo", self.hook("--joined"))
        self.assertEqual(self.hook("--joined"), "")


if __name__ == "__main__":
    unittest.main()
