"""Black-box PR cache, hook and picker tests with a local gh double."""

import json
import shutil
import subprocess
import tempfile
import unittest
from rex_fixture import BIN, Native, REX, ROOT, Terminal

URL = "https://github.com/example/repo/pull/"

GH = r"""
import re
mode = os.getenv("GH_MODE", "")
if args[0]=="pr" and args[-1]=="--web":
    (home/"opened").write_text(args[2])
    sys.exit(0)
assert args[0]=="api" and args[-2:]==["--input","-"]
query=json.load(sys.stdin)["query"]
with (home/"queries").open("a") as f:
    print(json.dumps(query),file=f)
if mode=="delayed":
    import time
    (home/"inflight").touch()
    deadline=time.monotonic()+8
    while not (home/"finish").exists() and time.monotonic()<deadline: time.sleep(.03)
if mode=="error": sys.exit(1)
data={"rateLimit":{"remaining": 12 if mode=="low" else 999}}
errors=[]
for alias,body in re.findall(r'(r\d+):repository\((.*?)(?=r\d+:repository\(|$)',query,re.S):
    def basic(n):
        return dict(number=n, state="OPEN", title=f"Review {n}", isDraft=False,
                    baseRefName="main", baseRefOid="d"*40,
                    createdAt=f"2025-10-{n:02d}", url="https://github.com/example/repo/pull/"+str(n))
    if "pullRequests(" in body:
        result=dict(nodes=[basic(1),basic(2)])
        if mode not in ("branch_headless", "branch_draft"):
            for row in result["nodes"]:
                row["headRefOid"] = ("b" if mode=="draft_b" or (mode in ("new","new_failed") and row["number"]==1) else "a")*40
        if mode=="branch_draft":
            result["nodes"][0]["isDraft"]=True
        if mode=="branch_updated":
            result["nodes"][0]["headRefOid"]="b"*40
        if mode in ("partial_omit","partial_no_head","omit"):
            # Omission means neither alias supplied an explicit draft flag.
            result["nodes"][0].pop("isDraft")
        if mode=="live_closed":
            result=dict(nodes=[dict(basic(1), state="CLOSED")])
        if mode=="branch_closed":
            result=dict(nodes=[dict(basic(1),state="CLOSED"),dict(basic(2),state="MERGED")])
        if mode.startswith("sequence-"):
            result=dict(nodes=[dict(basic(9),state=mode.split("-")[1])])
        if mode in ("both_partial", "discovery_partial_then_closed"):
            errors.append(dict(path=[alias,"result","nodes",0,"state"]))
        if mode=="partial_discovery":
            for node in result["nodes"]:
                node["state"]="CLOSED"
            errors.append(dict(path=[alias,"result","nodes",1,"title"]))
    else:
        n=int(re.search(r"number:(\d+)",body)[1])
        result=basic(n)
        result.update(headRefOid="a"*40,headRefName="sample",isCrossRepository=False,mergeable="MERGEABLE",mergeStateStatus="CLEAN",latestReviews=dict(nodes=[]),
                      reviewRequests=dict(totalCount=0),commits=dict(nodes=[dict(commit=dict(statusCheckRollup=None))]))
        if mode=="split_tips":
            result.update(url=f"https://github.com/howinator/dotfiles/pull/{n}",
                mergeable="CONFLICTING", mergeStateStatus="DIRTY", baseRefName="main",
                baseRefOid="a"*40, baseRef=dict(target=dict(oid="b"*40)),
                headRefOid="c"*40, headRef=dict(target=dict(oid="c"*40 if n==1 else "d"*40)))
        if mode in ("calculating","retry_failure") and n==1:
            if not (home/"retry").exists():
                result.update(mergeable="UNKNOWN",mergeStateStatus="UNKNOWN")
                (home/"retry").touch()
            elif mode=="retry_failure":
                sys.exit(1)
        if mode in ("review", "partial_review") and n==1:
            result.update(reviewDecision="REVIEW_REQUIRED", reviewRequests=dict(totalCount=1),
                          commits=dict(nodes=[dict(commit=dict(statusCheckRollup=dict(
                              contexts=dict(totalCount=1,nodes=[dict(status="IN_PROGRESS")]))))]))
        if n==1 and mode in ("behind","partial_behind","partial_no_base","partial_no_base_review",
                             "partial_no_base_new","partial_no_base_failed","no_base"):
            if mode.endswith("behind"):
                result["mergeStateStatus"]="BEHIND"
            else:
                result.pop("mergeStateStatus")
            if mode=="partial_no_base_review":
                result.update(reviewDecision="REVIEW_REQUIRED")
            if mode=="partial_no_base_new":
                result.update(headRefOid="b"*40)
            result.update(commits=dict(nodes=[dict(commit=dict(statusCheckRollup=dict(
                contexts=dict(totalCount=1,nodes=[dict(status="IN_PROGRESS")]))))]))
        if mode=="partial_request" and n==1:
            result.update(reviewRequests=dict(totalCount=1))
            result.pop("latestReviews")
        if mode=="partial_headless" and n==1:
            result.pop("headRefOid")
        if mode in ("partial_new","new","partial_new_failed","new_failed") and n==1:
            result["headRefOid"]="b"*40
        if mode.startswith("partial") and n==1:
            errors.append(dict(path=[alias,"result","title" if mode=="partial_review" else "commits"]))
        if mode in ("draft","draft_b","partial_draft_review"):
            result["isDraft"]=True
        if mode=="draft_b":
            result["headRefOid"]="b"*40
        if mode in ("partial_omit","partial_no_head","partial_draft_review","omit"):
            result["reviewDecision"]="REVIEW_REQUIRED"
            if mode!="partial_draft_review": result.pop("isDraft")
            if mode=="partial_no_head": result.pop("headRefOid")
        if mode=="closed": result.update(state="CLOSED")
        if mode=="conflict": result.update(mergeable="CONFLICTING",mergeStateStatus="DIRTY")
        if mode in ("failed","partial_new_failed","new_failed") or (mode=="partial_no_base_failed" and n==1):
            result.update(commits=dict(nodes=[dict(commit=dict(statusCheckRollup=dict(
                contexts=dict(totalCount=1,nodes=[dict(conclusion="FAILURE")]))))]))
        if (mode=="mixed" or "_during_" in mode) and n==2:
            data[alias]=dict(result=None)
            errors.append(dict(path=[alias,"result"]))
            continue
        if mode=="both_partial" and n==1:
            errors.append(dict(path=[alias,"result","commits"]))
        if mode=="merged": result.update(state="MERGED")
        if mode in ("closed", "mixed", "discovery_partial_then_closed") or (mode=="partial_closed" and n==1):
            result.update(state="CLOSED")
        if "_during_" in mode and n==1:
            state, change = mode.split("_during_")
            result.update(state=state.upper())
            path=home/".local/state/rex-projects/index.json"
            data=json.loads(path.read_text())
            jobs=data["p"]["reviews"]
            first=jobs["first"]
            if change=="finish":
                first.update(state="Changes requested", feedback=dict(one=dict(state="pending")))
                if "auto" in first:
                    first["auto"]["step"]="Fix"
            elif change=="ack":
                first["feedback"]["one"]["decision"]="acknowledged"
            else:
                first["feedback"]["one"].update(state=change, delivery_id="original")
            jobs["new"]=dict(jobs["first"],id="new")
            path.write_text(json.dumps(data))
            if state=="partial":
                result.update(state="CLOSED")
                errors.append(dict(path=[alias,"result","commits"]))
            if state=="failed":
                result=None
                errors.append(dict(path=[alias,"result"]))
        if mode.startswith("sequence-") and n==9:
            later=mode.split("-")[2]
            if later=="missing":
                result=None
                errors.append(dict(path=[alias,"result"]))
            elif later=="partial":
                errors.append(dict(path=[alias,"result","commits"]))
            else:
                result["state"]=later
        if mode in ("alert", "partial_changes"):
            result.update(reviewDecision="CHANGES_REQUESTED")
    if mode.startswith("live_"):
        for row in result.get("nodes", [result]):
            row.update(headRefOid="a"*40, headRef=dict(target=dict(oid="a"*40)),
                       baseRefOid="b"*40, baseRef=dict(target=dict(oid="b"*40)), baseRefName="main")
            if mode=="live_conflict" or (mode=="live_tied" and "nodes" in result): row["headRef"]["target"]["oid"]="c"*40
            if mode=="live_missing": row.pop("baseRef")
            if mode=="live_partial": errors.append(dict(path=[alias,"result","commits"]))
    data[alias]=dict(result=result)
reply(dict(data=data,errors=errors))
"""


class Settings(Native):
    def setUp(self):
        super().setUp()
        self.path = self.home / ".config/rex-local/settings.json"
        self.font = self.home / "Library/Fonts/RexStack.ttf"
        self.font.parent.mkdir(parents=True)
        self.font.write_bytes(b"pair119 separator3")
        self.attention.mkdir(exist_ok=True)
        self.marker = self.attention / "stacked-numbers"

    def inspect(self, *args):
        return json.loads(self.invoke("settings", *args))

    def labels(self, expected):
        self.assertEqual(self.inspect()["effective_stacked_numbers"], expected)
        self.assertEqual(self.invoke("_stacked"), "enabled" if expected else "")

    def test_plain_default_and_opt_in(self):
        self.labels(False)
        self.assertFalse(self.path.exists())
        self.marker.write_text("yes")
        self.labels(False)
        self.marker.write_text("enabled\n")
        self.labels(True)
        self.inspect("--init")
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)
        self.marker.write_text("disabled")
        self.labels(True)
        self.font.write_bytes(b"pair119")
        self.labels(False)
        self.font.unlink()
        self.labels(False)
        self.assertTrue(self.inspect()["stacked_numbers"])

    def test_disabled_and_repo_migration(self):
        self.marker.write_text("disabled\n")
        repo = {"provider": "claude", "workflow": "graphite", "trunk": "develop"}
        legacy = self.projects / "repositories.json"
        self.put(legacy, {"example/repo": repo})
        self.inspect("--init")
        self.assertIs(self.read(self.path)["stacked_numbers"], False)
        self.marker.write_text("enabled")
        self.put(legacy, {})
        self.inspect("--init")
        self.labels(False)
        selected = self.inspect("Example/Repo")
        self.assertEqual(selected["model"], "opus")
        for key, value in repo.items():
            self.assertEqual(selected[key], value)
        default = self.inspect("example/other")
        self.assertFalse(default["override"])
        self.assertEqual(default["model"], "gpt-6.2-sol")
        self.assertEqual(default["workflow"], "github")
        self.assertEqual(default["trunk"], "main")

    def test_current_file_replaces_legacy_as_a_unit(self):
        self.marker.write_text("enabled")
        self.put(self.projects / "repositories.json", {"example/app": {"provider": "claude"}})
        self.inspect("--init")
        self.put(self.path, {})
        self.labels(False)
        self.assertEqual(self.inspect("example/app")["provider"], "codex")
        self.put(self.path, {"stacked_numbers": True,
                             "repositories": {"example/app": {"model": "local-model"}}})
        self.labels(True)
        self.assertEqual(self.inspect("example/app")["model"], "local-model")

    def test_linked_config_ancestor_cannot_supply_or_receive_settings(self):
        checkout = self.home / "checkout"
        (checkout / "rex-local").mkdir(parents=True)
        (self.home / ".config").symlink_to(checkout)
        self.invoke("settings", "--init", ok=False)
        self.assertFalse(self.path.exists())
        self.put(self.path, {"repositories": {"example/app": {"provider": "claude"}}})
        self.invoke("settings", "example/app", ok=False)

    def test_linked_state_ancestor_cannot_supply_repository_settings(self):
        self.put(self.projects / "repositories.json", {"example/app": {"provider": "claude"}})
        moved = self.state.rename(self.home / "checkout")
        self.state.symlink_to(moved)
        self.invoke("settings", "example/app", ok=False)
        self.invoke("settings", "--init", ok=False)
        self.assertFalse(self.path.exists())

    def test_linked_display_marker_does_not_block_repository_upgrade(self):
        self.put(self.projects / "repositories.json", {"example/app": {"trunk": "develop"}})
        target = self.home / "label-choice"
        self.marker.symlink_to(target)
        self.labels(False)
        self.assertEqual(self.inspect("example/app")["trunk"], "develop")
        target.mkdir()
        self.labels(False)
        target.rmdir()
        target.write_text("disabled")
        self.labels(False)
        target.write_text("enabled\n")
        self.labels(True)
        self.inspect("--init")
        target.unlink()
        self.labels(True)
        self.assertEqual(self.inspect("example/app")["trunk"], "develop")

    def test_external_marker_cannot_opt_in_on_migration(self):
        with tempfile.NamedTemporaryFile() as external:
            external.write(b"enabled")
            external.flush()
            self.marker.symlink_to(external.name)
            self.labels(False)
            self.inspect("--init")
            self.assertIs(self.read(self.path)["stacked_numbers"], False)

    def test_linked_directory_cannot_receive_migration(self):
        self.path.parent.parent.mkdir(exist_ok=True)
        self.path.parent.symlink_to(self.home)
        self.invoke("settings", "--init", ok=False)
        self.assertFalse(self.path.exists())

    def test_invalid_never_falls_through_or_gets_overwritten(self):
        self.marker.write_text("enabled")
        self.path.parent.mkdir(parents=True)
        for invalid in ([True, {}], {"stacked_numbers": "false"}, {"unknown": True},
                        {"repositories": {"Example/App": {}}},
                        {"repositories": {"example/app": {"stacked_numbers": True}}},
                        {"repositories": {"example/app": {"model": "--flag"}}},
                        {"repositories": {"example/app": {"workflow": "custom"}}}):
            self.put(self.path, invalid)
            self.invoke("settings", "--init", ok=False)
            self.invoke("_stacked", ok=False)
            self.assertEqual(self.read(self.path), invalid)
        self.path.unlink()
        self.put("settings.json", {"stacked_numbers": True})
        self.path.symlink_to(self.home / "settings.json")
        self.invoke("settings", ok=False)
        self.invoke("_stacked", ok=False)


class Pulls(Native):
    def setUp(self):
        super().setUp()
        self.fake("gh", GH)
        self.shell(
            "git",
            """case "$1" in
          branch) echo "${TEST_BRANCH:-sample}";;
          remote) echo git@github.com:Example/Repo.git;;
          rev-parse) echo "$HOME/repo/.git";;
          *) exit 1;;
        esac""",
        )
        self.pane["cwd"] = str(self.home)
        self.put("sessions", self.sessions)
        self.sid = self.here["session_id"]
        self.key = "task:one"
        self.dir = self.attention / self.key
        self.cache = self.home / ".cache/rex-attention/graphql"
        self.task = dict(id="one", name="task", root=str(self.home), window=self.here["window_id"])
        self.project = dict(
            id="p", sid=self.sid, name="Demo", tasks=[self.task], overview="window:board"
        )

    def register(self):
        self.put(self.projects / "index.json", dict(p=self.project))

    def att(self, *args, **options):
        return self.invoke("attention", *args, **options)

    def rows(self, mode="", force=False):
        self.env["GH_MODE"] = mode
        return self.att("--rows", *(["--refresh"] if force else []))

    def snapshot(self):
        return self.read(self.dir / "snapshot.json")

    def queries(self):
        path = self.home / "queries"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def waiting_grants(self):
        jobs = {key: dict(id=key, url=URL+key, head="a"*40, owners=["one"], state="Changes requested",
                          feedback=dict(one=dict(state="pending", decision="acknowledged")),
                          auto=dict(step="Fix", round=1, limit=6, seen=["a"*40],
                                    until=2000000000, poll=2000000000, attempts=0))
                for key in ("1", "2")}
        self.project["reviews"] = jobs
        self.register()

        def steps():
            saved = self.read(self.projects / "index.json")["p"]["reviews"]
            return [saved[k]["auto"]["step"] for k in jobs]

        return steps

    def test_feedback_same_batch_closure(self):
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir/"track.url").write_text(URL+"1")
        steps = self.waiting_grants()
        receipt = dict(state="unknown", delivery_id="original")
        self.project["reviews"]["1"]["feedback"]["one"] = receipt
        self.register()
        self.rows("live_closed", force=True)
        self.assertIn("pullRequest(number:1)", self.queries()[0])
        self.assertIn("pullRequests(", self.queries()[0])
        self.assertEqual(self.snapshot()["prs"][0]["state"], "CLOSED")
        self.assertEqual(steps()[0], dict(Stopped="PR closed"))
        def job():
            return self.read(self.projects/"index.json")["p"]["reviews"]["1"]
        self.assertEqual(job().get("feedback_closed"), "CLOSED")
        self.rows(force=True)
        self.assertNotIn("feedback_closed", job())
        self.assertEqual(job()["feedback"]["one"], receipt)
        self.assertEqual(steps()[0], dict(Stopped="PR closed"))

    def test_feedback_sequence_across_batches(self):
        self.dir.mkdir(parents=True, exist_ok=True)
        for n in range(1, 10):
            (self.dir/f"{n}.url").write_text(URL+str(n))
        receipt = dict(state="unknown", delivery_id="original")
        for earlier, later, terminal in [
            ("CLOSED", "OPEN", None), ("OPEN", "CLOSED", "CLOSED"),
            ("CLOSED", "MERGED", "MERGED"), ("CLOSED", "partial", "CLOSED"),
            ("CLOSED", "missing", "CLOSED"), ("MERGED", "OPEN", "MERGED"),
        ]:
            with self.subTest(earlier=earlier, later=later):
                self.project["reviews"] = dict(first=dict(
                    id="first", url=URL+"9", head="a"*40, state="Changes requested",
                    owners=["one"], feedback=dict(one=receipt),
                    auto=dict(step="Fix", round=1, limit=6, seen=["a"*40],
                              until=2000000000, poll=2000000000, attempts=0)))
                self.register()
                (self.dir/"snapshot.json").unlink(missing_ok=True)
                start = len(self.queries())
                self.rows(f"sequence-{earlier}-{later}", force=True)
                batches = self.queries()[start:]
                self.assertIn("pullRequests(", batches[0])
                self.assertIn("pullRequest(number:9)", batches[1])
                job = self.read(self.projects/"index.json")["p"]["reviews"]["first"]
                self.assertEqual(job["auto"]["step"], "MergedExternally" if earlier=="MERGED"
                                 else dict(Stopped="PR closed"))
                self.assertEqual(job.get("feedback_closed"), terminal)
                self.assertEqual(job["feedback"]["one"], receipt)
                if later in ("OPEN","CLOSED","MERGED"):
                    row = next(pr for pr in self.snapshot()["prs"] if pr["number"]==9)
                    self.assertEqual(row["state"], later)
                report = self.invoke("project", "reviews", "first")
                self.assertEqual("Feedback blocked" in report, terminal is None)

    def test_complete_detail_after_partial_discovery(self):
        steps = self.waiting_grants()
        self.rows("discovery_partial_then_closed", force=True)
        self.assertEqual(steps(), [dict(Stopped="PR closed")]*2)

    def test_feedback_closure_partial_discovery(self):
        steps = self.waiting_grants()
        self.rows("partial_discovery", force=True)
        self.assertEqual(steps(), [dict(Stopped="PR closed"), "Fix"])

    def test_feedback_closure_mixed_results(self):
        steps = self.waiting_grants()
        self.rows("partial_closed", force=True)
        self.assertEqual(steps(), ["Fix", "Fix"])
        # A retained CLOSED value must not stop a grant created after reopening.
        prior = self.snapshot()
        two, one = prior["prs"]
        self.assertTrue(one["incomplete"])
        two["state"] = "CLOSED"
        self.put(self.dir / "snapshot.json", prior)
        self.rows("mixed", force=True)
        snapshot = self.snapshot()
        self.assertTrue(snapshot["stale"])
        self.assertEqual([pr["state"] for pr in snapshot["prs"]], ["CLOSED", "CLOSED"])
        self.assertNotIn("incomplete", snapshot["prs"][1])
        self.assertEqual(steps(), [dict(Stopped="PR closed"), "Fix"])
        self.rows(force=True)
        self.assertEqual(steps(), [dict(Stopped="PR closed"), "Fix"])

    def test_feedback_closure_during_ack(self):
        job = dict(id="first", url=URL+"1", head="a"*40, owners=["one"], state="Changes requested",
                   feedback=dict(one=dict(state="pending")),
                   auto=dict(step="Fix", round=1, limit=6, seen=["a"*40],
                             until=2000000000, poll=2000000000, attempts=0))
        self.project["reviews"] = dict(first=job)
        self.register()
        self.rows("closed_during_ack", force=True)
        jobs = self.read(self.projects / "index.json")["p"]["reviews"]
        self.assertEqual(jobs["first"]["feedback"]["one"]["decision"], "acknowledged")
        self.assertEqual(jobs["new"]["auto"]["step"], "Fix")
        self.assertEqual(jobs["first"]["auto"]["step"], dict(Stopped="PR closed"))

    def test_feedback_closure_during_finish(self):
        for auto in (False, True):
            for result in ("partial", "failed", "closed", "merged"):
                with self.subTest(auto=auto, result=result):
                    job = dict(id="first", url=URL+"1", head="a"*40, merge=auto,
                               state="Reviewing", owners=["one"])
                    if auto:
                        job["auto"] = dict(step="Running", round=1, limit=6, seen=[job["head"]],
                                           until=2000000000, poll=0, attempts=0)
                    self.project["reviews"] = dict(first=job)
                    self.register()
                    self.rows(result+"_during_finish", force=True)
                    saved = self.read(self.projects / "index.json")["p"]["reviews"]
                    first, new = saved["first"], saved["new"]
                    self.assertEqual(new["feedback"]["one"]["state"], "pending")
                    self.assertNotIn("feedback_closed", new)
                    terminal = result in ("closed", "merged")
                    self.assertEqual(first.get("feedback_closed"), result.upper() if terminal else None)
                    self.assertEqual(first["feedback"]["one"]["state"], "superseded" if terminal else "pending")
                    if auto:
                        self.assertEqual(new["auto"]["step"], "Fix")
                        expected = {"closed": dict(Stopped="PR closed"), "merged": "MergedExternally"}
                        self.assertEqual(first["auto"]["step"], expected.get(result, "Fix"))

    def test_feedback_closure_during_owner_update(self):
        def current():
            return self.read(self.projects / "index.json")["p"]["reviews"]

        for state in ("PARTIAL", "FAILED", "CLOSED", "MERGED"):
            terminal = state in ("CLOSED", "MERGED")
            pending = "superseded" if terminal else "pending"
            for change in ("ack", "verified received", "unknown"):
                with self.subTest(state=state, change=change):
                    job = dict(id="first", url=URL+"1", head="a"*40, merge=False,
                               state="Changes requested", owners=["one", "two"],
                               feedback=dict(one=dict(state="pending"), two=dict(state="pending")))
                    self.project["reviews"] = dict(first=job)
                    self.register()
                    self.rows(f"{state.lower()}_during_{change}", force=True)
                    self.assertTrue(self.snapshot()["stale"])
                    saved = current()
                    self.assertEqual(saved["new"]["feedback"]["two"]["state"], "pending")
                    self.assertNotIn("feedback_closed", saved["new"])
                    first = saved["first"]
                    self.assertEqual(first.get("feedback_closed"), state if terminal else None)
                    expected = (dict(state=pending, decision="acknowledged") if change=="ack"
                                else dict(state=change, delivery_id="original"))
                    self.assertEqual(first["feedback"]["one"], expected)
                    self.assertEqual(first["feedback"]["two"]["state"], pending)
                    self.rows(force=True)
                    reopened = current()["first"]
                    self.assertEqual(reopened.get("feedback_closed"), "MERGED" if state=="MERGED" else None)
                    self.assertEqual(reopened["feedback"], first["feedback"])

    def test_feedback_closure_stops_grants_between_polls(self):
        jobs = {}
        for key, step in [("ack", "Fix"), ("receipt", "Fix"), ("check", dict(Check="d"*40)),
                          ("gates", dict(Gates="CI pending")), ("uncertain", "Reconcile")]:
            entry = (dict(state="pending", decision="acknowledged") if key == "ack"
                     else dict(state="verified received"))
            jobs[key] = dict(id=key, url=URL+"1", head="a"*40, owners=["one"], feedback=dict(one=entry),
                             state="Changes requested" if step == "Fix" else "Preflight blocked",
                             auto=dict(step=step, round=1, limit=6, seen=["a"*40],
                                       until=2000000000, poll=2000000000, attempts=0))
        self.project["reviews"] = jobs
        self.register()

        def current():
            return self.read(self.projects / "index.json")["p"]["reviews"]

        self.rows("partial", force=True)
        self.assertEqual(current(), jobs)
        self.rows("closed", force=True)
        closed = current()
        self.rows(force=True)
        reopened = current()
        for snapshot in (closed, reopened):
            self.assertEqual(snapshot["uncertain"], jobs["uncertain"])
            self.assertEqual(snapshot["receipt"]["feedback"]["one"]["state"], "verified received")
            self.assertEqual(snapshot["ack"]["feedback"]["one"]["decision"], "acknowledged")
            for key in ("ack", "receipt", "check", "gates"):
                with self.subTest(key=key):
                    self.assertEqual(snapshot[key]["auto"]["step"], dict(Stopped="PR closed"))
        self.assertEqual(closed["receipt"]["feedback_closed"], "CLOSED")
        self.assertNotIn("feedback_closed", reopened["receipt"])

        self.register()
        self.rows("merged", force=True)
        merged = current()
        self.assertEqual(merged["uncertain"], jobs["uncertain"])
        for key in ("ack", "receipt", "check", "gates"):
            self.assertEqual(merged[key]["auto"]["step"], "MergedExternally")
            self.assertNotIn("@lead", merged[key]["feedback"])
            self.assertNotIn("commit", merged[key])

    def test_feedback_closure_and_reopening(self):
        job = dict(id="first", url=URL+"1", state="Changes requested", owners=["one"],
                   feedback=dict(one=dict(state="pending", reason="existing draft"),
                                 **{"@blocked": dict(state="pending")}))
        older = dict(job, id="older", url=job["url"].replace("example", "Example"),
                     feedback=dict(one=dict(state="unknown", delivery_id="original")))
        self.project["reviews"] = dict(older=older, first=job)
        self.register()

        def current():
            return self.read(self.projects / "index.json")["p"]["reviews"]

        self.rows("closed", force=True)
        saved = current()
        self.assertEqual(saved["first"]["feedback_closed"], "CLOSED")
        self.assertEqual(saved["first"]["feedback"]["@blocked"]["state"], "superseded")
        self.assertEqual(saved["older"]["feedback"], older["feedback"])
        self.rows("both_partial", force=True)
        self.assertEqual(current(), saved)
        # Complete OPEN discovery survives an incomplete detail response.
        self.rows("partial", force=True)
        reopened = current()
        self.assertNotIn("feedback_closed", reopened["older"])
        self.assertNotIn("feedback_closed", reopened["first"])
        self.assertEqual(reopened["first"]["feedback"]["one"]["state"], "superseded")
        self.assertEqual(reopened["older"]["feedback"], older["feedback"])
        self.rows("merged", force=True)
        self.assertEqual(current()["older"]["feedback_closed"], "MERGED")

    def test_graphite_submit_tracks_every_link_for_this_task(self):
        self.register()
        self.put(self.projects / "repositories.json", {"example/repo":{"workflow":"graphite"}})
        event = dict(tool_input=dict(command="gt submit --stack"), tool_response=dict(stdout=
            "base: https://app.graphite.com/github/pr/example/repo/7/foo\n"
            "child: https://app.graphite.dev/github/pr/example/repo/8\n"
            "other: https://app.graphite.com/github/pr/example/other/9\n"))
        self.att("--post-tool", text=json.dumps(event))
        self.assertEqual(sorted(p.read_text() for p in self.dir.glob("*.url")), [URL+"7", URL+"8"])

    def action(self, command, stdout="", code=0, receipt=None):
        event=dict(tool_use_id=receipt,cwd=str(self.home),tool_input=dict(command=command),
                   tool_response=dict(stdout=stdout, exit_code=code))
        self.att("--post-tool",text=json.dumps(event))

    def test_sibling_lifecycle_preserves_sole_owner(self):
        self.task.update(lead=True, name="lead")
        self.project["tasks"].append(dict(id="two", name="implementer",
            root=str(self.home/"two"), window="window:two"))
        self.register()
        url = URL+"7"
        other = self.attention/"task:two"
        other.mkdir(parents=True)
        self.put(other/"snapshot.json", [dict(url=url, number=7, state="OPEN", title="Feature")])
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        def no_open_prs():
            options = self.home/"options"
            options.unlink(missing_ok=True)
            self.att("--tab-prs")
            self.assertFalse(options.exists())

        for lead in (True, False):
            self.task["lead"] = lead
            self.register()
            self.action("gh pr close "+url)
            no_open_prs()
            self.action("gh pr reopen "+url)
            self.att("--tab-prs")
            self.assertTrue((self.home/"options").read_text().strip().endswith(" · implementer"))
            self.assertEqual(list(self.dir.glob("*.url")), [])
            self.assertFalse((self.dir/"snapshot.json").exists())
        self.action("gh pr merge "+url, "✓ Squashed and merged pull request example/repo#7")
        no_open_prs()
        self.assertEqual(list(self.dir.glob("*.url")), [])
        self.assertFalse((self.dir/"snapshot.json").exists())
        self.assertEqual(self.queries(), [])

    def test_local_receipts_and_tracking(self):
        self.register()
        url=URL+"7"
        self.att("--track",url)
        self.action("gh pr create",url,1)
        self.assertFalse((self.dir/"snapshot.json").exists())
        self.action("gh pr create --fill",url,receipt="created")
        def state():
            return self.snapshot()["prs"][0]["state"]
        self.assertEqual(state(),"OPEN")
        self.assertNotIn("githubObservedAt",self.snapshot()["prs"][0])
        self.action("gh pr close 7",code=1)
        self.assertEqual(state(),"OPEN")
        self.action("gh pr close "+url)
        self.action("gh pr create --fill",url,receipt="created")
        self.assertEqual(state(),"CLOSED")
        self.action("gh pr reopen "+url,"✓ Reopened pull request example/repo#7")
        self.assertEqual(state(),"OPEN")
        self.action("gh -R github.com/example/repo pr merge 7 --auto")
        self.action("gh -R github.com/example/repo pr merge 7 --squash")
        self.assertEqual(state(),"OPEN")
        self.action("gh -R github.com/example/repo pr merge 7 --squash","✓ Squashed and merged pull request example/repo#7")
        self.assertEqual(state(),"MERGED")
        self.assertEqual(self.queries(),[])
        self.rows()
        fresh=next(p for p in self.snapshot()["prs"] if p["url"]==url)
        self.assertEqual(fresh["state"],"OPEN")
        self.assertIn("githubObservedAt",fresh)
        self.assertNotIn("localAt",fresh)

    def test_push_requires_one_matching_destination(self):
        self.register()
        self.rows()
        original = self.snapshot()
        self.shell("git", 'case "$1" in branch) echo sample;; remote) echo git@github.com:Example/Repo.git;; rev-parse) echo '+ "d"*40 +';; esac')
        update = "   aaaaaaa..ddddddd  HEAD -> sample"
        target = "To https://github.com/example/repo.git\n"
        for output in [
            "To git@github.com:other/repo.git\n" + update,
            update,
            "To https://other.example/github.com/example/repo\n" + update,
            target + update + "\nTo git@github.com:other/repo.git\n" + update,
            target + update.replace("sample", "other"),
            target + update.replace("ddddddd", "eeeeeee"),
        ]:
            with self.subTest(output=output):
                self.action("git push", output)
                self.assertEqual(self.snapshot(), original)
        self.action("git push", target + update)
        self.assertEqual(self.snapshot()["prs"][0]["headRefOid"], "d"*40)

    def test_hostless_receipt_cannot_identify_github_com(self):
        self.register()
        self.rows()
        original = self.snapshot()
        for repository in ["github.enterprise.example/example/repo", "example/repo", None]:
            if repository:
                self.env["GH_REPO"] = repository
            else:
                self.env.pop("GH_REPO", None)
            for command in ["gh pr close 1", "gh -R example/repo pr close 1"]:
                with self.subTest(repository=repository, command=command):
                    self.action(command, "✓ Closed pull request example/repo#1")
                    self.assertEqual(self.snapshot(), original)

    def test_numeric_gh_target_never_assumes_origin(self):
        self.register()
        self.rows()
        original = self.snapshot()
        self.env["GH_REPO"] = "other/repo"
        self.action("gh pr close 1")
        self.assertEqual(self.snapshot(), original)
        self.action("gh -R github.com/other/repo pr close 1", "✓ Closed pull request other/repo#1 (Other)")
        def one():
            return next(pr for pr in self.snapshot()["prs"] if pr["url"] == URL+"1")
        expected = next(pr for pr in original["prs"] if pr["url"] == URL+"1")
        self.assertEqual(one(), expected)
        self.assertEqual(self.snapshot(), original)
        self.assertFalse(any("other/repo" in p.read_text() for p in self.dir.glob("*.url")))
        del self.env["GH_REPO"]
        self.env["GH_HOST"] = "example.org"
        self.action("gh pr close 1", "✓ Closed pull request example/repo#1")
        self.assertEqual(one(), expected)
        del self.env["GH_HOST"]
        for command, output in [
            ("gh pr close 1", ""),
            ("gh pr close 1", "✓ Closed pull request example/repo#10"),
            ("gh pr merge 1", "✓ Merged pull request other/repo#1"),
            ("gh pr merge "+URL+"1", "✓ Merged pull request example/repo#2"),
            ("gh -R github.com/example/repo pr close 1", "✓ Closed pull request other/repo#1"),
            ("gh -R enterprise.example/example/repo pr close 1", "✓ Closed pull request example/repo#1"),
            ("gh -R github.com/example/repo pr merge 1", "✓ Merged pull request example/repo#10"),
        ]:
            with self.subTest(command=command, output=output):
                self.action(command, output)
                self.assertEqual(one(), expected)
        self.action("gh -R github.com/example/repo pr close 1")
        self.assertEqual(one()["state"], "CLOSED")

    def test_push_during_batch(self):
        import time
        self.register()
        self.rows()
        self.shell("git", 'case "$1" in branch) echo sample;; remote) echo git@github.com:Example/Repo.git;; rev-parse) echo '+ "d"*40 +';; esac')
        proc=subprocess.Popen([BIN,"attention","--rows","--refresh"],cwd=self.home,
            env=dict(self.env,GH_MODE="delayed"),stdout=subprocess.PIPE)
        self.addCleanup(proc.kill)
        deadline=time.monotonic()+5
        while not (self.home/"inflight").exists() and time.monotonic()<deadline:
            time.sleep(.03)
        self.assertTrue((self.home/"inflight").exists())
        self.action("git push origin HEAD","To git@github.com:Example/Repo.git\n   aaaaaaa..ddddddd  HEAD -> sample")
        self.action("gh pr create --fill",URL+"8")
        (self.home/"finish").touch()
        proc.communicate(timeout=10)
        self.assertEqual(proc.returncode,0)
        self.rows()
        prs={pr["number"]:pr for pr in self.snapshot()["prs"]}
        self.assertEqual(prs[1]["headRefOid"],"d"*40)
        self.assertEqual(prs[1]["checksState"],"UNKNOWN")
        self.assertNotIn("mergeable",prs[1])
        self.assertEqual(prs[8]["state"],"OPEN")
        self.assertEqual(len(self.queries()),4)
        self.rows(force=True)
        self.assertTrue(all("localAt" not in pr for pr in self.snapshot()["prs"]))

    def test_hook_and_tab_tracking(self):
        event = dict(
            tool_input=dict(command="gh -R example/repo pr create --fill"),
            tool_response=dict(stdout=URL + "7\n" + URL + "7\n" + URL + "8?x\n"),
        )
        self.att("--post-tool", text=json.dumps(event))
        for key in (self.sid, "tab:task"):
            self.assertEqual([p.read_text() for p in (self.attention / key).glob("*.url")], [URL + "7"])
        self.register()
        self.att("--track", URL + "1", URL + "1", URL + "bad")
        self.assertTrue((self.dir / "pending").exists())
        self.assertTrue(any("session-index.lua" in " ".join(c) for c in self.calls("do")))
        self.rows()
        self.assertFalse((self.dir / "pending").exists())
        self.assertEqual(self.snapshot()["status"], "ready")
        self.att("--track", URL + "3")
        self.rows()
        self.assertEqual(len(self.snapshot()["prs"]), 3)
        self.assertFalse((self.dir / "pending").exists())

    def test_only_new_github_evidence_advances_observation_time(self):
        self.register()
        self.rows()
        observed = self.snapshot()["prs"][0]["githubObservedAt"]
        self.rows()
        self.assertEqual(self.snapshot()["prs"][0]["githubObservedAt"], observed)
        self.rows(force=True)
        self.assertGreater(self.snapshot()["prs"][0]["githubObservedAt"], observed)
        self.rows("partial", force=True)
        partial = next(pr for pr in self.snapshot()["prs"] if pr["number"] == 1)
        self.assertNotIn("githubObservedAt", partial)
        self.assertGreater(partial["githubLookupAt"], observed)
        self.rows()
        cached = next(pr for pr in self.snapshot()["prs"] if pr["number"] == 1)
        self.assertEqual(cached["githubLookupAt"], partial["githubLookupAt"])

    def test_partial_refresh_preserves_only_the_settled_attempt(self):
        job = dict(id="first", url=URL + "1", head="a" * 40, merge=True,
                   state="Verify merge", activity_at=100)
        self.project["reviews"] = {"first": job}
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')

        def first_pr():
            self.att("--open", self.key)
            return next(line for line in (self.home / "options").read_text().splitlines()
                        if "Review 1" in line)

        self.rows("partial", force=True)
        self.assertIn("Verify merge", first_pr())
        self.rows(force=True)
        self.assertIn("Verify merge", first_pr())
        self.project["merge_checks"] = {"first": dict(url=URL+"1", state="OPEN", githubObservedAt=101)}
        self.register()
        self.assertIn("Merge ready", first_pr())
        self.rows("partial", force=True)
        self.assertIn("Refresh PR", first_pr())
        self.assertNotIn("githubObservedAt", next(
            pr for pr in self.snapshot()["prs"] if pr["number"] == 1))
        self.project["reviews"]["second"] = dict(job, id="second", activity_at=102)
        self.register()
        self.assertIn("Verify merge", first_pr())

    def test_known_merged_and_finished_checkout(self):
        self.register()
        self.rows("merged")
        count = len(self.queries())
        self.task["finished"] = "finished"
        self.register()
        self.assertEqual(self.rows(force=True), "")
        self.assertEqual(len(self.queries()), count)
        self.dir.joinpath("new.url").write_text(URL + "9")
        self.rows()
        self.assertEqual(len(self.queries()), count + 1)
        self.assertEqual(len(self.snapshot()["prs"]), 3)
        self.assertIn("number:9", self.queries()[-1])

    def test_stale_failure_and_cached_alert(self):
        self.register()
        self.assertIn("Changes requested", self.rows("alert"))
        good = self.snapshot()
        self.assertIn("Stale", self.rows("error", True))
        stale = self.snapshot()
        self.assertEqual(good["refreshed_at"], stale["refreshed_at"])
        self.assertEqual(stale["status"], "unknown")
        self.assertTrue(stale["prs"][0]["attention"])
        self.assertTrue(stale["stale"])
        self.assertTrue((self.cache / "retry-after").exists())

    def test_calculating(self):
        self.register()
        self.rows("calculating")
        self.assertEqual(len(self.queries()), 3)
        self.assertNotIn("number:2", self.queries()[-1])
        self.assertEqual(self.snapshot()["status"], "ready")
        self.rows()
        self.assertEqual(len(self.queries()), 3)

    def test_calculating_failure(self):
        self.register()
        self.rows("retry_failure")
        self.assertEqual(len(self.queries()), 3)
        self.assertTrue(self.snapshot()["stale"])
        self.assertEqual(self.snapshot()["status"], "unknown")

    def test_partial_error(self):
        self.register()
        self.rows("partial")
        two, one = self.snapshot()["prs"]
        self.assertEqual(one["status"], "unknown")
        self.assertEqual(one["ci"], "CI ?")
        self.assertNotIn("githubObservedAt", one)
        self.assertTrue(two["readyToMerge"])
        self.assertEqual(len(self.queries()), 2)

    def test_live_tip_discovery_cannot_reuse_obsolete_checks(self):
        self.register()
        self.shell("git", (self.bin/"git").read_text().replace("Example/Repo", "howinator/dotfiles"))
        self.fake("gh", GH.replace("example/repo", "howinator/dotfiles"))
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir / "track.url").write_text("https://github.com/howinator/dotfiles/pull/1")

        def publish(branch, mode, force=False):
            self.env["TEST_BRANCH"] = branch
            self.rows("live_" + mode, force=force)
            return next(p for p in self.snapshot()["prs"] if p["number"] == 1)

        # First publication, with no prior task snapshot. Both aliases
        # share the request clock, including the contradictory OPEN detail.
        closed = publish("batch", "closed", True)
        self.assertIn("pullRequests(", self.queries()[-1])
        self.assertIn("pullRequest(number:1)", self.queries()[-1])
        with self.subTest(source="task and tab"):
            self.assertNotEqual(self.snapshot()["status"], "ready")
            self.assertEqual(closed["state"], "CLOSED")
            self.assertFalse(closed.get("readyToMerge"))
        self.att("--open", self.key)
        with self.subTest(source="task picker"):
            self.assertIn("Closed", (self.home/"options").read_text())
        replay = publish("main", "clean")
        with self.subTest(source="cached detail"):
            self.assertEqual(replay["state"], "CLOSED")
        green = publish("main", "clean", True)
        self.assertTrue(green["readyToMerge"])
        matched = publish("matched", "clean")
        self.assertEqual(matched["githubObservedAt"], green["githubObservedAt"])
        conflict = publish("pushed", "conflict")
        missing = publish("unknown", "missing")
        partial = publish("main", "partial", True)
        tied_match = publish("batch", "clean", True)
        tied = publish("batch", "tied", True)
        self.assertIn("pullRequests(", self.queries()[-1])
        self.assertIn("pullRequest(number:1)", self.queries()[-1])
        self.assertTrue(tied_match["readyToMerge"])
        with self.subTest(source="same request"):
            self.assertFalse(tied.get("readyToMerge"))
            self.assertEqual(tied["rexRevision"], "Contradictory")
        restored = publish("main", "clean", True)
        for row in (conflict, missing, partial):
            with self.subTest(branch=row.get("githubLookupAt")):
                self.assertTrue(row.get("incomplete"))
                self.assertFalse(row.get("readyToMerge"))
        self.assertEqual(matched["rexBranch"]["rexRevision"], "Verified")
        self.assertEqual(conflict["rexRevision"], "Contradictory")
        self.assertEqual(missing["rexRevision"], "Unavailable")
        legacy = dict(missing)
        del legacy["rexRevision"]
        # A failed verdict vetoes reuse even if a copy retained both OIDs.
        copied = dict(conflict, headRefOid=green["headRefOid"], baseRefOid=green["baseRefOid"])
        moved = dict(matched["rexBranch"], baseRefOid="c"*40)
        retargeted = dict(matched["rexBranch"], baseRefName="release")
        # Replay the two aliases as separate owners with the same request stamp.
        at = tied.get("githubLookupAt") or tied["githubObservedAt"]
        detail = dict(green, githubObservedAt=at)
        contrary = dict(conflict, githubLookupAt=at)
        matching = dict(matched["rexBranch"], githubLookupAt=at)
        close_at = closed.get("githubLookupAt") or closed["githubObservedAt"]
        open_at_close = dict(green, githubObservedAt=close_at)
        open_at_close.pop("rexClosedAt", None)
        close_alias = dict(state="CLOSED", url=green["url"], number=1, githubLookupAt=close_at)
        expired = dict(open_at_close, rexClosedAt=close_at)
        cases = [(close_alias, open_at_close, "Closed"), (closed, green, "Merge ready"),
                 (expired, None, "Closed"), (expired, green, "Merge ready"),
                 (matching, detail, "Merge ready"), (contrary, detail, "Refresh PR"),
                 (tied, detail, "Refresh PR"), (tied, restored, "Merge ready"),
                 (matched, green, "Merge ready"),
                 (legacy, green, "Refresh PR"), (copied, green, "Refresh PR"),
                 (moved, green, "Refresh PR"), (retargeted, green, "Refresh PR"),
                 (conflict, green, "Refresh PR"), (missing, green, "Refresh PR"),
                 (partial, conflict, "Refresh PR"), (restored, conflict, "Merge ready"),
                 (restored, partial, "Merge ready")]
        cases.extend((row, green, "Verify merge") for row in (conflict, missing, partial, restored))
        cases.extend([(contrary, detail, "Verify merge"),
                      (contrary, detail, "Refresh PR", True),
                      (restored, detail, "Merge ready", True)])
        self.assert_lifecycle(cases)

    def test_live_tips_in_batched_conflict(self):
        self.register()
        self.shell("git", (self.bin/"git").read_text().replace("Example/Repo", "howinator/dotfiles"))
        self.fake("gh", GH.replace("example/repo", "howinator/dotfiles"))
        self.rows("split_tips")
        two, one = self.snapshot()["prs"]
        self.assertEqual(one["baseRefOid"], "b"*40)
        self.assertEqual(one["headRefOid"], "c"*40)
        self.assertEqual(one["mergeable"], "CONFLICTING")
        self.assertTrue(two["incomplete"])
        self.assertNotIn("githubObservedAt", two)
        for query in self.queries():
            self.assertIn("baseRef { target { oid } }", query)
            self.assertIn("headRef { target { oid } }", query)

    def test_observation_time_survives_cache_hits(self):
        self.register()
        self.rows()
        first = self.snapshot()["prs"][0]["githubObservedAt"]
        self.rows()
        self.assertEqual(first, self.snapshot()["prs"][0]["githubObservedAt"])
        self.rows(force=True)
        self.assertGreater(self.snapshot()["prs"][0]["githubObservedAt"], first)

    def test_shared_cache_and_force(self):
        self.sessions.append(dict(self.sessions[0], session_id="session:two", label="2 · Two"))
        self.put("sessions", self.sessions)
        self.assertEqual(len(self.rows().splitlines()), 2)
        self.rows()
        self.assertEqual(len(self.queries()), 2)
        self.rows(force=True)
        self.assertEqual(len(self.queries()), 3)
        self.assertEqual(self.queries()[-1].count(":repository("), 3)

    def test_known_details_share_discovery_and_only_new_prs_need_another_call(self):
        self.register()
        self.rows()
        initial = len(self.queries())
        self.rows("partial", force=True)
        (query,) = self.queries()[initial:]
        self.assertIn("pullRequests(", query)
        self.assertEqual(query.count("pullRequest(number:"), 2)
        two, one = self.snapshot()["prs"]
        self.assertEqual(one["status"], "unknown")
        self.assertTrue(two["readyToMerge"])
        self.fake("gh", GH.replace("basic(1),basic(2)", "basic(1),basic(2),basic(3)"))
        self.rows(force=True)
        discovery, extra = self.queries()[initial+1:]
        self.assertEqual(discovery.count(":repository("), 3)
        self.assertEqual(extra.count(":repository("), 1)
        self.assertIn("number:3", extra)
        self.assertEqual(len(self.snapshot()["prs"]), 3)

    def test_pause_and_batch_size(self):
        self.register()
        self.dir.mkdir(parents=True)
        for n in range(12):
            (self.dir / f"{n}.url").write_text(URL + str(n + 1))
        self.rows("low")
        self.rows(force=True)
        self.assertEqual(len(self.queries()), 1)
        self.assertTrue(self.snapshot()["stale"])
        (self.cache / "retry-after").unlink()
        self.rows(force=True)
        self.assertEqual([q.count(":repository(") for q in self.queries()], [8, 8, 5])

    def test_review_is_local_to_the_matching_pr(self):
        self.project["reviews"] = dict(job=dict(url=URL + "1", state="Reviewing", head="a" * 40, merge=True))
        self.register()
        self.assertIn("👀", self.rows())
        self.assertEqual(self.snapshot()["status"], "ready")
        self.assertNotIn("rexReview", str(self.snapshot()))
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        for window in (self.here["window_id"], self.project["overview"]):
            self.here["window_id"] = window
            self.put("identity", self.here)
            self.att("--tab-prs")
            two, one = (self.home / "options").read_text().splitlines()
            self.assertNotIn("👀", two)
            self.assertIn("👀", one)
        self.project["reviews"]["job"]["state"] = "Failed"
        self.register()
        self.att("--open", self.key)
        self.assertNotIn("👀", (self.home / "options").read_text())

    def test_unknown_head_checks_each_merge_attempt(self):
        self.dir.mkdir(parents=True)
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        url = URL + "2"
        jobs = self.project["reviews"] = {}
        steps = json.loads((ROOT / "tests/rex-merge-attempts.json").read_text())
        for at, step in enumerate(steps, 101):
            if "attempt" in step:
                key = f"job{at}"
                jobs[key] = dict(id=key, url=url, state="Verify merge", head=step["attempt"], activity_at=at)
                self.register()
            if "settle" in step:
                self.project.setdefault("merge_checks", {})[step["settle"]] = dict(
                    url=url, state="OPEN", githubObservedAt=at)
                self.register()
            pr = dict(url=url, number=2, state="OPEN", headRefOid=step.get("head"),
                      githubObservedAt=step.get("observed"), incomplete="observed" not in step)
            self.put(self.dir / "snapshot.json", dict(prs=[pr], stale=step.get("stale", False)))
            self.att("--tab-prs")
            line = (self.home / "options").read_text()
            self.assertEqual("Verify merge" in line, step["verify"], (at, step, line))

    def test_compact_alert_matches_published_picker(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        for mode, label, hint in [
            ("alert", "Changes", "Revise PR"),
            ("partial", "Changes", "Revise PR"),
            ("partial_new", "2 PRs", "Refresh PR"),
            ("failed", "CI fail", "Fix CI"),
            ("partial_review", "CI fail", "Fix CI"),
            ("partial_changes", "CI fail", "Fix CI"),
            ("", "2 PRs", "Merge ready"),
        ]:
            self.rows(mode, force=True)
            compact = self.invoke("project", "status", "--compact")
            self.att("--tab-prs")
            line = next(line for line in (self.home/"options").read_text().splitlines()
                        if "Review 1" in line)
            with self.subTest(mode=mode):
                self.assertIn(hint, line)
                if mode == "partial":
                    self.assertIn("Last known Changes requested", line)
                self.assertIn(label, compact)

    def test_refresh_retains_revision_evidence(self):
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        for source, modes in [
            ("github", [("alert","Revise PR"), ("partial","Revise PR"),
                        ("partial_headless","Revise PR"), ("","Merge ready"),
                        ("alert","Revise PR"), ("partial_new","Refresh PR"), ("new","Merge ready")]),
            ("local", [("","Revise PR"), ("partial_headless","Revise PR"),
                       ("partial_headless","Revise PR"), ("","Revise PR"),
                       ("partial_new","Refresh PR"), ("new","Merge ready")]),
            ("review", [("review","Review PR"), ("partial_review","Review PR"),
                        ("partial","Review PR"), ("","Merge ready"), ("partial_request","Review PR")]),
        ]:
            self.project["reviews"] = {}
            if source == "local":
                self.project["reviews"]["job"] = dict(url=URL+"1",head="a"*40,state="Changes requested")
            self.register()
            for mode, hint in modes:
                self.rows(mode, force=True)
                for args in [("--tab-prs",), ("--open",self.key)]:
                    self.att(*args)
                    line = next(line for line in (self.home/"options").read_text().splitlines()
                                if "Review 1" in line)
                    with self.subTest(source=source, mode=mode, args=args):
                        self.assertIn(hint, line)
                        if mode.startswith("partial"):
                            self.assertNotIn("Merge ready", line)

    def test_base_status_survives_omissions_in_task_and_project_order(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        for mode, hint in [
            ("behind", "Update base"),
            ("partial_no_base", "Update base"),
            ("partial_no_base_review", "Update base"),
            ("partial_no_base_failed", "Fix CI"),
            ("", "Merge ready"),
            ("partial_behind", "Update base"),
            ("partial_no_base", "Update base"),
            ("partial_no_base", "Update base"),
            ("partial", "Refresh PR"),
            ("partial_no_base", "Refresh PR"),
            ("behind", "Update base"),
            ("no_base", "Update base"),
            ("partial_no_base_new", "Refresh PR"),
            ("behind", "Update base"),
            ("closed", None),
            ("partial_no_base", "Refresh PR"),
        ]:
            self.rows(mode, force=True)
            if not hint:
                continue
            for args in [("--tab-prs",), ("--open", self.key)]:
                self.att(*args)
                rows = (self.home/"options").read_text().splitlines()
                row = next(line for line in rows if "Review 1" in line)
                with self.subTest(mode=mode, hint=hint, args=args):
                    self.assertIn(hint, row)
                    if hint in ("Update base", "Fix CI"):
                        self.assertNotIn("Merge ready", row)
                        self.assertEqual(rows[0], row)
                    if hint == "Refresh PR":
                        self.assertIn("Review 2", rows[0])

    def sidebar(self, rows, expected=None):
        # Feed the same fake GitHub snapshots to the native picker and Lua.
        def literal(value):
            if isinstance(value, dict):
                return "{" + ",".join(f"[{literal(k)}]={literal(v)}" for k, v in value.items()) + "}"
            if isinstance(value, list):
                return "{" + ",".join(map(literal, value)) + "}"
            return "nil" if value is None else json.dumps(value, ensure_ascii=False)

        history = {}
        for job in self.project.get("reviews", {}).values():
            settled = job.get("id") in self.project.get("merge_checks", {})
            history.setdefault(job["url"], []).append(dict(job=job, resolved=settled))
        program = "local rows, history = " + literal(rows) + "," + literal(history) + """
            rex = {args={icons=".config/rex/status-icons.txt"},
                   json={decode=function() return table.remove(rows,1) end}}
            local status = dofile(".config/rex/codex-status.lua")
            local prs, action, _, badge = status.pull_requests("project",
                {owners={"task:one","task:two"},history=history})
            local expected = """ + literal(expected) + """
            assert(#prs==1 and prs[1].state==(expected=="Closed" and "CLOSED" or "OPEN"))
            local p = prs[1]
            local actual = p.state=="CLOSED" and "Closed" or p.isDraft and "Draft"
                or p.readyToMerge and "Merge ready" or "Refresh PR"
            if expected and action=="CI failed" then actual="Fix CI" end
            if expected=="Verify merge" then
                assert(action=="verify merge" and badge=="🟡")
            elseif expected then assert(actual==expected, actual) else assert(not p.readyToMerge) end
            print(action or "")
        """
        return subprocess.check_output([shutil.which("luajit"), "-"], input=program, text=True,
                                       cwd=ROOT, env=self.env).strip()

    def test_url_only_close_replay_after_branch_reopen(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir / "track.url").write_text(URL + "1")

        def publish(branch, mode="", force=False):
            self.env["TEST_BRANCH"] = branch
            self.rows(mode, force=force)
            return next(p for p in self.snapshot()["prs"] if p["number"] == 1)

        closed = publish("main", "closed", True)
        reopened = publish("feature")
        queries = self.queries()
        replay = publish("main")
        self.assertEqual(self.queries(), queries)
        with self.subTest(case="lone owner"):
            self.assertEqual(replay, reopened)
            self.assertTrue(replay["incomplete"])
            self.assertEqual(replay["rexClosedAt"], closed["githubObservedAt"])
            self.assertNotIn("githubObservedAt", replay)
        newer = publish("main", "closed", True)
        draft = publish("draft", "branch_draft")
        draft_replay = publish("main")
        with self.subTest(case="draft provenance"):
            self.assertEqual(draft_replay, draft)
            self.assertTrue(draft_replay["isDraft"])
        clean = publish("main", "", True)
        self.assertGreater(clean["githubObservedAt"], draft["githubLookupAt"])
        self.assertTrue(clean["readyToMerge"])
        self.assertEqual(clean["rexClosedAt"], newer["githubObservedAt"])
        failed = dict(clean, checksState="FAILED", ci="CI failed", readyToMerge=False,
                      rexClosedAt=closed["githubObservedAt"],
                      githubObservedAt=(closed["githubObservedAt"] + reopened["githubLookupAt"]) / 2)
        self.assert_lifecycle([
            (replay, None, "Refresh PR"), (replay, closed, "Refresh PR"),
            (replay, failed, "Fix CI"), (replay, newer, "Closed"),
            (draft_replay, newer, "Draft"), (clean, draft_replay, "Merge ready"),
        ])

    def fork_snapshots(self):
        # Replay saved owner snapshots without the later global observation.
        shutil.rmtree(self.attention / "observations", ignore_errors=True)

    def assert_lifecycle(self, cases):
        self.fork_snapshots()
        (self.attention / "task:two").mkdir(exist_ok=True)
        self.project["tasks"].append(dict(self.task, id="two", window="window:other"))
        self.register()
        for a, b, hint, *settled in cases:
            self.project["merge_checks"] = {}
            if settled:
                self.project["merge_checks"]["job"] = dict(url=b["url"], state="OPEN", githubObservedAt=2)
            if hint == "Verify merge" or settled:
                self.project["reviews"] = dict(job=dict(id="job", url=b["url"], state="Verify merge",
                                                         head=b["headRefOid"], activity_at=1))
            else:
                self.project["reviews"] = {}
            self.register()
            for one, two in ((a, b), (b, a)):
                rows = [dict(prs=[p] if p else [], stale=False) for p in (one, two)]
                self.put(self.dir / "snapshot.json", rows[0])
                self.put(self.attention / "task:two/snapshot.json", rows[1])
                options = self.home / "options"
                options.unlink(missing_ok=True)
                self.att("--tab-prs")
                with self.subTest(hint=hint, reverse=one is b):
                    if hint == "Closed":
                        self.assertFalse(options.exists())
                    else:
                        self.assertTrue(options.exists())
                        self.assertIn(hint, options.read_text())
                    self.sidebar(rows, hint)

    def test_newer_branch_and_cached_open_details(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        self.env["TEST_BRANCH"] = "main"
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir / "track.url").write_text(URL + "1")
        self.rows(force=True)
        green = self.snapshot()["prs"][0]
        self.assertTrue(green["readyToMerge"])
        at = green["githubObservedAt"]
        # Reuse green details with two independently discovered branch rows.
        def discover(name, mode, previous):
            self.env["TEST_BRANCH"] = name
            self.put(self.dir / "snapshot.json", dict(prs=[previous], stale=False))
            self.rows(mode)
            return next(p for p in self.snapshot()["prs"] if p["number"] == 1)

        draft = discover("draft", "branch_draft", green)
        self.env["TEST_BRANCH"] = "main"
        self.rows()
        republished = next(p for p in self.snapshot()["prs"] if p["number"] == 1)
        closed = dict(number=1, url=green["url"], state="CLOSED", githubLookupAt=at+0.0001)
        reopened = discover("reopened", "branch_headless", closed)
        combined = discover("reopened", "branch_headless", green)
        moved = discover("moved", "branch_updated", green)
        with self.subTest(case="branch reports a different head"):
            self.assertEqual(moved["headRefOid"], "b"*40)
            self.assertTrue(moved.get("incomplete"))
            self.assertNotIn("githubObservedAt", moved)
        with self.subTest(case="new draft"):
            self.assertTrue(draft["isDraft"])
            self.assertFalse(draft["readyToMerge"])
            # The draft flag is current, but this discovery omitted both tips.
            self.assertNotIn("githubObservedAt", draft)
            self.assertTrue(draft["incomplete"])
            self.assertTrue(republished["isDraft"])
            self.assertEqual(republished["rexDraftAt"], draft["rexDraftAt"])
        with self.subTest(case="pre-close detail"):
            self.assertTrue(reopened.get("incomplete"))
            self.assertNotIn("githubObservedAt", reopened)
            self.assertNotIn("headRefOid", reopened)
        self.rows(force=True)
        fresh = next(p for p in self.snapshot()["prs"] if p["number"] == 1)
        between = dict(green, githubObservedAt=(closed["githubLookupAt"] + reopened["githubLookupAt"])/2)
        self.assert_lifecycle([
            (green, draft, "Draft"), (reopened, green, "Refresh PR"),
            (moved, green, "Refresh PR"),
            (combined, closed, "Refresh PR"), (reopened, between, "Refresh PR"),
            (reopened, fresh, "Merge ready"), (draft, fresh, "Merge ready"),
        ])

    def test_cached_branch_close_does_not_hide_newer_direct_reopen(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        # A third owner may still have an alert from before the closure.
        self.env["TEST_BRANCH"] = "main"
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir / "track.url").write_text(URL + "1")
        self.rows("alert", force=True)
        old = self.snapshot()
        (self.dir / "track.url").unlink()
        del self.env["TEST_BRANCH"]
        self.put(self.dir / "snapshot.json", dict(prs=[], stale=False))
        self.rows("branch_closed", force=True)
        first = self.snapshot()
        sibling = dict(self.task, id="two", window="window:other")
        other = self.attention / "task:two"
        other.mkdir(parents=True, exist_ok=True)
        (other / "track.url").write_text(URL + "1")
        self.project["tasks"] = [sibling]
        self.register()
        self.env["TEST_BRANCH"] = "main"
        direct = []
        for mode in ("failed", "partial_no_base_failed"):
            self.rows(mode, force=True)
            direct.append(self.read(other / "snapshot.json"))
        del self.env["TEST_BRANCH"]

        # A newly discovered task reuses the original branch response
        # after the sibling has refreshed only its tracked PR.
        self.project["tasks"] = [self.task]
        self.register()
        queries = self.queries()
        self.rows()
        with self.subTest(source="branch and tracked detail in one batch"):
            current = next(p for p in self.snapshot()["prs"] if p["number"] == 1)
            self.assertEqual(current["state"], "OPEN")
            self.assertEqual(current["checksState"], "FAILED")
        self.put(self.dir / "snapshot.json", old)
        self.rows()
        current = next(p for p in self.snapshot()["prs"] if p["number"] == 1)
        with self.subTest(source="close and reopen between owner refreshes"):
            self.assertNotEqual(current.get("rexPriorAlerts", {}).get("reviewDecision"), "CHANGES_REQUESTED")
        self.put(self.dir / "snapshot.json", dict(prs=[], stale=False))
        self.rows()
        self.assertEqual(self.queries(), queries)
        cached = self.snapshot()
        self.assertGreater(cached["refreshed_at"], direct[-1]["refreshed_at"])
        with self.subTest(source="branch"):
            self.assertEqual(len(cached["prs"]), 2)
            for row, prior in zip(cached["prs"], first["prs"]):
                observed = direct[0]["prs"][0]["githubObservedAt"]
                self.assertLess(prior["githubLookupAt"], observed)
                if prior["number"] == 1:
                    self.assertEqual(row["githubObservedAt"], observed)
                    self.assertEqual(row["rexClosedAt"], prior["githubLookupAt"])
                else:
                    self.assertEqual(row["githubLookupAt"], prior["githubLookupAt"])
                    self.assertNotIn("githubObservedAt", row)

        closed = dict(first, prs=[p for p in first["prs"] if p["number"] == 1])
        self.project["tasks"] = [self.task, sibling]
        self.register()
        for snapshot in direct:
            for rows in ([closed, snapshot], [snapshot, closed]):
                self.put(self.dir / "snapshot.json", rows[0])
                self.put(other / "snapshot.json", rows[1])
                self.att("--tab-prs")
                with self.subTest(partial=snapshot["prs"][0].get("incomplete"), first=rows[0] is closed):
                    self.assertEqual(self.sidebar(rows), "CI failed")
                    self.assertIn("Fix CI", (self.home/"options").read_text())

        self.project["tasks"] = [self.task]
        self.register()
        self.put(self.dir / "snapshot.json", closed)
        self.rows("partial_no_base_failed", force=True)
        reopened = next(p for p in self.snapshot()["prs"] if p["number"] == 1)
        self.assertLess(reopened["rexClosedAt"], direct[0]["prs"][0]["githubObservedAt"])

    def test_pr_lifecycle_across_published_owners(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')

        def publish(mode):
            self.rows(mode, force=True)
            data = self.snapshot()
            data["prs"] = [pr for pr in data["prs"] if pr["number"] == 1]
            return data

        old = [publish(mode) for mode in ("alert", "failed", "conflict", "review")]
        self.assertEqual(publish("closed")["prs"][0]["state"], "CLOSED")
        reopened = [publish(mode) for mode in ("partial_headless", "partial", "partial_headless")]
        fresh = publish("failed")
        later = publish("partial")
        publish("closed")
        again = publish("partial")
        # The delayed owner missed the close. Its partial is the newest
        # lookup, but its retained evidence predates the close.
        self.fork_snapshots()
        self.put(self.dir / "snapshot.json", old[0])
        delayed = publish("partial_headless")
        # Fork the writer from a saved snapshot. An omitted flag cannot
        # override a sibling's newer explicit flag in either direction.
        draft = publish("draft")
        public = publish("")
        self.fork_snapshots()
        self.put(self.dir / "snapshot.json", draft)
        omitted = publish("partial_omit")
        repeated = publish("partial_no_head")
        newer_draft = publish("draft")
        self.fork_snapshots()
        self.put(self.dir / "snapshot.json", public)
        inherited_public = publish("partial_omit")
        draft_b = publish("draft_b")
        changed = publish("partial_omit")
        missing = publish("omit")
        self.assertTrue(missing["prs"][0]["incomplete"])
        for row in (changed, missing):
            self.assertEqual(row["prs"][0]["rexDraftAt"], draft_b["prs"][0]["githubObservedAt"])
        explicit = publish("partial_review")
        explicit_draft = publish("partial_draft_review")
        closed = publish("closed")
        reopened_review = publish("partial_omit")
        self.fork_snapshots()
        self.put(self.dir / "snapshot.json", draft_b)
        late_draft = publish("partial_omit")

        # One lookup is both a sibling's original and the display copy
        # retained by the partial owner. Neither can settle an attempt.
        original = publish("new")
        lookup = original["prs"][0]["githubObservedAt"]
        partial = publish("partial_new")
        self.assertEqual(partial["prs"][0]["rexEvidence"][0]["githubLookupAt"], lookup)
        failure = publish("partial_new_failed")
        headless = publish("partial_headless")
        failed_original = publish("new_failed")
        retained_failure = publish("partial_new")
        # A later partial owner must not redate its inherited base state.
        behind = publish("behind")
        clean = publish("partial")
        publish("partial_no_base")
        clean_gap = publish("partial_no_base")
        self.fork_snapshots()
        self.put(self.dir / "snapshot.json", behind)
        base_gap = publish("partial_no_base")
        base_review = publish("partial_no_base_review")
        base_failed = publish("partial_no_base_failed")
        base_new = publish("partial_no_base_new")
        publish("closed")
        base_reopen = publish("partial_no_base")
        empty = dict(prs=[], stale=False)
        tasks = self.project["tasks"] = [self.task, dict(self.task, id="two", window="window:other")]
        self.register()
        self.fork_snapshots()
        for sibling in old:
            # A delayed publication must retain its original lookup time.
            sibling["refreshed_at"] = later["refreshed_at"]
        cases = [(a, b, "Refresh PR", "") for a in reopened for b in old]
        cases += [(again, later, "Refresh PR", ""),
                  (reopened[0], delayed, "Refresh PR", ""),
                  (later, reopened[0], "Fix CI", "CI failed"),
                  (fresh, later, "Fix CI", "CI failed")]
        cases += [(omitted, public, "Review PR", "review required"),
                  (repeated, public, "Review PR", "review required"),
                  (omitted, empty, "Draft", ""),
                  (inherited_public, newer_draft, "Draft", ""),
                  (changed, empty, "Draft", ""),
                  (missing, empty, "Draft", ""),
                  (changed, draft_b, "Draft", ""),
                  (explicit, draft_b, "Review PR", "review required"),
                  (explicit_draft, public, "Draft", ""),
                  (reopened_review, draft_b, "Review PR", "review required"),
                  (late_draft, closed, "Review PR", "review required"),
                  (late_draft, reopened_review, "Review PR", "review required")]
        cases += [(base_gap, behind, "Update base", ""),
                  (base_gap, clean, "Refresh PR", ""),
                  (clean_gap, behind, "Refresh PR", ""),
                  (base_review, behind, "Update base", "review required"),
                  (base_review, clean, "Review PR", "review required"),
                  (base_failed, behind, "Fix CI", "CI failed"),
                  (base_new, behind, "Refresh PR", ""),
                  (base_reopen, behind, "Refresh PR", ""),
                  (base_gap, behind, "Verify merge", "verify merge", behind["prs"][0]["githubObservedAt"] + 1)]
        cases += [(partial, original, "Verify merge", "verify merge", lookup - 1),
                  (failure, original, "Verify merge", "verify merge", lookup - 1),
                  (retained_failure, failed_original, "Verify merge", "verify merge", lookup - 1),
                  (partial, empty, "Verify merge", "verify merge", lookup - 1),
                  (partial, dict(original, stale=True), "Verify merge", "verify merge", lookup - 1),
                  (headless, original, "Verify merge", "verify merge", lookup - 1),
                  (partial, original, "Verify merge", "verify merge", lookup + 1)]
        for index, (a, b, hint, reason, *attempt) in enumerate(cases):
            if attempt:
                self.project["reviews"] = dict(job=dict(id="job", url=URL+"1", head="a"*40,
                                                        state="Verify merge", activity_at=attempt[0]))
                self.register()
            for rows in ([a, b], [b, a]):
                for task, data in zip(tasks, rows):
                    folder = self.attention / ("task:" + task["id"])
                    folder.mkdir(parents=True, exist_ok=True)
                    self.put(folder / "snapshot.json", data)
                self.att("--tab-prs")
                with self.subTest(case=index, hint=hint, reversed=rows[0] is b):
                    self.assertNotIn("Merge ready", (self.home/"options").read_text())
                    self.assertEqual((hint in (self.home/"options").read_text(), self.sidebar(rows)),
                                     (True, reason))

    def test_failed_refresh_keeps_headless_local_findings(self):
        self.register()
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        self.env["TEST_BRANCH"] = "main"
        self.dir.mkdir(parents=True, exist_ok=True)
        (self.dir / "track.url").write_text(URL + "1")
        self.rows("closed", force=True)
        self.rows(force=True)
        complete = self.snapshot()
        self.rows("partial_headless", force=True)
        partial = self.snapshot()
        self.rows("error", force=True)
        stale = self.snapshot()
        self.assertTrue(stale["stale"])
        pr = stale["prs"][0]
        self.assertFalse(pr.get("headRefOid"))
        self.assertEqual(pr["rexPriorAlerts"]["headRefOid"], "a"*40)
        (self.attention / "task:two").mkdir(exist_ok=True)
        self.project["tasks"].append(dict(self.task, id="two", window="window:other"))
        job = dict(url=URL+"1", head="a"*40, state="Changes requested")
        other = dict(complete, prs=[dict(complete["prs"][0], headRefOid="b"*40)])
        empty = dict(prs=[], stale=False)
        for a, b, later, hint, reason in [
            (partial, empty, None, "Revise PR", "changes requested"),
            (stale, empty, None, "Revise PR", "changes requested"),
            (stale, complete, None, "Revise PR", "changes requested"),
            (stale, other, None, "Merge ready", ""),
            (stale, empty, "Cancelled", "Revise PR", "changes requested"),
            (stale, empty, "Passed", "Refresh PR", ""),
            (stale, empty, "Verify merge", "Verify merge", "verify merge"),
        ]:
            self.project["reviews"] = dict(job=job)
            if later:
                self.project["reviews"]["later"] = dict(job, state=later, activity_at=1)
            self.register()
            for rows in ([a, b], [b, a]):
                self.put(self.dir / "snapshot.json", rows[0])
                self.put(self.attention / "task:two/snapshot.json", rows[1])
                self.att("--tab-prs")
                with self.subTest(later=later, hint=hint, reverse=rows[0] is b):
                    self.assertIn(hint, (self.home/"options").read_text())
                    # The raw complete GitHub row can be green while local
                    # findings override the action in both clients.
                    raw = "Merge ready" if b is not empty else None
                    self.assertEqual(self.sidebar(rows, raw), reason)

    def test_project_pr_evidence(self):
        from itertools import permutations
        url = URL + "2"
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        # Each row specifies refresh time, lookup time (0 for partial), SHA and signal.
        for case in json.loads((ROOT / "tests/rex-pr-evidence.json").read_text()):
            self.project["reviews"] = {}
            if "attempt" in case:
                self.project["reviews"]["job"] = dict(url=url, state="Verify merge", head="a",
                                                      activity_at=case["attempt"])
            tasks = self.project["tasks"] = [self.task]
            for i in range(1, len(case["rows"])):
                tasks.append(dict(self.task, id=f"task{i}", window=f"window:{i}"))
            self.register()
            for order in permutations(case["rows"]):
                for task, (stamp, observed, head, signal) in zip(tasks, order):
                    folder = self.attention / ("task:" + task["id"])
                    folder.mkdir(parents=True, exist_ok=True)
                    pr = dict(url=url, number=2, state="OPEN", headRefOid=head, isDraft=False,
                              githubObservedAt=observed or None, incomplete=not observed,
                              reviewPending=False, mergeStateStatus="CLEAN", mergeable="MERGEABLE",
                              attention=signal in ("fail", "changes"))
                    if head == "-":
                        del pr["headRefOid"]
                    if signal in ("fail", "pass"):
                        pr["checksState"] = "FAILED" if signal == "fail" else "PASSED"
                    if signal == "conflict":
                        pr.update(mergeable="CONFLICTING", mergeStateStatus="DIRTY")
                    if signal == "review":
                        pr.update(reviewPending=True, reviewDecision="REVIEW_REQUIRED", checksState="PENDING")
                    if signal == "changes":
                        pr["reviewDecision"] = "CHANGES_REQUESTED"
                    self.put(folder / "snapshot.json", dict(prs=[pr], stale=False, refreshed_at=stamp))
                output = self.att("--tab-prs")
                self.assertTrue((self.home / "options").exists(), output)
                with self.subTest(case=case, order=order):
                    self.assertIn(case["action"], (self.home / "options").read_text())

    def test_shared_pr_snapshot_matches_native_sidebar(self):
        self.project["tasks"].append(dict(self.task, id="two", name="other", window="window:other"))
        reviews = dict(job=dict(url=URL+"2", state="Verify merge", head="a", activity_at=25))
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        for expected, attempt in self.shared_pr_cases(self.project["tasks"], URL + "2"):
            self.project["reviews"] = reviews if attempt else {}
            self.register()
            self.att("--tab-prs")
            line, = (self.home / "options").read_text().splitlines()
            with self.subTest(expected=expected):
                self.assertIn(expected, line)

    def test_project_picker_uses_saved_snapshot_without_discovery(self):
        self.register()
        self.dir.mkdir(parents=True)
        self.put(self.dir / "snapshot.json", [dict(url=URL + "4", number=4, state="OPEN")])
        self.shell("fzf", "tail -1")
        self.att("--tab-prs")
        self.assertEqual((self.home / "opened").read_text(), URL + "4")
        self.assertEqual(self.queries(), [])

    def test_standalone_closed_polls_do_not_redate_badges(self):
        def closed():
            self.rows("closed", force=True)
            return self.read(self.attention / self.sid / "snapshot.json")["prs"]

        before = closed()
        self.assertEqual(before[0]["state"], "CLOSED")
        after = closed()
        for a, b in zip(after, before, strict=True):
            self.assertGreater(a.pop("githubObservedAt"), b.pop("githubObservedAt"))
            self.assertEqual(a, b)

    def test_standalone_tab_picker(self):
        self.shell("fzf", 'tee "$HOME/options" | tail -1')
        self.att("--tab-prs")
        self.assertEqual((self.home / "opened").read_text(), URL + "1")
        self.assertEqual(len((self.home / "options").read_text().splitlines()), 2)

    def test_tab_and_overview(self):
        self.register()
        self.att("--latest-pr")
        self.assertEqual((self.home / "opened").read_text(), URL + "2")
        self.shell("fzf", "tail -1")
        self.here["window_id"] = self.project["overview"]
        self.put("identity", self.here)
        self.att("--tab-prs")
        self.assertEqual((self.home / "opened").read_text(), URL + "1")
        (self.home / "opened").unlink()
        self.att("--open", self.key)
        self.assertEqual((self.home / "opened").read_text(), URL + "1")

    def test_old_history_and_queued_readers(self):
        self.register()
        self.dir.mkdir(parents=True)
        self.put(self.dir / "snapshot.json", [dict(url=URL + "4", number=4, state="OPEN")])
        (self.dir / "lookup-failed").touch()
        jobs = [
            subprocess.Popen(
                [BIN, "attention", "--rows"],
                env=self.env,
                cwd=self.home,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            for _ in range(3)
        ]
        for job in jobs:
            stdout, err = job.communicate(timeout=12)
            self.assertEqual(job.returncode, 0, err)
            self.assertIn(b"3 Open", stdout)
        self.assertEqual(len(self.queries()), 2)
        self.assertFalse(self.snapshot()["stale"])


class Destinations(Native):
    def setUp(self):
        super().setUp()
        self.env["REX_CLIENT"] = "client:one"
        self.fake("rex", """
if "navigation=" in " ".join(args): reply(read("rows"))
""" + REX)
        self.rows = [dict(sid="session:project", window=f"window:{i}",
                          number=str(i), label=f"Title {i}") for i in range(1, 24)]
        self.put("rows", self.rows)

    def picker(self, scope="tabs"):
        term = Terminal(self, [BIN, "_navigate", scope], size=(6, 46))
        term.see("Type a number")
        return term

    def test_number_correction_and_missing_tab(self):
        term = self.picker()
        term.send("29\r")
        term.see("No tab 29")
        term.send("\x7f3")
        term.see("Title 23")
        term.send("\r")
        term.wait()
        self.assertEqual(self.calls("-C"), [["-C", "client:one", "do", "session.select",
                                            "session_id=session:project", "window_id=window:23"]])
        self.assertEqual(len([c for c in self.calls("do") if "visit=session:project" in c]), 2)

    def test_session_reorder(self):
        rows = [dict(sid=f"session:{i}", number=str(i), label=f"Repo {i}") for i in range(1, 13)]
        self.put("rows", rows)
        term = self.picker("sessions")
        term.send("12")
        term.see("Repo 12")
        rows[-1].update(sid="session:new", label="New repo")
        self.put("rows", rows)
        term.send("\r")
        term.see("Order changed")
        self.assertFalse(self.calls("-C"))
        term.send("\r")
        term.wait()
        self.assertEqual(self.calls("-C"), [["-C", "client:one", "do", "session.select",
                                            "session_id=session:new"]])

    def test_escape(self):
        term = self.picker()
        term.send("10")
        term.see("Title 10")
        term.send("\x1b")
        term.wait()
        self.assertFalse(self.calls("-C"))
        self.assertNotIn("visit=", self.log.read_text())

    def test_search_stacked_numbers(self):
        def badge(*indices):
            return "".join(chr(0x10F000 + i) for i in indices)

        labels = [badge(15, 2, 95), badge(111, 110, 103, 79),
                  badge(21, 21, 104, 24), badge(21, 10, 0x100, 98) + " 🟢",
                  badge(114, 112, 0x102, 117) + " ❓", "🔴",
                  badge(109, 0x101, 87), badge(111, 110, 0x103, 114, 112)]
        for row, label in zip(self.rows, labels):
            row["label"] = "Repo › " + label + " Font test"
        self.put("rows", self.rows[:len(labels)])
        self.fake("fzf", """
lines = sys.stdin.read().splitlines()
expected = ["#108 / 427", "#97 / 1042", "#1192 / 52", "#108 🟢", "Ticket 427 ❓", "🔴", "#97", "Ticket 1042"]
assert len(lines) == len(expected)
for line, text in zip(lines, expected):
    assert "Repo › " + text + " Font test" in line, line
print(next(line for line in lines if "1042" in line))
""")
        self.invoke("_navigate", "all")
        self.assertEqual(self.calls("-C")[0][-1], "window_id=window:2")

    def test_global_search(self):
        self.put("rows", [dict(sid="session:other", number="12", label="Repo"),
                          dict(sid="session:other", number="12.1", window="first", label="Repo › Shell"),
                          dict(sid="session:other", number="12.2", window="second", label="Repo › Shell")])
        self.fake("fzf", """
lines = sys.stdin.read().splitlines()
assert len(lines)==3 and lines[2].startswith('12.2') and 'Repo › Shell' in lines[2]
print(lines[2])
""")
        self.invoke("_navigate", "all")
        self.assertEqual(self.calls("-C")[0][-2:], ["session_id=session:other", "window_id=second"])
        self.assertNotIn("focus", self.log.read_text())

    def test_cancel_search(self):
        self.shell("fzf", "cat >/dev/null; exit 130")
        self.invoke("_navigate", "all")
        self.assertFalse(self.calls("-C"))
        self.assertNotIn("visit=", self.log.read_text())

    def test_disconnected_client(self):
        self.env["REX_CLIENT"] = "client:gone"
        term = self.picker()
        term.send("1\r")
        term.see("No connected initiating")
        term.send("\x1b")
        term.wait()
        self.assertFalse(self.calls("-C"))
        self.assertNotIn("visit=", self.log.read_text())


if __name__ == "__main__":
    unittest.main()
