"""Exercise a complete background review without contacting a real service."""

from pathlib import Path
from copy import deepcopy
import fcntl
import json
import os
import subprocess
import time
import unittest
from uuid import uuid4
from rex_fixture import BIN, Native

URL = "https://github.com/example/repo/pull/3"
HEAD = "a" * 40
BASE = "b" * 40
KEY = "012345abcdef"

GH = r"""
pr=read("github")
if "--input" in args and "REFRESH_STATE" in os.environ:
    assert "pullRequest(number:3)" in json.load(sys.stdin)["query"]
    reply(dict(data=dict(r0=dict(result=dict(pr,state=os.environ["REFRESH_STATE"])))))
def pause():
    import time
    (home/"checking").touch()
    deadline=time.monotonic()+5
    while not (home/"continue").exists() and time.monotonic()<deadline: time.sleep(0.02)
if "--method" in args:
    assert args[args.index("--method")+1]=="PUT"
    assert "repos/"+pr["url"].lower().split("github.com/")[1].split("/pull")[0]+"/pulls/3/merge" in [arg.lower() for arg in args]
    assert "sha="+pr["headRefOid"] in args
    assert "merge_method=squash" in args
    with (home/"merges").open("a") as out: print("PUT",file=out)
    if os.getenv("TEST_MODE")=="lost":
        if os.getenv("PAUSE_VERDICT"): pause()
        sys.exit(1)
    reply(dict(merged=True,sha="c"*40))
if args[-1].startswith("repos/howinator/dotfiles/"):
    endpoint=args[-1].removeprefix("repos/howinator/dotfiles/")
    mode=os.getenv("TEST_MODE")
    if (home/"latest-mode").exists(): mode=read("latest-mode")
    ok=dict(status="completed",conclusion="success")
    head=pr["headRefOid"]
    merge=pr["potentialMergeCommit"]["oid"]
    if endpoint.startswith("contents/"):
        assert endpoint.endswith("?ref="+merge)
        blob=read("pins")[endpoint.split("?")[0].split("/")[-1]]
        reply(dict(type="file",sha="invalid" if mode=="changed_policy" else blob))
    if endpoint.startswith("actions/runs?"):
        assert "event=pull_request" in endpoint and "head_sha="+head in endpoint
        runs=[dict(ok,id=i,pull_requests=[dict(number=3)],run_number=7,run_attempt=1,workflow_id=wid,head_sha=head,
                   repository=dict(id=249089403),event="pull_request",path=".github/workflows/"+name+".yml")
              for i,wid,name in [(1,475417572,"ci"),(2,112433017,"semgrep")]]
        if mode in ("other_first","other_last"):
            others=[dict(r,id=r["id"]+2,run_number=8,pull_requests=[dict(number=4)]) for r in runs]
            runs=others+runs if mode=="other_first" else runs+others
        if (mode=="attempt_pending" or (mode=="late_pending" and (home/"polled").exists())
            or (mode=="refresh_pending" and (home/"refreshed").exists())
            or (mode=="last_pending" and (home/"finished").exists())):
            runs.append(dict(runs[0]))
            runs[0].update(run_attempt=2)
            if not (home/"finished").exists():
                runs[0].update(status="in_progress",conclusion=None)
        if mode in ("failed_attempt","old_failure","failed_setup","rerun_during_failure"):
            runs[0].update(conclusion="failure")
            if mode=="rerun_during_failure" and (home/"jobs-read").exists():
                runs[0].update(run_attempt=2,status="in_progress",conclusion=None)
        if mode=="unrelated": runs[0]["workflow_id"]=42
        if mode=="rerunning" and (home/"polled").exists(): runs[0]["run_attempt"]=2
        if mode=="change_during_actions" and (home/"polled").exists():
            put("github", dict(pr, **read("late_change")))
            (home/"changed").touch()
        (home/"polled").touch()
        reply(dict(total_count=len(runs),workflow_runs=runs))
    run=int(endpoint.split("/")[2])
    attempt=2 if run==1 and mode in ("attempt_pending","late_pending","refresh_pending","last_pending") and (home/"finished").exists() else 1
    assert endpoint==f"actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"
    expected={1:[("check","bash .github/check"),("macos","bash .github/macos"),
                 ("projects",'tests/rex-suite "projects"'),("contracts",'tests/rex-suite "contracts"')],
              2:[("semgrep/ci","semgrep scan --metrics off --config p/default --severity ERROR --error")]}
    jobs=[dict(ok,name=name,run_id=run,run_attempt=attempt,head_sha=head,
               steps=[dict(ok,name="Rex PR 3 merge "+merge),dict(ok,name="Run "+step)])
          for name,step in expected[run]]
    if run==1 and mode in ("failed_attempt","old_failure","failed_setup","rerun_during_failure"):
        jobs[0]["conclusion"]="failure"
        jobs[0]["steps"][1]["conclusion"]="skipped" if mode=="failed_setup" else "failure"
        if mode=="old_failure": jobs[0]["steps"][0]["name"]="Rex PR 3 merge "+"1"*40
        (home/"jobs-read").touch()
    if mode=="failed_attempt" and run==2 and (home/"rotate-merge").exists():
        pr["potentialMergeCommit"]["oid"]="2"*40
        put("github",pr)
    if mode=="stale": jobs[0]["steps"][0]["name"]="old"
    if mode=="skipped": jobs[-1]["steps"][-1]["conclusion"]="skipped"
    if mode=="move_base":
        pr["baseRef"]["target"]["oid"]="8"*40
        put("github",pr)
    reply(dict(total_count=len(jobs),jobs=jobs))
if any("checkSuites(" in arg for arg in args):
    mode=os.getenv("TEST_MODE")
    rows=[dict(status="COMPLETED",conclusion="SUCCESS",
               workflowRun=dict(databaseId=i,runAttempt=1)) for i in (1,2)]
    if (home/"finished").exists():
        rows[0]["workflowRun"]["runAttempt"]=2
    if mode=="last_pending" and not (home/"finished").exists():
        rows[0].update(status="IN_PROGRESS",conclusion=None)
        rows[0]["workflowRun"]["runAttempt"]=2
    if mode=="last_attempt": rows[0]["workflowRun"]["runAttempt"]=2
    if mode=="last_skipped": rows[0]["conclusion"]="SKIPPED"
    if mode=="last_partial": rows.pop()
    if mode=="last_duplicate": rows.append(rows[0])
    if mode!="last_absent":
        pr["commits"]["nodes"][0]["commit"]["checkSuites"]=dict(totalCount=len(rows),nodes=rows)
if os.getenv("TEST_MODE")=="refresh_pending" and (home/"polled").exists():
    (home/"refreshed").touch()
    if (home/"stale").exists():
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]=read("stale")
if os.getenv("TEST_MODE")=="attempt_pending" and (home/"during_rerun").exists() and not (home/"finished").exists():
    job=read(".local/state/rex-projects/index.json")["p"]["reviews"]["012345abcdef"]
    if job.get("review_outcome")=="Approved" and (
            not (home/"late_rerun").exists() or job["state"]=="Verifying"):
        pr.update(read("during_rerun"))
if os.getenv("TEST_MODE") in ("uncertain_approval", "uncertain_snapshot", "uncertain_submission", "uncertain_suite"):
    job=read(".local/state/rex-projects/index.json")["p"]["reviews"]["012345abcdef"]
    final=any("checkSuites(" in arg for arg in args)
    first=job.get("review_outcome")=="Approved" and not (home/"approved").exists()
    if first:
        (home/"approved").touch()
    if (home/"approved").exists() and not (home/"recovered").exists() and (
            final or os.getenv("TEST_MODE")=="uncertain_approval" or
            (os.getenv("TEST_MODE")=="uncertain_snapshot" and not first)):
        pr.update(mergeStateStatus="UNKNOWN",mergeable="UNKNOWN")
        commit=pr["commits"]["nodes"][0]["commit"]
        if os.getenv("TEST_MODE")=="uncertain_suite":
            commit["checkSuites"]["nodes"][0].update(status="IN_PROGRESS",conclusion=None)
        else:
            commit["statusCheckRollup"]["state"]="EXPECTED" if final else "PENDING"
        if (home/"veto").exists(): pr.update(read("veto"))
        (home/"ambiguous").touch()
if os.getenv("TEST_MODE")=="final_rollup" and (home/"polled").exists():
    pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]="PENDING"
if (home/"poll").exists():
    import time
    case=(home/"poll").read_text()
    job=read(".local/state/rex-projects/index.json")["p"]["reviews"]["012345abcdef"]
    if case=="offline": sys.exit(1)
    if case=="pause":
        (home/"checking").touch()
        deadline=time.monotonic()+8
        while (home/"poll").exists() and time.monotonic()<deadline: time.sleep(.02)
    if job["state"]=="Verifying" and (case=="startup" or case=="final" and job.get("verified")):
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]=None
        pr["mergeStateStatus"]="BLOCKED"
if os.getenv("PAUSE_POLL"): pause()
if os.getenv("FINISH_DURING_POLL"):
    path=home/".local/state/rex-projects/index.json"
    data=read(path)
    jobs=data["p"]["reviews"]
    jobs["running"].update(state="Changes requested",feedback=dict(owner=dict(state="pending")))
    jobs["new"]=dict(jobs["running"],id="new",state="Tests failed")
    tmp=path.with_suffix(".next")
    put(tmp,data)
    tmp.replace(path)
if os.getenv("TEST_MODE")=="failed_lookup":
    sys.exit(1)
if os.getenv("TEST_MODE")=="partial_lookup":
    reply(dict(data=dict(r0=dict(result=pr)), errors=[dict(path=["r0","result","commits"])]))
if os.getenv("TEST_MODE")=="flapping_ci":
    jobs=read(".local/state/rex-projects/index.json")["p"]["reviews"]
    if len(jobs)>1 or jobs["012345abcdef"]["state"]=="Reviewing":
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]="FAILURE"
if os.getenv("TEST_MODE") in ("late_gate", "late_failure", "late_unknown"):
    job=read(".local/state/rex-projects/index.json")["p"]["reviews"]["012345abcdef"]
    if job.get("verified") or job.get("review_outcome")=="GitHub approved":
        if os.getenv("TEST_MODE") == "late_unknown":
            pr["mergeStateStatus"]="UNKNOWN"
        else:
            pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]="FAILURE" if os.getenv("TEST_MODE")=="late_failure" else "PENDING"
if os.getenv("TEST_MODE")=="final_pause" or os.getenv("PAUSE_VERDICT"):
    job=read(".local/state/rex-projects/index.json")["p"]["reviews"]["012345abcdef"]
    # Final checks must observe the post-verification response. Lost
    # submissions pause at the PUT above, never during preflight.
    if os.getenv("TEST_MODE")=="final_pause":
        if job.get("verified"):
            pause()
            pr=read("github")
    elif os.getenv("TEST_MODE")!="lost" and job.get("phase")=="Checking GitHub":
        pause()
if any("associatedPullRequests" in arg for arg in args):
    pr["baseRef"]=dict(target=pr.get("baseRef",{}).get("target"), name=pr["baseRefName"],repository=dict(defaultBranchRef=dict(name="main")),
        open=dict(nodes=[],pageInfo=dict(hasNextPage=False)),recent=dict(nodes=[]))
    if (home/"outgoing-release").exists():
        _, feature, main = read("endpoints")
        pr["baseRef"]["open"]["nodes"].append(dict(url="https://github.com/example/repo/pull/4",
            state="OPEN", headRefName="main", headRefOid=main, baseRefName="release",
            baseRefOid=feature, isCrossRepository=False))
if "--input" in args:
    assert args==["api","--hostname","github.com","graphql","--input","-"]
    query=json.load(sys.stdin)["query"]
    assert "pullRequest(number:3)" in query
    if (home/"mixed-batch").exists():
        assert "pullRequest(number:4)" in query
        with (home/"batches").open("a") as log: print("batch", file=log)
        sibling = dict(pr, url=pr["url"][:-1]+"4", number=4)
        # Even an apparently usable result is tainted by a scoped error.
        print(json.dumps(dict(data=dict(r0=dict(result=pr), r1=dict(result=sibling)),
            errors=[dict(message="lookup failed", path=["r1","result","commits"])])))
        sys.exit(1)
    if (home/"old-base").exists():
        pr["baseRefOid"]="0"*40
    if "potentialMergeCommit" not in query:
        pr.pop("potentialMergeCommit", None)
    reply(dict(data=dict(r0=dict(result=pr))))
assert args[:2]==["api","graphql"]
reply(dict(data=dict(repository=dict(pullRequest=pr))))
"""

CODEX = r"""
import time
assert not any(k.startswith(("REX_","CODEX_THREAD","GIT_","GH_","GITHUB_","SSH_")) for k in os.environ)
mode=os.getenv("TEST_MODE")
if args[0]=="sandbox":
    assert args[1:]==["-P",":workspace","--","echo","test"]
    assert not Path("from-review").exists()
    if mode=="writer_change":
        (home/"writers").write_text((home/"after").read_text())
        sessions=read("sessions")
        sessions[0]["panes"][0]["terminal"]="dir"
        put("sessions",sessions)
    if mode=="rerun_error":
        print("private info", file=sys.stderr)
        print("FileNotFoundError: [Errno 2] No such file or directory: 'cargo'", file=sys.stderr)
    if mode=="unknown_dependency":
        print("ModuleNotFoundError: No module named 'private_dependency'", file=sys.stderr)
        sys.exit(1)
    if mode=="missing_binary":
        print("Traceback (most recent call last):", file=sys.stderr)
        print('  File "/private/tests/rex-native-secret.py", line 22, in test_private', file=sys.stderr)
        print('  File "/private/tests/rex-native-reviews.py", line 545, in test_private', file=sys.stderr)
        print("FileNotFoundError: [Errno 2] No such file or directory: PosixPath('/private/target/debug/rex-tools')", file=sys.stderr)
        print("=" * 70, file=sys.stderr)
        print("subprocess.TimeoutExpired: private info", file=sys.stderr)
        sys.exit(1)
    if mode=="assertion":
        print("AssertionError: private info", file=sys.stderr)
        sys.exit(1)
    if mode=="supervisor_timeout":
        print("subprocess.TimeoutExpired: private info", file=sys.stderr)
        sys.exit(1)
    if mode=="missing_pyte":
        print("ModuleNotFoundError: No module named 'pyte'", file=sys.stderr)
        sys.exit(1)
    if mode=="cargo":
        import shutil
        assert shutil.which("cargo")==os.environ["EXPECTED_CARGO"]
    sys.exit(int(mode=="rerun_error"))
assert args[0:2]==["--no-daemon","exec"]
assert "fork" in args and "--ignore-user-config" in args and "hooks" in args
assert args[args.index("--model")+1]=="gpt-6.2-sol"
assert args[args.index("--effort")+1]=="medium"
assert "multi_agent" in args and "multi_agent_v2" in args and "memories" in args
assert str(Path.cwd())==str(Path(args[args.index("-C")+1]).resolve())
if "read-only" in args:
    from uuid import uuid4
    assert args[-2]==read("fork")
    ctx=json.loads(Path("../discussion.json").read_text())
    assert ctx["evidence"]=="See regression test"
    decision=os.environ["REPLY"]
    if decision=="offline": sys.exit(1)
    if decision=="stale":
        put("github", dict(read("github"), headRefOid="e"*40))
        decision="withdraw"
    answer=dict(decision=decision,reason="Reason for "+decision,upgrade=None)
    if decision=="upgrade":
        answer["upgrade"]=dict(defect="data lost",impact="lost edits",why_blocking="Refreshing permanently destroys drafts",basis="diff",evidence="new refresh",rule="retain edits",reproduction="refresh",
            expected="kept",observed="discarded",nearby="empty passed",overlap="save passed",
            transition="refresh failed",siblings="list passed",gaps="remote untested")
        variant=os.getenv("UPGRADE")
        if variant=="blank": answer["reason"]="  "
        if variant=="long": answer["upgrade"]["nearby"]="界"*2800
        if variant=="severity": del answer["upgrade"]["why_blocking"]
        if variant=="missing": del answer["upgrade"]["rule"]
        if variant=="absent": answer["upgrade"]=None
        if variant=="excess": answer["reason"]="界"*2731
    print(json.dumps(dict(type="thread.started",thread_id=str(uuid4()))))
    print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text=json.dumps(answer)))))
    reply(dict(type="turn.completed"))
assert "verification_blocker" in json.loads(Path(args[args.index("--output-schema")+1]).read_text())["required"]
assert "entire diff independently before history" in args[-1]
assert "sibling paths, overlapping signals" in args[-1]
assert "all supported blockers together" in args[-1]
assert "explicit acceptance criterion" in args[-1] and "Compare the same case with the base" in args[-1]
assert "pre-existing bugs" in args[-1] and "architecture improvements" in args[-1]
assert "Reserve blocking for actionable defects" in args[-1]
assert "You may approve without running tests" in args[-1]
assert "Only run a test or linter for a specific defect" in args[-1]
assert "Run each required test" not in args[-1]
assert "commands" not in json.loads(Path(args[args.index("--output-schema")+1]).read_text())["required"]
if mode=="resolution":
    base,head,advanced=read("endpoints")
    assert base in args[-1] and head in args[-1]
else:
    pr=read("github")
    assert (pr["baseRef"]["target"]["oid"] if "baseRef" in pr else pr["baseRefOid"]) in args[-1] and pr["headRefOid"] in args[-1]
if mode=="continuity":
    assert "cat ../handoff.txt" in args[-1] and "bad checkout" not in args[-1]
    assert "bad checkout" in Path("../handoff.txt").read_text()
    assert "old pane" in Path("../history.txt").read_text()
    assert "other repo" not in Path("../history.txt").read_text()
if mode=="fork_error":
    print("private info",file=sys.stderr)
    print("error: unexpected argument '--bad'",file=sys.stderr)
    sys.exit(2)
Path("from-review").touch()
def send(kind,**data):
    print(json.dumps(dict(type=kind,**data)),flush=True)
thread=read("fork")
send("thread.started",thread_id=thread)
if mode=="pause": time.sleep(10)
if mode in ("concurrent","resolution"):
    pr=read("github")
    pr.update(baseRefOid=advanced if mode=="resolution" else "e"*40,mergeable="CONFLICTING",mergeStateStatus="DIRTY")
    if "baseRef" in pr:
        pr["baseRef"]["target"]["oid"]=pr["baseRefOid"]
    put("github",pr)
if mode in ("changes_unknown", "approved_unknown"):
    pr=read("github")
    pr["mergeStateStatus"]="UNKNOWN"
    put("github",pr)
    if mode=="changes_unknown":
        mode="changes"
if mode=="change":
    pr=read("github")
    pr["baseRefOid"]="e"*40
    put("github",pr)
if mode=="unknown_exit":
    send("item.completed",item=dict(type="command_execution",command="echo test",exit_code=None))
result=dict(summary="Review summary",verification_blocker="",tests="",
            blocking=["Broken"] if mode in ("changes","contradiction") else [],
            suggestions=["Small issue", "Another issue"] if mode=="changes" else [],resolved="",decisions="",approve=mode!="changes",passed=True)
if mode and mode.startswith("advance_"):
    pr["baseRef"]["target"]["oid"]="8"*40
    if mode=="advance_head":
        pr["headRefOid"]=pr["headRef"]["target"]["oid"]="9"*40
    if mode=="advance_target": pr["baseRefName"]="other"
    if mode!="advance_approved": result["blocking"]=["Broken"]
    put("github",pr)
if mode=="changes":
    assert "observations" in json.loads(Path(args[args.index("--output-schema")+1]).read_text())["required"]
    result["observations"]=dict(scope="picker", exclusions="", invariants="", combinations="CI + review",
        transitions="pending to failed", evidence="echo test", gaps="Home", rechecks=[])
if mode in ("blocking_only","no_severity"):
    result.update(blocking=["Broken"],approve=False)
if mode=="retry_only":
    result.update(suggestions=["[rerun] After rebase during a rerun, confirm again after green. Avoid the extra confirmation."])
if mode=="scope101":
    result.update(blocking=["Cancellation hides an unresolved merge on the same head"],
                  suggestions=["[cache-architecture] Optional redesign of the shared cache"])
if mode=="optional":
    result.update(suggestions=["[cache-tidy] $(touch from-review)", "[style-choice] preference"])
if mode=="escalate":
    result.update(decisions="LEAD: Product decision needed")
if mode in ("timeout","mixed","false_pass"):
    result["verification_blocker"]="gwt timed out twice in advanced creation, launch/reuse and lead creation"
    if mode!="false_pass":
        for attempt in range(2):
            send("item.completed",item=dict(type="command_execution",command="echo test",exit_code=1))
        result.update(summary="No blocking implementation defect",approve=False,passed=False,
                      tests="Home, usage and Lua passed. Project suite timed out.")
    if mode=="mixed":
        result.update(summary="Regression",blocking=["Wrong checkout at launch"])
if mode in ("failed_only","unknown_exit"): result.update(approve=False,passed=False,tests="echo test failed")
if mode=="rejected": result["approve"]=False
if mode and mode.startswith("probe_"):
    # Valid shell. The apostrophe belongs to the heredoc, not the shell.
    probe="cat <<'EOF'\npicker's output\nEOF"
    send("item.completed",item=dict(type="command_execution",command=probe,exit_code=0))
    result["tests"]="Narrow reproduction ruled out the suspected bug"
    if mode=="probe_blocker": result["blocking"]=["Reopened PR hidden"]
    if mode=="probe_failed":
        result["verification_blocker"]="Reproduction inconclusive"
        send("item.completed",item=dict(type="command_execution",command="echo test",exit_code=1))
if mode=="invalid": result["approve"]=1
if mode in ("items","last_gap","first_gap","trace_gap"):
    result.update(blocking=["First\nwrapped", "Second"], suggestions=["Optional"])
schema=json.loads(Path(args[args.index("--output-schema")+1]).read_text())
assert {"trace","existing"} <= set(schema["required"])
assert "transition" in schema["properties"]["blocking"]["items"]["required"]
result.update(trace=None,existing="")
if mode in ("items","traced","last_gap"):
    if "observations" in schema["required"]:
        result["observations"]=dict(scope="initial",exclusions="",invariants="",combinations="",
                                    transitions="",evidence="",gaps="",rechecks=[])
    result.update(trace=dict(producers="refresh", stored_state="cache", consumers="list and badge"),
                  existing="Older display glitch")
result["blocking"]=[dict(defect=text, impact="lost warning", why_blocking="Merge ready invites a duplicate submission", basis="diff", evidence="new overlay", rule=f"rule {i}", reproduction="open list", expected="visible",
                         observed="missing", nearby="empty list passed", overlap="failed CI passed",
                         transition="cancel failed", siblings="badge passed", gaps="remote unverified")
                    for i,text in enumerate(result["blocking"],1)]
if mode=="no_severity": result["blocking"]=[dict(result["blocking"][0],why_blocking=" ")]
if mode=="first_gap":
    del result["blocking"][0]["rule"]
    result["verification_blocker"]="prior timeout"
if mode=="trace_gap": result["trace"]=dict(producers="refresh")
if mode=="gap":
    result["blocking"]=[dict.fromkeys(schema["properties"]["blocking"]["items"]["required"]," ")]
if mode=="partial_trace":
    result.update(trace=dict(producers="refresh"),verification_blocker="suite timed out twice",
                  tests="smoke passed before timeout")
if mode in ("incomplete_only","last_gap"):
    incomplete=dict(defect="Data loss",impact="lost work",why_blocking="No backup survives",basis="diff",evidence="new editor",rule="keep edits",reproduction="save and reopen",
        expected="saved",observed="empty",nearby="rename",overlap="sync",transition="reopen",
        siblings="list",gaps=" ")
    result["blocking"][-1:]=[incomplete]
if mode=="bad_basis":
    result["blocking"]=[dict(defect="Rewrite the cache",impact="",basis="diff",evidence="")]
send("item.completed",item=dict(type="agent_message",text=json.dumps(result)))
send("turn.completed")
"""


class Reviews(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.put("fork", str(uuid4()))
        self.fake("gh", GH)
        # Mergeability may read local Git evidence before a blocked review.
        # Only disposable checkout commands count as reviewer work.
        self.shell("git", """
case " $* " in
  *" remote get-url "*|*" merge-tree "*|*" cat-file "*) exit 1 ;;
esac
echo "git $*" >> "$HOME/checkouts"
""")
        self.fake("codex", CODEX)
        self.index = self.projects / "index.json"
        (self.projects / "p").mkdir()
        self.plan = [["echo", "test"]]
        self.put(self.projects / "review-tests.json", {"example/repo": self.plan})
        self.agent = dict(thread=self.thread, block=self.pane["id"], revision="saved")
        self.lead = dict(
            id="lead",
            name="lead",
            lead=True,
            root=str(self.home),
            window=self.here["window_id"],
            main_agent=self.agent,
        )
        self.owner = dict(
            id="owner", name="owner", lead=False, root=str(self.home), window="window:writer"
        )
        self.job = dict(
            id=KEY,
            project="p",
            sid=self.here["session_id"],
            lead="lead",
            role=None,
            agent=self.agent,
            window=self.here["window_id"],
            pid=7,
            owners=["owner"],
            url=URL,
            head=HEAD,
            base="main",
            base_oid=BASE,
            merge=True,
            required=self.plan,
            expires=time.time() + 3600,
            state="Starting",
        )
        self.p = dict(
            id="p",
            sid=self.here["session_id"],
            name="Project",
            repo=str(self.home),
            tasks=[self.lead, self.owner],
            events=[],
            reviews={KEY: self.job},
        )
        self.pr = dict(
            url=URL,
            number=3,
            state="OPEN",
            title="Feature",
            headRefOid=HEAD,
            baseRefName="main",
            baseRefOid=BASE,
            isDraft=False,
            mergeStateStatus="CLEAN",
            reviewDecision=None,
            reviewRequests=dict(totalCount=0),
            latestReviews=dict(totalCount=0, nodes=[]),
            commits=dict(nodes=[dict(commit=dict(oid=HEAD, statusCheckRollup=dict(state="SUCCESS")))]),
        )
        self.put("github", self.pr)
        self.save()

    def save(self):
        self.put(self.index, {"p": self.p})

    def current(self):
        return self.read(self.index)["p"]["reviews"][KEY]

    def start(self, mode=""):
        with (self.projects / "lock").open("a") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            process = subprocess.Popen(
                [BIN, "supervisor", "p", KEY],
                env=dict(self.env, TEST_MODE=mode),
                cwd=self.home,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            self.addCleanup(self.finish, process)
            self.job["worker"] = process.pid
            self.save()
        return process

    def finish(self, process):
        if process.poll() is None:
            process.kill()
        process.communicate(timeout=5)

    def complete(self, process):
        out, err = process.communicate(timeout=25)
        self.assertEqual(process.returncode, 0, (out, err, self.current()))
        return self.current()

    def worker(self, mode=""):
        return self.complete(self.start(mode))

    def no_merge(self):
        self.assertFalse((self.home / "merges").exists())

    def configure(self, **settings):
        self.put(self.projects / "repositories.json", {"example/repo": settings})
        self.job["settings"] = settings

    def claude(self):
        self.configure(provider="claude", model="opus", workflow="graphite")
        self.shell("git", 'echo "diff --git a/example b/example"')
        self.fake("claude", """
assert "--safe-mode" in args and "--strict-mcp-config" in args
assert args[args.index("--tools")+1]==""
assert args[args.index("--model")+1]=="opus"
prompt=sys.stdin.read()
pr=read("github")
assert pr["headRefOid"] in prompt and pr["baseRefOid"] in prompt and "diff --git" in prompt
if "Discussion:" in prompt:
    from uuid import uuid4
    assert "See regression test" in prompt
    reply(dict(type="result",subtype="success",is_error=False,session_id=str(uuid4()),
               structured_output=dict(decision="maintain", reason="Still broken")))
assert "entire diff independently before history" in prompt
assert Path.cwd().name=="claude"
assert "You may approve without running tests" in prompt
report=dict(summary="Claude report", verification_blocker="", blocking=["Broken"] if os.getenv("TEST_MODE")=="changes" else [],
            suggestions=[], decisions="", resolved="", tests="", passed=True,approve=True)
report.update(trace=None,existing="")
report["blocking"]=[dict(defect=text,impact="data loss",why_blocking="Deleted data cannot be recovered",basis="diff",evidence="delete change",rule="preserve data",reproduction="inspect delete",expected="kept",
    observed="lost",nearby="empty input",overlap="no concurrent signal",transition="delete",
    siblings="one view",gaps="static inspection only") for text in report["blocking"]]
if os.getenv("TEST_MODE")=="changes":
    report["blocking"].append(dict(report["blocking"][0], siblings=" "))
if os.getenv("TEST_MODE")=="incomplete_only":
    report.update(blocking=[dict(defect="lost edit", reproduction="save and reopen")],
                  verification_blocker="static analysis only")
reply(dict(type="result",subtype="success",is_error=False,session_id=read("fork"),structured_output=report))
""")

    def claude_patch(self, contents):
        self.claude()
        repo, git, publish = self.real_repo()
        (repo / "example").write_bytes(contents)
        git("add", "example")
        git("commit", "-m", "fixture")
        publish()
        self.job.update(merge=False, required=[])
        return self.worker()

    def test_claude_text_with_binary_label(self):
        job = self.claude_patch("Binary files are unsupported. \ufffd\n".encode())
        self.assertEqual(job.get("thread"), self.read("fork"), job)
        self.no_merge()

    def test_claude_rejects_binary_patch(self):
        job = self.claude_patch(b"binary\0data")
        self.assertIn("requires a complete text diff", job["error"])
        self.assertNotIn("thread", job)
        self.no_merge()

    def test_claude_rejects_invalid_utf8(self):
        job = self.claude_patch(b"text\xff\n")
        self.assertIn("requires a complete text diff", job["error"])
        self.assertNotIn("thread", job)
        self.no_merge()

    def test_claude_review_uses_only_supervisor_evidence(self):
        self.claude()
        self.invoke("settings", "--init")
        self.put(self.projects / "repositories.json", {})
        job = self.worker()
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["thread"], self.read("fork"))
        self.assertNotIn("commands", job)
        self.assertEqual(job["verification"], "echo test (exit 0)")

    def test_claude_cannot_approve_failed_tests(self):
        self.claude()
        job = self.worker("rerun_error")
        self.assertEqual(job["review_outcome"], "Approved")
        self.assertIn("exit 1", job["verification"])
        self.no_merge()

    def test_claude_incomplete_coverage_blocks_before_local_checks(self):
        self.claude()
        job = self.worker("incomplete_only")
        self.assertEqual(job["state"], "Unverified checks")
        self.assertEqual(job["tests"], "")
        self.assertNotIn("verification", job)
        self.assertEqual(job["verification_blocker"], "static analysis only")
        self.assertIn("save and reopen", self.invoke("project","reviews",KEY))
        self.no_merge()

    def test_claude_reports_dependent_blockers(self):
        self.claude()
        self.job.update(base="parent", merge=False, required=[])
        self.put("github", dict(self.pr, baseRefName="parent"))
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested", job)
        self.assertIn("owner", job["feedback"])
        self.assertIn("siblings", job["coverage"]["diagnostics"])
        self.assertFalse(job["passed"])
        self.no_merge()

    def test_graphite_stale_parent_blocks_review(self):
        self.configure(workflow="graphite")
        self.job.update(base="parent", merge=False, required=[])
        self.put("github", dict(self.pr, baseRefName="parent"))
        self.shell("git", 'case "$*" in *--is-ancestor*) exit 1;; esac')
        self.assertIn("Restack", self.worker()["error"])
        self.no_merge()

    def test_policy_change_cannot_reuse_existing_grant(self):
        self.put(self.projects / "repositories.json", {"example/repo": {"provider":"claude"}})
        self.assertIn("settings changed", self.worker()["error"])
        self.no_merge()

    def automatic(self, limit=6):
        self.owner_thread = str(uuid4())
        self.owner["main_agent"] = dict(thread=self.owner_thread, block="block:owner")
        self.job.update(recipients=dict(owner=self.owner_thread),
                        auto=dict(round=1, limit=limit, seen=[HEAD], step="Running",
                                  until=time.time()+3600, poll=0, attempts=0))

    def expire_batch(self):
        (self.home/".cache/rex-attention/graphql/retry-after").unlink(missing_ok=True)
        # Advance the shared cache clock past the minute TTL.
        for path in (self.home/".cache/rex-attention/graphql").glob("?"*64):
            os.utime(path, (1,1))

    def resume_until(self, condition):
        self.expire_batch()
        process = subprocess.Popen([BIN, "daemon", "p"], env=self.env, cwd=self.home)
        self.addCleanup(self.finish, process)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            jobs = list(self.read(self.index)["p"]["reviews"].values())
            if condition(jobs):
                self.finish(process)
                return jobs
            time.sleep(0.05)
        self.fail(jobs)

    def discussion(self, auto=True, mode="changes"):
        self.automatic()
        if not auto:
            del self.job["auto"]
            self.job["merge"] = False
        self.owner["repo"] = str(self.home)
        job = self.worker(mode)
        job["feedback"]["owner"]["state"] = "verified received"
        self.p["reviews"][KEY] = job
        self.save()
        self.invoke("project", "discuss", KEY, "B1", "disagree", "wrong pane", ok=False)
        self.owner_pane()

    def owner_pane(self):
        self.original_writers = (self.home/"writers").read_text()
        (self.home/"writers").write_text("")
        self.add_writer(self.owner_thread)
        self.put(self.codex/"session_index.jsonl", dict(id=self.owner_thread, thread_name="Task"))
        self.env["REX_BLOCK"] = "block:owner"
        self.put("identity", dict(self.here, block_id="block:owner", window_id="window:writer"))
        pane = dict(self.pane, id="block:owner", block_id="block:owner",
                    window="window:writer", window_id="window:writer")
        self.put("sessions", [dict(self.sessions[0], panes=[pane])])
        path = self.projects/"p/daemon.fifo"
        if not path.exists():
            os.mkfifo(path)
        self.addCleanup(os.close, os.open(path, os.O_RDWR | os.O_NONBLOCK))

    def test_backlog_approved_and_merged(self):
        for merge in (False, True):
            self.job["merge"] = merge
            job = self.worker("optional")
            self.assertIn(job["state"], ("Passed", "Merged"), job)
            report = self.invoke("project", "reviews", KEY)
            self.assertIn("rex-project review-plan", report)
            self.assertIn("reproduction, impact and acceptance criteria", report)
            self.assertNotIn("review-ready", report)
            self.assertEqual(job["feedback"]["owner"]["state"], "pending")
            self.assertEqual(len(self.read(self.index)["p"]["tasks"]), 2)
            self.invoke("project", "review-plan", KEY, "S1", "defer", "wrong pane", ok=False)

    def test_backlog_replacement_owner(self):
        self.job["merge"] = False
        self.automatic()
        del self.job["auto"]
        prior = self.worker("optional")
        prior.update(id="prior", head="d"*40)
        prior["feedback"]["owner"].update(state="verified received", delivery_id="original")
        self.p["reviews"] = dict(prior=prior)
        self.automatic()
        del self.job["auto"]
        self.p["reviews"][KEY] = self.job
        self.put("fork", str(uuid4()))
        job = self.worker("optional")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("rex-project review-plan " + KEY, report)
        self.assertEqual(job["feedback"]["owner"]["thread"], self.owner_thread)
        self.assertNotIn("delivery_id", job["feedback"]["owner"])
        self.assertEqual(self.read(self.index)["p"]["reviews"]["prior"]["feedback"], prior["feedback"])

    def test_backlog_successor_planning_authority(self):
        self.discussion()
        original = self.current()
        self.assertEqual(original["auto"]["step"], "Fix")
        old_thread = str(uuid4())
        original.update(id="prior", recipients=dict(owner=old_thread))
        original["feedback"]["owner"].update(thread=old_thread, delivery_id="original")
        successor = dict(id=KEY, project="p", sid=self.p["sid"], url=URL, state="Passed",
                         owners=["owner"], recipients=dict(owner=self.owner_thread),
                         feedback=dict(owner=dict(thread=self.owner_thread, state="pending")))
        self.p["reviews"] = dict(prior=original)
        cmd = ("project", "review-plan", "prior", "S1", "new", "follow-up", "Repro, impact, expected")
        for change in (None, dict(url=URL+"1"), dict(owners=[]), dict(sid="other"),
                       dict(recipients=dict(owner=old_thread)), dict(state="Cancelled")):
            if change is not None:
                self.p["reviews"][KEY] = dict(successor, **change)
            self.save()
            self.invoke(*cmd, ok=False)
        self.p["reviews"][KEY] = successor
        self.save()
        result = self.invoke(*cmd)
        self.assertEqual(result, self.invoke(*cmd))
        data = self.read(self.index)["p"]
        self.assertEqual(len(data["tasks"]), 3)
        self.assertIn("prior · S1", data["tasks"][-1]["prompt"])
        self.assertEqual(data["reviews"]["prior"]["feedback"], original["feedback"])
        self.invoke("project", "discuss", "prior", "B1", "accept", "old", ok=False)
        self.invoke("project", "review-ready", "prior", "e"*40, ok=False)
        self.assertEqual(self.read(self.index)["p"]["reviews"]["prior"]["auto"], original["auto"])

    def test_backlog_scope_101(self):
        job = self.worker("scope101")
        self.assertEqual(job["state"], "Changes requested")
        self.assertIn("Cancellation", job["blocking"])
        self.assertIn("why blocking · Merge ready invites a duplicate submission", job["blocking"])
        self.assertNotIn("redesign", job["blocking"])
        self.assertIn("redesign", job["suggestions"])
        self.no_merge()

    def test_deferral_evidence_required(self):
        self.automatic()
        job = self.worker("no_severity")
        self.assertEqual(job["state"], "Unverified checks")
        self.assertIn("why_blocking", job["coverage"]["diagnostics"])
        self.assertIn("Stopped", job["auto"]["step"])
        self.no_merge()

    def test_recoverable_rerun_auto(self):
        self.automatic()
        job = self.worker("retry_only")
        self.assertEqual(job["state"], "Merged")
        self.assertEqual(job["auto"]["step"], "Merged")
        self.assertEqual(job["auto"]["round"], 1)
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.assertEqual(job["backlog"]["S1"]["identity"], "tag:rerun")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("extra confirmation", report)
        self.assertIn("rex-project review-plan", report)
        self.assertNotIn("review-ready", report)

    def test_backlog_unsupported_blocker(self):
        job = self.worker("bad_basis")
        self.no_merge()
        self.assertEqual(job["state"], "Unverified checks")
        self.assertIn("impact", job["coverage"]["diagnostics"])
        self.assertNotIn("feedback", job)

    def test_backlog_lead_decision(self):
        job = self.worker("escalate")
        self.no_merge()
        self.assertEqual(job["feedback"]["@lead"]["state"], "pending")
        self.assertIn("Product decision", self.invoke("project", "reviews", KEY))

    def test_backlog_merged_retry_and_deferral(self):
        self.discussion(mode="optional")
        self.assertEqual(self.current()["state"], "Merged")
        cmd = ("project", "review-plan", KEY)
        details = "Reproduce by opening twice. Duplicate rows. Expect one."
        result = self.invoke(*cmd, "S1", "new", "cache-tidy", details)
        self.assertEqual(result, self.invoke(*cmd, "S1", "new", "retry", details))
        self.invoke(*cmd, "S2", "defer", "preference only")
        self.invoke(*cmd, "S2", "new", "ignored", details)
        tasks = self.read(self.index)["p"]["tasks"]
        self.assertEqual(len(tasks), 3)
        plan = tasks[-1]
        self.assertIn(plan["id"], result)
        self.assertNotIn("root", plan)
        self.assertIn(URL, plan["prompt"])
        self.assertIn(KEY + " · S1", plan["prompt"])
        self.assertNotIn("touch", plan["prompt"])
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("deferred · preference only", report)
        self.assertIn(plan["id"], report)
        self.assertNotIn("rex-project review-plan", report)
        self.assertEqual(self.current()["state"], "Merged")

    def test_backlog_mixed_extend_and_link(self):
        self.discussion()
        data = self.read(self.index)
        data["p"]["tasks"].append(dict(id="plan", name="existing", repo=str(self.home),
                                       prompt="Retain this scope"))
        self.put(self.index, data)
        cmd = ("project", "review-plan", KEY)
        self.invoke(*cmd, "B1", "defer", "skip", ok=False)
        self.invoke(*cmd, "S1", "extend", "owner", "wrong task", ok=False)
        self.invoke(*cmd, "S1", "extend", "existing", "second case")
        self.invoke(*cmd, "S2", "link", "existing")
        plan = self.read(self.index)["p"]["tasks"][-1]
        self.assertTrue(plan["prompt"].startswith("Retain this scope"))
        self.assertIn("second case", plan["prompt"])
        self.assertEqual(self.current()["auto"]["step"], "Fix")
        self.assertIn("Broken | impact · lost warning | basis · diff | evidence · new overlay", self.current()["blocking"])
        self.assertEqual(self.current()["backlog"]["S2"]["decision"]["task"], plan["id"])

    def discuss(self, decision, finding="B1", action="disagree", ok=True):
        self.env["REPLY"] = decision
        return self.invoke("project", "discuss", KEY, finding, action, "See regression test", ok=ok)

    def test_owner_ack_continues_unsent_auto_fix(self):
        self.discussion()
        job = self.current()
        # Acknowledgment ends the delivery wait even after its stall cutoff.
        job["observe_after"] = time.time()-601
        fixed = "d" * 40
        self.pr["headRefOid"] = fixed
        self.pr["commits"]["nodes"][0]["commit"]["oid"] = fixed
        self.put("github", self.pr)
        for state in ["pending", "receipt unavailable"]:
            with self.subTest(state=state):
                entry = job["feedback"]["owner"]
                entry["state"] = state
                if state != "pending":
                    entry["delivery_id"] = "original"
                self.p["reviews"][KEY] = job
                self.save()
                self.invoke("project", "review-ready", KEY, fixed, ok=False)
                self.invoke("project", "ack-review", KEY)
                (waiting,) = self.resume_until(lambda jobs: jobs[0]["auto"]["attempts"] > 0
                                               or jobs[0]["auto"]["step"] != "Fix")
                self.assertEqual(waiting["auto"]["step"], "Fix")
                report = self.invoke("project", "reviews", KEY)
                self.assertIn("waiting for fix", report)
                self.assertIn("Owner fix", report)
                self.assertNotIn("Daemon check delivery", report)
                for invalid in [HEAD, fixed[:7], "e"*40]:
                    self.invoke("project", "review-ready", KEY, invalid, ok=False)
                self.invoke("project", "review-ready", KEY, fixed)
                saved = self.current()
                self.assertEqual(saved["feedback"]["owner"], dict(entry, decision="acknowledged"))
                self.assertEqual(saved["auto"]["step"], dict(Check=fixed))
                self.invoke("project", "review-ready", KEY, fixed, ok=False)
                self.no_merge()

    def test_owner_ack_separate_from_delivery(self):
        self.discussion(auto=False)
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("verified received · awaiting acknowledgment", report)
        self.invoke("project", "dismiss-review", KEY, ok=False)
        self.invoke("project", "ack-review", KEY)
        entry = self.current()["feedback"]["owner"]
        self.assertEqual(entry["decision"], "acknowledged")
        self.assertEqual(entry["state"], "verified received")
        self.invoke("project", "ack-review", KEY, ok=False)
        self.no_merge()

    def test_dismiss_from_retained_main_only(self):
        self.automatic()
        self.worker("changes")
        self.env["REX_BLOCK"] = self.pane["id"]
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        side = str(uuid4())
        self.add_writer(side, thread_source="tui_side_chat", attached_thread=True,
                        forked_from_id=self.thread)
        for title, caller in [("dir", self.thread), ("Task | dir", side), ("Task | dir", "")]:
            self.pane["terminal"] = title
            self.put("sessions", self.sessions)
            self.env["CODEX_THREAD_ID"] = caller
            self.invoke("project", "dismiss-review", KEY, ok=False)
            self.assertNotIn("decision", self.current()["feedback"]["owner"])
        self.env["CODEX_THREAD_ID"] = self.thread
        self.invoke("project", "dismiss-review", KEY)
        self.assertEqual(self.current()["auto"]["step"], "Cancelled")
        self.no_merge()

    def test_lead_dismissal_is_not_approval(self):
        self.automatic()
        job = self.worker("changes")
        self.invoke("project", "ack-review", KEY, ok=False)
        self.invoke("project", "dismiss-review", KEY, ok=False)
        self.env["REX_BLOCK"] = self.pane["id"]
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.invoke("project", "dismiss-review", KEY)
        current = self.current()
        self.assertEqual(current["feedback"]["owner"]["decision"], "dismissed")
        self.assertEqual(current["state"], job["state"])
        self.assertEqual(current["merge_outcome"], "Blocked")
        self.assertEqual(current["auto"]["step"], "Cancelled")
        self.no_merge()

    def test_discussion_retires_alert_after_direct_read(self):
        self.discussion()
        job = self.current()
        job["feedback"]["owner"]["state"] = "pending"
        job["feedback"]["@blocked"] = dict(state="verified received", delivery_id="prior")
        self.p["reviews"][KEY] = job
        self.save()
        self.discuss("withdraw")
        feedback = self.current()["feedback"]
        self.assertEqual(feedback["owner"]["decision"], "acknowledged")
        self.assertTrue(feedback["@blocked"]["closed"])
        self.assertEqual(feedback["@blocked"]["delivery_id"], "prior")
        self.no_merge()

    def test_discussion_same_revision_requires_fresh_review(self):
        self.discussion()
        self.assertIn("Reviewer · respond", self.discuss("respond", action="clarify"))
        self.invoke("project","review-ready",KEY,HEAD,ok=False)
        self.assertIn("B1 · optional", self.discuss("downgrade", action="alternative"))
        self.assertTrue(self.current()["blocking"].startswith("Broken |"))
        self.assertIn("B1", self.current()["backlog"])
        self.assertIn("Broken | impact · lost warning | basis · diff | evidence · new overlay", self.current()["blocking"])
        self.assertEqual(self.current()["state"], "Changes requested")
        handoff = self.invoke("project","reviews","--pr","3","--handoff")
        for phrase in ["See regression test", "Reviewer · downgrade", "Reason for respond",
                       f"{KEY}/B1 · suggestion", "pending to failed"]:
            self.assertIn(phrase, handoff)
        self.invoke("project","review-ready",KEY,HEAD)
        self.invoke("project","review-ready",KEY,HEAD,ok=False)
        self.no_merge()
        (self.home/"writers").write_text(self.original_writers)
        self.put(self.codex/"session_index.jsonl", dict(id=self.thread, thread_name="Task"))
        self.put("sessions", self.sessions)
        self.put("fork", str(uuid4()))
        first, second = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(second["head"], HEAD)
        self.assertEqual(second["auto"]["round"], 2)
        self.assertNotEqual(first["thread"], second["thread"])
        self.assertTrue(second["verified"])
        self.assertNotIn("discussion", second)

    def test_trace_gap_preserves_independent_obstacles(self):
        job = self.worker("partial_trace")
        report = self.invoke("project","reviews",KEY)
        for text in ("suite timed out twice", "smoke passed before timeout", "Review summary",
                     "stored_state", "refresh"):
            self.assertIn(text, report)
        self.assertEqual(job["verification_blocker"], "suite timed out twice")
        self.assertEqual(job["state"], "Unverified checks")
        self.assertFalse(job["approve"])
        self.no_merge()

    def test_incomplete_only_requires_lead_review(self):
        self.automatic()
        job = self.worker("incomplete_only")
        report = self.invoke("project","reviews",KEY)
        self.assertIn("save and reopen", report)
        self.assertIn("Unverified evidence", report)
        self.assertIn("gaps", report)
        self.assertNotIn("B1 ·", report)
        self.assertEqual(job["state"], "Unverified checks")
        self.assertFalse(job["passed"])
        self.assertFalse(job["approve"])
        self.assertTrue(job["unverified"])
        self.assertIn("Stopped", job["auto"]["step"])
        self.assertEqual(list(job["feedback"]), ["@lead"])
        self.assertEqual(job["finding_items"]["blocking"], [])
        self.assertIn("save and reopen", self.invoke("project","reviews","--pr","3","--handoff"))
        self.no_merge()

    def test_incomplete_handoff_keeps_prior_actionable_review(self):
        prior = dict(self.job, id="prior", state="Changes requested", summary="earlier",
                     blocking="earlier blocker", merge=False)
        first = dict(self.worker("incomplete_only"), id="first")
        second = self.worker("partial_trace")
        command = ("project", "reviews", "--pr", "3", "--handoff")
        for earlier in (False, True):
            with self.subTest(earlier=earlier):
                jobs = self.p["reviews"] = {"prior": prior} if earlier else {}
                jobs["first"] = first
                jobs[KEY] = second
                jobs["retry"] = dict(self.job, id="retry", state="Cancelled")
                self.save()
                handoff = self.invoke(*command)
                self.assertEqual("earlier blocker" in handoff, earlier)
                self.assertEqual(handoff.count("save and reopen"), 1)
                self.assertIn("suite timed out twice", handoff)
                self.assertIn("smoke passed before timeout", handoff)
                self.assertIn("stored_state", handoff)
                self.assertIn("Unverified evidence", handoff)
                for source, text in [("first","save and reopen"), (KEY,"refresh")]:
                    row = next(line for line in handoff.splitlines() if text in line)
                    for token in (source, HEAD, BASE, "Unverified evidence"):
                        self.assertIn(token, row)
                self.assertEqual(handoff, self.invoke(*command))
        self.no_merge()

    def test_incomplete_evidence_survives_revision_until_explicit_recheck(self):
        mixed = dict(self.worker("last_gap"), id="mixed")
        obs = dict(scope="refresh", exclusions="", invariants="", combinations="",
                   transitions="", evidence="tests", gaps="", rechecks=[])
        newer = dict(self.job, id="next", head="c"*40, summary="later", state="Passed",
                     passed=True, observations=obs, merge=False)
        self.p["reviews"] = dict(mixed=mixed, other=dict(mixed, id="other", url=URL+"0",
            coverage=dict(diagnostics="other repo", unverified="unrelated evidence")), next=newer)
        self.save()
        command = ("project","reviews","--pr","3","--handoff")
        for text in (self.invoke(*command), self.invoke("project","reviews","next")):
            self.assertIn("mixed/B1 · open blocker", text)
            self.assertIn("1 open blockers", text)
            self.assertIn("mixed/coverage · Unverified evidence", text)
            self.assertIn("save and reopen", text)
            self.assertNotIn("unrelated evidence", text)
        obs["rechecks"] = [dict(finding="mixed/coverage", verified_fixed=True,
                                evidence="save and reopen preserves data")]
        newer.update(state="Unverified checks", unverified=True, passed=False)
        self.save()
        self.assertIn("mixed/coverage · Unverified evidence", self.invoke(*command))
        newer.update(state="Passed", unverified=False, passed=True)
        self.save()
        note = self.invoke(*command)
        self.assertIn("mixed/coverage · verified at last review", note)
        self.assertIn("mixed/B1 · open blocker", note)
        self.assertIn("save and reopen preserves data", note)
        self.assertNotIn("submitted blocker 2", note)
        full = self.invoke("project","reviews","--pr","3","--full")
        self.assertIn("submitted blocker 2", full)
        self.p["reviews"]["later"] = dict(newer, id="later", head="d"*40, observations=None)
        self.save()
        self.assertIn("mixed/coverage · Unverified evidence", self.invoke(*command))
        self.no_merge()

    def test_partial_coverage_keeps_valid_findings(self):
        for mode, kept, missing in [
            ("last_gap", ["rule 1"], "blocker 2"),
            ("first_gap", ["rule 2"], "blocker 1"),
            ("trace_gap", ["rule 1", "rule 2"], "trace"),
        ]:
            with self.subTest(mode=mode):
                job = self.worker(mode)
                self.assertEqual(job["state"], "Changes requested", job.get("error"))
                self.assertFalse(job["approve"])
                self.assertFalse(job["passed"])
                self.assertEqual(job["feedback"]["owner"]["state"], "pending")
                self.assertIn(missing, job["coverage"]["diagnostics"])
                if mode=="last_gap":
                    self.assertIn("save and reopen", job["coverage"]["unverified"])
                    self.assertNotIn("save and reopen", job["blocking"])
                if mode=="last_gap" and "observations" in job:
                    self.assertIn("submitted blocker 2", job["observations"]["gaps"])
                if mode=="first_gap":
                    self.assertIn("prior timeout", job["verification_blocker"])
                self.assertEqual(len(job["finding_items"]["blocking"]), len(kept))
                report = self.invoke("project", "reviews", KEY)
                for i, rule in enumerate(kept, 1):
                    self.assertEqual(job["coverage"]["blockers"][f"B{i}"]["rule"], rule)
                    self.assertIn(rule, job["finding_items"]["blocking"][i-1])
                    self.assertIn(rule, report)
                self.assertIn(missing, report)
                self.no_merge()

    def test_discussion_wrapped_items(self):
        job = self.worker("items")
        self.assertEqual(job["state"], "Changes requested")
        report = self.invoke("project","reviews",KEY)
        self.assertIn("B1 · blocking · First wrapped", report)
        self.assertIn("B2 · blocking · Second", report)
        self.assertEqual(job["coverage"]["blockers"]["B2"]["rule"], "rule 2")
        if "observations" in job:
            self.assertIn("initial", job["observations"]["scope"])
            self.assertIn("B1 · remote unverified", job["observations"]["gaps"])
            self.assertIn("B2 · rule 2", job["observations"]["invariants"])
        self.assertIn("rule 1", job["finding_items"]["blocking"][0])
        self.assertNotIn("rule 2", job["finding_items"]["blocking"][0])
        for text in ("stored state · cache", "Existing defects", "Older display glitch",
                     "expected · visible", "observed · missing", "transition · cancel failed",
                     "siblings · badge passed", "gaps · remote unverified"):
            self.assertIn(text, report)
        handoff = self.invoke("project", "reviews", "--pr", "3", "--handoff")
        self.assertIn("rule 2", handoff)
        self.assertIn("empty list passed", handoff)
        self.assertIn("S1 · optional · Optional", report)
        self.no_merge()

    def test_discussion_legacy_wrapped_finding_requires_fresh_review(self):
        self.discussion()
        job = self.current()
        job.pop("finding_items", None)
        job["blocking"] = "1. Parser drops the final record.\n   Fix: flush at EOF."
        job["suggestions"] = "Improve wording.\n   Example: explain EOF."
        self.p["reviews"][KEY] = job
        self.save()
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Fix: flush at EOF.", report)
        self.assertIn("fresh structured review", report)
        self.assertNotIn("B2 ·", report)
        self.assertNotIn("S2 ·", report)
        self.assertNotIn("rex-project review-plan", report)
        self.invoke("project", "review-plan", KEY, "S1", "defer", "legacy", ok=False)
        self.assertNotIn("rex-project discuss", report)
        self.discuss("withdraw", ok=False)
        self.invoke("project", "review-ready", KEY, HEAD, ok=False)
        self.assertNotIn("discussion", self.current())
        self.no_merge()

    def test_discussion_optional_clarifications_and_unavailable(self):
        self.discussion()
        for finding, decision in [("S1", "respond"), ("S2", "offline")]:
            for _ in range(2):
                report = self.discuss(decision, finding, "clarify")
                self.assertIn(f"{finding} · optional", report)
                self.assertNotIn("Lead decision required", report)
                self.assertEqual(self.current()["auto"]["step"], "Fix")
            self.discuss("respond", finding, "clarify", ok=False)
        self.assertIn("Reviewer unavailable", report)
        self.assertNotIn("@lead", self.current()["feedback"])
        self.invoke("project", "review-ready", KEY, HEAD, ok=False)
        self.discuss("withdraw")
        self.invoke("project", "review-ready", KEY, HEAD)
        self.no_merge()

    def test_discussion_escalation_uses_current_severity(self):
        self.discussion()
        self.discuss("downgrade")
        self.assertNotIn("Lead decision required", self.discuss("maintain"))
        self.assertEqual(self.current()["auto"]["step"], "Fix")
        self.discuss("upgrade", "S1")
        self.assertIn("Lead decision required", self.discuss("maintain", "S1"))
        self.assertIn("Stopped", self.current()["auto"]["step"])
        self.assertIn("@lead", self.current()["feedback"])
        self.no_merge()

    def test_discussion_claude(self):
        self.claude()
        self.discussion(False)
        self.assertIn("Still broken", self.discuss("maintain"))
        self.no_merge()

    def test_guidance_distinct_blocked_revisions(self):
        self.job["merge"] = False
        prior = dict(self.job, id="old", state="Changes requested", head="c"*40,
                     blocking="broken parser", summary="original")
        self.p["reviews"] = dict(old=prior,
            skip=dict(prior, id="skip", head="f"*40, state="Preflight blocked"),
            infra=dict(prior, id="infra", head="e"*40, state="Tests incomplete or failed"),
            duplicate=dict(prior, id="duplicate", head=HEAD))
        self.p["reviews"][KEY] = self.job
        self.assertEqual(self.worker("changes")["previous_blocked"], "old")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Compare rex-project reviews old", report)
        self.assertIn("reassess the design", report)
        self.assertIn("report coverage and uncertainty", report)
        self.assertIn("same invariant failed twice", self.invoke("project", "reviews", "--pr", URL, "--handoff"))
        self.no_merge()

    def test_guidance_duplicate_and_conflict_do_not_count(self):
        prior = dict(self.job, id="prior", state="Changes requested", blocking="broken", summary="issue")
        self.p["reviews"] = dict(prior=prior, skip=dict(prior, id="skip", head="f"*40, state="Preflight blocked"))
        self.p["reviews"][KEY] = self.job
        self.assertNotIn("previous_blocked", self.worker("changes"))
        self.no_merge()

    def test_discussion_escalation(self):
        self.discussion()
        self.discuss("maintain")
        self.assertIn("Lead decision required", self.discuss("maintain"))
        self.discuss("withdraw", ok=False)
        self.assertIn("Stopped", self.current()["auto"]["step"])
        self.assertEqual(self.current()["feedback"]["@lead"]["state"], "pending")
        self.invoke("project","review-ready",KEY,HEAD,ok=False)
        self.no_merge()

    def test_upgrade_validates_reason_separately(self):
        self.discussion()
        self.env["UPGRADE"] = "blank"
        self.assertIn("S2 · optional", self.discuss("upgrade", "S2"))
        self.env["UPGRADE"] = "absent"
        self.assertIn("S1 · optional", self.discuss("upgrade", "S1"))
        self.no_merge()

    def test_upgrade_severity_live_and_stored(self):
        self.discussion()
        self.env["UPGRADE"] = "severity"
        self.assertIn("S1 · optional", self.discuss("upgrade", "S1"))
        del self.env["UPGRADE"]
        self.assertIn("why blocking · Refreshing permanently", self.discuss("upgrade", "S2"))
        data = self.read(self.index)
        del data["p"]["reviews"][KEY]["discussion"]["S2"][0]["reply"]["upgrade"]["why_blocking"]
        self.put(self.index, data)
        self.assertIn("S2 · blocking", self.invoke("project", "reviews", KEY))
        self.no_merge()

    def test_upgrade_long_evidence(self):
        self.discussion()
        self.env["UPGRADE"] = "long"
        self.assertIn("S1 · blocking", self.discuss("upgrade", "S1"))
        reply = self.current()["discussion"]["S1"][0]["reply"]
        self.assertEqual(reply["reason"], "Reason for upgrade")
        self.assertEqual(reply["upgrade"]["nearby"], "界"*2800)
        self.assertIn("rule · retain edits", self.invoke("project","reviews",KEY))
        self.no_merge()

    def test_upgrade_rejects_bad_evidence_or_excess_reason(self):
        self.discussion()
        for variant, finding in [("missing","S1"), ("excess","S2")]:
            self.env["UPGRADE"] = variant
            self.assertIn(f"{finding} · optional", self.discuss("upgrade", finding))
        self.no_merge()

    def test_backlog_historical_disposition(self):
        self.discussion(auto=False, mode="optional")
        current = self.current()
        prior = dict(current, id="prior")
        self.p["reviews"] = dict(prior=prior)
        self.p["reviews"][KEY] = current
        self.save()
        cmd = ("project", "review-plan", "prior")
        self.discuss("upgrade", "S1")
        self.discuss("withdraw", "S2")
        data = self.read(self.index)
        data["p"]["tasks"].append(dict(id="plan", name="existing", repo=str(self.home), prompt="Retain"))
        self.put(self.index, data)
        for finding in ("S1", "S2"):
            for action in (("defer", "historical"), ("new", "stale", "stale"),
                           ("extend", "plan", "stale"), ("link", "plan")):
                with self.subTest(finding=finding, action=action):
                    self.invoke(*cmd, finding, *action, ok=False)
        self.assertNotIn("review-plan prior", self.invoke("project", "reviews", "prior"))
        self.assertNotIn("review-plan prior", self.invoke("project", "reviews", "--pr", "3", "--full"))
        self.assertNotIn("decision", self.current()["backlog"]["S1"])
        self.discuss("downgrade", "S1")
        self.invoke(*cmd, "S1", "defer", "optional again")
        self.assertEqual(self.current()["backlog"]["S1"]["decision"]["defer"], "optional again")

    def test_backlog_historical_carried_link(self):
        self.discussion(auto=False, mode="optional")
        current = self.current()
        prior = dict(current, id="prior")
        middle = dict(id="middle", project="p", url=URL, owners=["owner"], state="Passed",
                      feedback=dict(owner=dict(planning=[["prior","S1"]])))
        self.p["reviews"] = dict(prior=prior, middle=middle)
        self.p["reviews"][KEY] = current
        self.save()
        report = lambda: self.invoke("project", "reviews", "middle")
        self.assertIn("review-plan prior S1", report())
        self.discuss("maintain", "S1")
        self.assertIn("review-plan prior S1", report())
        self.discuss("upgrade", "S1")
        self.assertNotIn("review-plan prior S1", report())

    def test_auto_superseded_receipt_purpose(self):
        self.discussion()
        original = self.current()
        entry = original["feedback"]["owner"]
        self.p["reviews"]["later"] = dict(original, id="later", state="Passed",
                                          merge=False, auto=None)
        fixed = "d"*40
        self.put("github", dict(self.pr, headRefOid=fixed))
        for state, purpose in (("pending", None), ("superseded", None),
                               ("unknown", "auto-fix"), ("submitted", "auto-fix"),
                               ("receipt unavailable", "auto-fix"), ("verified received", "planning"),
                               ("verified received", "notice"), ("verified received", "invalid"),
                               ("verified received", None), ("verified received", "auto-fix")):
            with self.subTest(state=state, purpose=purpose):
                attempt = dict(entry, state=state, planning=[[KEY, "S1"]])
                if purpose:
                    attempt["purpose"] = purpose
                self.p["reviews"][KEY] = dict(original, feedback=dict(owner=attempt))
                self.save()
                allowed = state == "verified received" and purpose == "auto-fix"
                report = self.invoke("project", "reviews", KEY)
                self.assertEqual("review-ready "+KEY in report, allowed)
                self.invoke("project", "review-ready", KEY, fixed, ok=allowed)
                self.assertEqual(self.current()["feedback"]["owner"],
                                 dict(attempt, decision="acknowledged") if allowed else attempt)
                self.assertEqual(self.current()["auto"]["step"], {"Check":fixed} if allowed else "Fix")
        self.no_merge()

    def test_auto_planning_receipt_cannot_signal_reconsideration(self):
        self.discussion()
        self.discuss("downgrade")
        job = self.current()
        job["feedback"]["owner"].update(purpose="planning", planning=[[KEY, "S1"]])
        job["auto"]["poll"] = 0
        self.p["reviews"][KEY] = job
        self.p["reviews"]["later"] = dict(id="later", state="Passed", url=URL)
        self.save()
        self.assertNotIn("review-ready "+KEY, self.invoke("project", "reviews", KEY))
        self.invoke("project", "review-ready", KEY, HEAD, ok=False)
        stopped, _ = self.resume_until(lambda jobs: jobs[0]["auto"]["step"] != "Fix")
        self.assertIn("Restart", stopped["auto"]["step"]["Stopped"])
        self.assertEqual(stopped["feedback"]["owner"], job["feedback"]["owner"])
        self.no_merge()

    def test_auto_continuation_after_review_only(self):
        self.discussion()
        for state in ("Cancelled", "Changes requested", "Passed"):
            self.p["reviews"]["later"] = dict(self.current(), id="later", state=state,
                                              merge=False, auto=None, feedback={})
            self.save()
            report = self.invoke("project", "reviews", KEY)
            with self.subTest(state=state):
                self.assertIn("review-ready "+KEY, report)
                self.assertEqual("Fix only confirmed" in report, state == "Cancelled")
        fixed = "d"*40
        self.put("github", dict(self.pr, headRefOid=fixed))
        self.invoke("project", "review-ready", KEY, fixed)
        self.assertEqual(self.current()["auto"]["step"], {"Check": fixed})
        self.assertNotIn("review-ready "+KEY, self.invoke("project", "reviews", KEY))
        self.no_merge()

    def test_backlog_severity_round_trip(self):
        self.discussion()
        cmd = ("project", "review-plan", KEY)
        for finding, action in [("S2", ("new", "follow-up", "Reproduce and fix")),
                                ("S1", ("defer", "preference"))]:
            with self.subTest(finding=finding):
                first = self.invoke(*cmd, finding, *action)
                self.discuss("upgrade", finding)
                self.invoke(*cmd, finding, "new", "blocked", "Skip", ok=False)
                self.discuss("downgrade", finding)
                retry = self.invoke(*cmd, finding, "new", "retry-" + finding, "Duplicate")
                self.assertEqual(first, retry)
        self.assertEqual(len(self.read(self.index)["p"]["tasks"]), 3)
        self.assertEqual(self.current()["feedback"]["owner"]["state"], "verified received")

    def test_discussion_upgrade_and_accept(self):
        self.discussion()
        report = self.discuss("upgrade", "S2")
        self.assertIn("S2 · blocking", report)
        self.assertIn("rule · retain edits", report)
        self.assertTrue(self.current()["backlog"]["S2"]["inactive"])
        self.assertNotIn("S2 · pending", self.invoke("project", "reviews", KEY))
        self.discuss("", "S2", "accept")
        self.assertIn("B1 · withdrawn", self.discuss("withdraw"))
        self.invoke("project","review-ready",KEY,HEAD,ok=False)
        self.assertNotIn("S1", self.current()["discussion"])
        self.no_merge()

    def test_discussion_stale(self):
        self.discussion(False)
        for field in ["baseRefOid", "headRefOid"]:
            self.put("github", dict(self.pr, **{field:"c"*40}))
            self.discuss("withdraw", ok=False)
        self.put("github", self.pr)
        self.discuss("stale", ok=False)
        self.assertNotIn("discussion", self.current())
        self.no_merge()

    def test_discussion_invalid_decision_cannot_clear_blocker(self):
        self.discussion()
        self.discuss("upgrade")  # Already blocking
        job = self.current()
        self.assertTrue(job["escalated"])
        self.assertIsNone(job["discussion"]["B1"][0]["reply"])
        self.invoke("project", "review-ready", KEY, HEAD, ok=False)
        self.no_merge()

    def test_discussion_base_moves_after_signal(self):
        self.discussion()
        self.discuss("withdraw")
        self.invoke("project", "review-ready", KEY, HEAD)
        self.put("github", dict(self.pr, baseRefOid="e"*40))
        (job,) = self.resume_until(lambda jobs: "Stopped" in jobs[0]["auto"]["step"])
        self.assertIn("Discussion revision changed", job["auto"]["step"]["Stopped"])
        self.no_merge()

    def test_discussion_superseded_report(self):
        self.discussion(False)
        self.p["reviews"]["newer"] = dict(self.current(), id="newer")
        self.save()
        self.discuss("withdraw", ok=False)
        self.assertNotIn("discussion", self.current())
        self.no_merge()

    def test_discussion_unavailable(self):
        self.discussion(False)
        self.put("sessions", [])
        self.discuss("withdraw", ok=False)
        self.assertNotIn("discussion", self.current())
        self.discussion_pane = dict(self.pane, id="block:owner", block_id="block:owner",
                                    window="window:writer", window_id="window:writer")
        self.put("sessions", [dict(self.sessions[0], panes=[self.discussion_pane])])
        self.assertIn("Reviewer unavailable", self.discuss("offline"))
        self.assertTrue(self.current()["escalated"])
        self.assertIn("@lead", self.current()["feedback"])
        self.no_merge()

    def test_auto_fix_signal_restart_and_merge(self):
        self.automatic()
        job = self.worker("changes")
        self.assertEqual(job["auto"]["step"], "Fix", job)
        self.assertIn("review-ready "+KEY, self.invoke("project", "reviews", KEY))
        fixed = "d"*40
        self.pr["headRefOid"] = fixed
        self.pr["commits"]["nodes"][0]["commit"]["oid"] = fixed
        self.put("github", self.pr)
        self.invoke("project", "review-ready", KEY, fixed, ok=False)
        # Simulate the existing delivery service's verified owner receipt.
        job["feedback"]["owner"]["state"] = "verified received"
        self.p["reviews"][KEY] = job
        self.save()
        (waiting,) = self.resume_until(lambda jobs: jobs[0]["auto"]["attempts"] > 0)
        self.assertEqual(waiting["auto"]["step"], "Fix")
        self.no_merge()
        self.signal_fix(KEY, fixed)
        self.put("fork", str(uuid4()))
        first, second = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(first["auto"]["step"], dict(Next=second["id"]))
        self.assertEqual(second["auto"]["round"], 2)
        self.assertNotEqual(first["thread"], second["thread"])
        self.assertTrue(second["verified"])
        self.assertIn("@lead", second["feedback"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def signal_fix(self, key, fixed):
        writers = (self.home/"writers").read_text()
        (self.home/"writers").write_text("")
        self.add_writer(self.owner_thread)
        self.put(self.codex/"session_index.jsonl", dict(id=self.owner_thread, thread_name="Task"))
        self.env["REX_BLOCK"] = "block:owner"
        self.put("identity", dict(self.here, block_id="block:owner", window_id="window:writer"))
        pane = dict(self.pane, id="block:owner", block_id="block:owner",
                    window="window:writer", window_id="window:writer")
        self.put("sessions", [dict(self.sessions[0], panes=[pane])])
        for stale in [HEAD, "e"*40, fixed[:7]]:
            self.invoke("project", "review-ready", key, stale, ok=False)
        # A retained /btw writer is not the author of a main-thread signal.
        side = str(uuid4())
        self.add_writer(side, thread_source="tui_side_chat", attached_thread=True,
                        forked_from_id=self.owner_thread)
        self.env["CODEX_THREAD_ID"] = side
        self.invoke("project", "review-ready", key, fixed, ok=False)
        self.env["CODEX_THREAD_ID"] = self.owner_thread
        # Hold the wakeup until the replacement daemon starts.
        fd = os.open(self.projects/"p/daemon.fifo", os.O_RDWR | os.O_NONBLOCK)
        try:
            self.invoke("project", "review-ready", key, fixed)
            self.invoke("project", "review-ready", key, fixed, ok=False)
        finally:
            os.close(fd)
        (self.home/"writers").write_text(writers)
        self.put(self.codex/"session_index.jsonl", dict(id=self.thread, thread_name="Task"))
        self.put("sessions", self.sessions)

    def test_auto_conflict_after_ready(self):
        # #101, round one. The delivered finding and owner signal are durable.
        self.automatic()
        job = self.worker("changes")
        job["feedback"]["owner"]["state"] = "verified received"
        fixed = "8214894" + "d"*33
        job["auto"]["step"] = dict(Check=fixed)
        self.p["reviews"][KEY] = job
        self.save()
        self.pr.update(headRefOid=fixed, mergeable="CONFLICTING")
        commit = self.pr["commits"]["nodes"][0]["commit"]
        commit.update(oid=fixed, statusCheckRollup=dict(state="FAILURE"))
        self.put("github", self.pr)
        jobs = self.resume_until(lambda js: js[-1]["auto"]["step"] == "Fix"
                                 or "Stopped" in js[-1]["auto"]["step"])
        self.assertEqual(jobs[-1]["auto"]["step"], "Fix")
        first, conflict = jobs
        self.assertEqual(conflict["head"], fixed)
        self.assertEqual(conflict["auto"]["round"], 2)
        self.assertEqual(list(conflict["feedback"]), ["owner"])
        report = self.invoke("project", "reviews", conflict["id"])
        for word in ("Waiting", "Conflicts", "rebase", "review-ready"):
            self.assertIn(word, report)
        self.no_merge()

        self.assertEqual(conflict["gate"], "Rebase")
        receipt = conflict["feedback"]["owner"]
        receipt.update(state="verified received", delivery_id="first")
        # A conflict masks failed CI. Restart twice with only CI still red.
        # Neither poll can replay the request or consume another round.
        self.pr.update(mergeable="MERGEABLE")
        self.put("github", self.pr)
        for _ in range(2):
            attempts = conflict["auto"]["attempts"]
            conflict["auto"]["poll"] = 0
            self.p["reviews"] = {j["id"]: j for j in jobs}
            self.save()
            jobs = self.resume_until(lambda js: len(js) != 2 or
                                     js[-1]["auto"]["attempts"] > attempts)
            first, conflict = jobs
            self.assertEqual(conflict["auto"]["step"], "Fix")
            self.assertEqual(conflict["auto"]["round"], 2)
            self.assertIn("CI failed", conflict["auto"]["blocker"])
            self.assertEqual(conflict["feedback"], dict(owner=receipt))
            self.no_merge()
        resolved = "f"*40
        self.pr.update(headRefOid=resolved, mergeable="MERGEABLE")
        commit.update(oid=resolved, statusCheckRollup=dict(state="SUCCESS"))
        self.put("github", self.pr)
        self.signal_fix(conflict["id"], resolved)
        self.put("fork", str(uuid4()))
        _, previous, final = self.resume_until(lambda js: js[-1]["state"] == "Merged")
        self.assertEqual(previous["auto"]["step"], dict(Next=final["id"]))
        self.assertEqual(final["auto"]["round"], 3)
        self.assertEqual(final["head"], resolved)
        self.assertTrue(final["verified"])
        self.assertNotEqual(first["thread"], final["thread"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_acknowledged_conflict_clears_with_failed_ci(self):
        self.automatic()
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "FAILURE"
        self.put("github", dict(self.pr, mergeable="CONFLICTING"))
        job = self.worker()
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.owner_pane()
        self.invoke("project", "ack-review", KEY)
        acknowledged = self.current()["feedback"]
        self.put("github", self.pr)
        (waiting,) = self.resume_until(lambda js: len(js) > 1 or js[0]["auto"]["attempts"])
        self.assertEqual(waiting["auto"]["step"], "Fix")
        self.assertIn("CI failed", waiting["auto"]["blocker"])
        self.assertEqual(waiting["feedback"], acknowledged)
        self.no_merge()

    def test_auto_trusted_conflict_clears_with_red_rollup(self):
        self.dotfiles("FAILURE")
        self.automatic()
        self.put("github", dict(self.pr, mergeable="CONFLICTING"))
        job = self.worker()
        self.assertEqual(job["gate"], "Rebase")
        job["feedback"]["owner"]["state"] = "verified received"
        self.p["reviews"][KEY] = job
        self.save()
        self.put("github", self.pr)
        (waiting,) = self.resume_until(lambda js: len(js) > 1 or js[0]["auto"]["attempts"])
        self.assertEqual(waiting["auto"]["step"], "Fix")
        self.assertIn("CI red", waiting["auto"]["blocker"])
        self.assertEqual(waiting["feedback"], job["feedback"])
        self.no_merge()

    def test_auto_feedback_stalled_before_deadline(self):
        self.automatic()
        job = self.worker("changes")
        job.update(observe_after=time.time()-601)
        job["feedback"]["owner"]["reason"] = "existing draft"
        self.p["reviews"][KEY] = job
        self.save()
        (stopped,) = self.resume_until(lambda js: "Stopped" in js[-1]["auto"]["step"])
        self.assertIn("Feedback stalled", stopped["auto"]["step"]["Stopped"])
        self.assertIn("@lead", stopped["feedback"])
        self.no_merge()

    def test_pending_failure_once(self):
        self.automatic()
        del self.job["auto"]
        ci = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        ci["state"] = "PENDING"
        self.put("github", self.pr)
        job = self.worker()
        self.assertNotIn("feedback", job)
        ci["state"] = "FAILURE"
        self.put("github", self.pr)
        (failed,) = self.resume_until(lambda js: "ci_poll" not in js[0])
        self.assertEqual(failed["gate"], "CiFailed")
        self.assertEqual(list(failed["feedback"]), ["owner"])
        self.assertIn("M has ended", self.invoke("project", "reviews", KEY))
        self.no_merge()

    def test_pending_trusted_attempt_once(self):
        self.dotfiles("FAILURE")
        self.automatic()
        del self.job["auto"]
        # Old red rollup, successful latest runs. M ends with a watch.
        job = self.worker()
        self.assertEqual(job["gate"], "Pending")
        self.assertIn("ci_poll", job)
        for mode in ("attempt_pending", "unrelated", "", "old_failure", "failed_setup",
                     "rerun_during_failure"):
            (self.home/"jobs-read").unlink(missing_ok=True)
            self.env["TEST_MODE"] = mode
            job["ci_poll"] = 0
            self.p["reviews"][KEY] = job
            self.save()
            (job,) = self.resume_until(lambda js: js[0].get("ci_poll") != 0)
            self.assertEqual(job["gate"], "Pending", mode)
            self.assertNotIn("feedback", job)
            self.assertGreater(job["ci_poll"], time.time())
        # Replay the saved wait with either terminal outcome.
        job["ci_poll"] = 0
        self.p["reviews"][KEY] = job
        for result in ("SUCCESS", "FAILURE"):
            self.dotfiles(result)
            self.env["TEST_MODE"] = "failed_attempt" if result == "FAILURE" else ""
            self.save()
            (done,) = self.resume_until(lambda js: "ci_poll" not in js[0])
            if result == "SUCCESS":
                self.assertNotIn("feedback", done)
            else:
                self.assertEqual(done["gate"], "CiFailed")
                self.assertEqual(list(done["feedback"]), ["owner"])
            self.no_merge()

    def test_auto_stale_failure_preserves_round(self):
        self.automatic(2)
        process = self.waiting_ci("old_failure", "FAILURE")
        first = self.current()
        self.assertEqual(first["review_outcome"], "Approved")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Waiting", report)
        self.assertIn("Worker · Recheck trusted CI", report)
        (self.home/"jobs-read").unlink()
        daemon = self.daemon("old_failure")
        again = self.await_job(process, lambda j: (self.home/"jobs-read").exists()
                               and j.get("phase") == "Waiting for CI")
        self.finish(daemon)
        self.assertEqual(again["auto"], first["auto"])
        self.assertEqual(again["expires"], first["expires"])
        self.assertEqual(list(self.read(self.index)["p"]["reviews"]), [KEY])
        self.assertNotIn("feedback", again)
        self.no_merge()
        self.put("latest-mode", "")
        self.dotfiles()
        merged = self.complete(process)
        self.assertEqual(merged["state"], "Merged")
        self.assertEqual(merged["thread"], first["thread"])
        self.assertEqual(merged["auto"]["round"], 1)
        self.assertEqual(sum("fork" in row for row in self.calls_for_codex()), 1)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_failure_bound_to_test_merge(self):
        self.automatic(2)
        self.dotfiles("FAILURE")
        for mode in ("failed_setup", "rerun_during_failure"):
            with self.subTest(mode=mode):
                (self.home/"jobs-read").unlink(missing_ok=True)
                process = self.wait_for_ci(self.start(mode))
                self.assertNotIn("feedback", self.current())
                self.invoke("project", "cancel-review", KEY)
                self.assertEqual(self.complete(process)["state"], "Cancelled")
                self.no_merge()
        # A stale red aggregate and green runs must also stay in this worker.
        process = self.wait_for_ci(self.start())
        first = self.current()
        self.put("latest-mode", "failed_attempt")
        job = self.complete(process)
        self.assertEqual(job["thread"], first["thread"])
        self.assertEqual(job["auto"]["round"], 1)
        self.assertEqual(job["gate"], "CiFailed")
        self.assertEqual(job["auto"]["step"], "Fix")
        self.assertEqual(list(job["feedback"]), ["owner"])
        self.no_merge()

    def test_auto_failed_attempt_requires_current_parents(self):
        self.automatic()
        for case in ("old_base", "wrong_head", "rotate_merge"):
            with self.subTest(case=case):
                self.dotfiles("FAILURE")
                parents = self.pr["potentialMergeCommit"]["parents"]["nodes"]
                if case == "rotate_merge":
                    (self.home/"rotate-merge").touch()
                else:
                    parents[0 if case == "old_base" else 1]["oid"] = "8"*40
                    self.put("github", self.pr)
                process = self.wait_for_ci(self.start("failed_attempt"))
                self.assertNotIn("feedback", self.current())
                self.invoke("project", "cancel-review", KEY)
                self.assertEqual(self.complete(process)["state"], "Cancelled")
                self.no_merge()

    def test_auto_ci_then_rebase(self):
        self.automatic()
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "FAILURE"
        self.put("github", self.pr)
        job = self.worker()
        self.assertEqual(job["gate"], "CiFailed")
        job["feedback"]["owner"]["state"] = "verified received"
        self.p["reviews"][KEY] = job
        self.put("github", dict(self.pr, mergeStateStatus="BEHIND"))
        self.save()
        jobs = self.resume_until(lambda js: js[0]["auto"]["attempts"] or
                                 len(js) == 2 and js[-1]["auto"]["step"] == "Fix")
        self.assertEqual(len(jobs), 2)
        prior, current = jobs
        self.assertEqual(prior["feedback"], job["feedback"])
        self.assertEqual(current["gate"], "Rebase")
        self.assertEqual(current["feedback"]["owner"]["state"], "pending")
        self.assertEqual(current["auto"]["round"], 1)
        self.no_merge()

    def test_pending_success_once(self):
        job = self.worker("late_gate")
        self.assertIn("ci_poll", job)
        (done,) = self.resume_until(lambda js: "ci_poll" not in js[0])
        self.assertNotIn("feedback", done)
        self.no_merge()

    def test_auto_unrelated_push_during_pending(self):
        self.automatic()
        self.worker("late_gate")
        commit = dict(oid="d"*40, statusCheckRollup=dict(state="FAILURE"))
        self.put("github", dict(self.pr, headRefOid=commit["oid"],
                                commits=dict(nodes=[dict(commit=commit)])))
        (job,) = self.resume_until(lambda js: "Stopped" in js[0]["auto"]["step"])
        self.assertIn("Unexpected head", job["auto"]["step"]["Stopped"])
        self.assertEqual(list(job["feedback"]), ["@lead"])
        self.no_merge()

    def test_auto_pending_to_failed(self):
        self.automatic()
        job = self.worker("late_gate")
        self.assertTrue(job["verified"])
        ci = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        ci["state"] = "FAILURE"
        self.put("github", self.pr)
        _, failed = self.resume_until(lambda js: js[-1]["auto"]["step"] == "Fix")
        self.assertEqual(failed["auto"]["round"], 2)
        self.assertEqual(list(failed["feedback"]), ["owner"])
        self.assertNotIn("verified", failed)
        self.no_merge()

    def test_auto_lost_ci_at_final_gate(self):
        self.automatic()
        process = self.start("final_pause")
        deadline = time.monotonic()+12
        while not (self.home/"checking").exists() and time.monotonic()<deadline:
            time.sleep(.05)
        self.assertTrue((self.home/"checking").exists())
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        self.put("github", self.pr)
        (self.home/"continue").touch()
        job = self.complete(process)
        self.assertEqual(job["auto"]["step"], dict(Gates="CI unavailable"))
        self.assertTrue(job["verified"])
        self.no_merge()

    def test_auto_supervisor_retry(self):
        self.automatic()
        blocked = self.worker("supervisor_timeout")
        self.assertEqual(blocked["auto"]["step"], dict(Gates="Supervisor timeout"))
        self.assertGreater(blocked["auto"]["poll"], time.time())
        blocked["auto"]["poll"] = 0
        self.p["reviews"][KEY] = blocked
        self.save()
        self.put("fork", str(uuid4()))
        _, completed = self.resume_until(lambda js: js[-1]["state"] == "Merged")
        self.assertTrue(completed["verified"])
        self.assertEqual(completed["auto"]["until"], blocked["auto"]["until"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_assertion_after_diagnostic(self):
        self.automatic()
        grant = self.job.pop("auto")
        prior = self.worker("assertion")
        self.assertEqual(prior["gate"], "Assertion")
        self.assertIn("No push requested", self.invoke("project", "reviews", KEY))
        prior["feedback"]["owner"].update(state="verified received", purpose="notice")
        prior["id"] = "987654abcdef"
        self.p["reviews"] = {prior["id"]: prior, KEY: self.job}
        self.job["auto"] = grant
        self.put("fork", str(uuid4()))
        job = self.worker("assertion")
        self.assertEqual(job["auto"]["step"], "Fix")
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.assertIn("review-ready", self.invoke("project", "reviews", KEY))
        self.assertEqual(self.read(self.index)["p"]["reviews"][prior["id"]]["feedback"], prior["feedback"])
        self.no_merge()

    def test_auto_assertion(self):
        self.automatic()
        job = self.worker("assertion")
        self.assertEqual(job["auto"]["step"], "Fix")
        self.assertEqual(list(job["feedback"]), ["owner"])
        self.assertNotIn("No push requested", self.invoke("project","reviews",KEY))
        self.no_merge()

    def test_auto_human_gates(self):
        self.automatic()
        for fields, action in [(dict(reviewDecision="REVIEW_REQUIRED"), "Obtain required"),
                               (dict(mergeStateStatus="BLOCKED"), "branch protection")]:
            self.put("github", dict(self.pr, **fields))
            job = self.worker()
            report = self.invoke("project", "reviews", KEY)
            self.assertIn("Stopped", report)
            self.assertIn(action, report)
            self.assertEqual(list(job["feedback"]), ["@lead"])
        self.no_merge()

    def test_auto_failure_budget_and_cancel(self):
        self.automatic()
        job = self.worker("changes")
        self.assertEqual(job["auto"]["step"], "Fix")
        self.invoke("project", "cancel-review", KEY)
        self.assertEqual(self.current()["auto"]["step"], "Cancelled")
        self.assertEqual(self.current()["feedback"]["owner"]["state"], "superseded")
        self.automatic(2)
        self.job["auto"].update(round=2, seen=["d"*40, HEAD])
        exhausted = self.worker("changes")
        self.assertIn("round limit", exhausted["auto"]["step"]["Stopped"])
        self.assertEqual(list(exhausted["feedback"]), ["@lead"])
        self.no_merge()

    def test_auto_failed_tests_without_finding_stop(self):
        self.automatic()
        job = self.worker("failed_only")
        self.assertEqual(job["state"], "Tests incomplete or failed")
        self.assertIn("Stopped", job["auto"]["step"])
        self.assertEqual(list(job["feedback"]), ["@lead"])
        self.no_merge()

    def test_auto_unknown_exit_requires_diagnosis(self):
        self.automatic()
        job = self.worker("unknown_exit")
        self.assertEqual(job["state"], "Tests incomplete or failed", job)
        self.assertFalse(job["passed"])
        self.assertFalse(job["approve"])
        self.assertIn("Stopped", job["auto"]["step"])
        self.assertEqual(list(job["feedback"]), ["@lead"])
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("echo test failed", report)
        self.assertNotIn("review-ready", report)
        self.no_merge()

    def test_supervisor_reports_only_known_test_location(self):
        job = self.worker("missing_binary")
        self.assertEqual(job["state"], "Supervisor tests failed")
        hint = "Rex test executable missing · rex-native-reviews.py:545"
        self.assertIn(hint, job["verification"])
        self.assertIn(hint, self.invoke("project", "reviews", KEY))
        self.assertNotIn("private", str(job))
        self.assertNotIn("secret", str(job))
        self.no_merge()

    def test_auto_unexplained_supervisor_failure(self):
        self.automatic()
        job = self.worker("unknown_dependency")
        self.assertEqual(job["review_outcome"], "Approved")
        self.assertEqual(job["state"], "Supervisor tests failed")
        self.assertEqual(job["supervisor_hint"], "")
        self.assertIn("Stopped", job["auto"]["step"])
        self.assertEqual(list(job["feedback"]), ["@lead"])
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("echo test (exit 1)", report)
        self.assertIn("Check the supervisor environment", report)
        self.assertIn("No push requested", report)
        self.assertNotIn("review-ready", report)
        self.assertNotIn("private_dependency", str(job))
        self.no_merge()

    def test_auto_infrastructure_and_pending(self):
        self.automatic()
        blocked = self.worker("timeout")
        self.assertIn("Stopped", blocked["auto"]["step"])
        self.assertNotIn("owner", blocked["feedback"])
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "PENDING"
        self.put("github", self.pr)
        pending = self.worker()
        self.assertEqual(pending["auto"]["step"], dict(Gates="CI pending"))
        self.assertNotIn("thread", pending)
        self.pr["state"] = "CLOSED"
        self.put("github", self.pr)
        (closed,) = self.resume_until(lambda jobs: "Stopped" in jobs[0]["auto"]["step"])
        self.assertIn("closed", closed["auto"]["step"]["Stopped"])
        self.no_merge()

    def test_auto_partial_graphql_exit_preserves_healthy_wait(self):
        self.automatic(1)
        rollup = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        rollup["state"] = "PENDING"
        self.put("github", self.pr)
        pending = self.worker()
        self.assertEqual(pending["auto"]["step"], dict(Gates="CI pending"))
        other = "abcdef012345"
        self.p["reviews"] = {KEY: pending, other: dict(pending, id=other, url=URL[:-1]+"4")}
        self.save()
        (self.home/"mixed-batch").touch()
        first, sibling = self.resume_until(lambda jobs: all(j["auto"]["attempts"] for j in jobs))
        self.assertEqual(first["auto"]["blocker"], "Waiting · CI pending")
        self.assertEqual(first["auto"]["failures"], 0)
        self.assertEqual(sibling["auto"]["failures"], 1)
        self.no_merge()
        rollup["state"] = "SUCCESS"
        self.put("github", self.pr)
        for job in (first, sibling):
            job["auto"]["poll"] = 0
        self.p["reviews"] = {KEY: first, other: sibling}
        self.save()
        first, sibling, merged = self.resume_until(lambda jobs: len(jobs) == 3 and jobs[-1]["state"] == "Merged")
        self.assertEqual(first["auto"]["step"], dict(Next=merged["id"]))
        self.assertEqual(merged["url"], URL)
        self.assertEqual(merged["auto"]["round"], 1)
        self.assertEqual(sibling["auto"]["failures"], 2)
        self.assertEqual((self.home/"batches").read_text().splitlines(), ["batch", "batch"])
        self.assertEqual(sum("fork" in row for row in self.calls_for_codex()), 1)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_dotfiles_unknown_then_clean(self):
        self.dotfiles()
        self.automatic(1)
        self.put("github", dict(self.pr, mergeable="UNKNOWN"))
        job = self.worker()
        self.assertEqual(job["auto"]["step"], dict(Gates="Mergeability unknown"))
        self.assertNotIn("thread", job)
        (waiting,) = self.resume_until(lambda rows: rows[0]["auto"]["attempts"] > 0)
        self.assertEqual(waiting["auto"]["step"], job["auto"]["step"])
        self.assertEqual(waiting["auto"]["until"], job["auto"]["until"])
        self.no_merge()
        self.put("github", self.pr)
        self.p["reviews"][KEY] = waiting
        waiting["auto"]["poll"] = 0
        self.save()
        _, merged = self.resume_until(lambda rows: rows[-1]["state"] == "Merged")
        self.assertEqual(merged["auto"]["round"], 1)
        self.assertEqual(merged["base_oid"], BASE)
        self.assertEqual(sum("fork" in row for row in self.calls_for_codex()), 1)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_dotfiles_unknown_once_and_auto_vetoes(self):
        self.dotfiles()
        self.put("github", dict(self.pr, mergeable="UNKNOWN"))
        self.assertEqual(self.worker()["state"], "Preflight blocked")
        self.automatic()
        for status in ("DIRTY", "BEHIND"):
            self.put("github", dict(self.pr, mergeable="UNKNOWN", mergeStateStatus=status))
            job = self.worker()
            self.assertEqual(job["state"], "Preflight blocked")
            self.assertEqual(job["gate"], "Rebase")
            self.assertEqual(job["auto"]["step"], "Fix")
            self.assertEqual(list(job["feedback"]), ["owner"])
            self.assertNotIn("thread", job)
        self.no_merge()

    def test_auto_retry_checks_earlier_unacknowledged_findings(self):
        self.automatic()
        self.p["reviews"] = dict(old=dict(id="old", url=URL, head=HEAD, state="Changes requested",
            blocking="Repeated finding", owners=["owner"], feedback=dict(owner=dict(state="verified received"))),
            **self.p["reviews"])
        checks = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        checks["state"] = "PENDING"
        self.put("github", self.pr)
        self.assertEqual(self.worker()["auto"]["step"], dict(Gates="CI pending"))
        checks["state"] = "SUCCESS"
        self.put("github", self.pr)
        _, stopped = self.resume_until(lambda jobs: "Stopped" in jobs[1]["auto"]["step"])
        self.assertIn("Unchanged head", stopped["auto"]["step"]["Stopped"])
        self.no_merge()

    def test_auto_ci_ack_before_delivery(self):
        self.automatic()
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "FAILURE"
        self.put("github", self.pr)
        self.check_ci_ack(self.worker())

    def test_auto_ci_ack_after_review(self):
        self.automatic(2)
        self.check_ci_ack(self.worker("late_failure"))

    def check_ci_ack(self, job):
        self.assertEqual(job["auto"]["step"], "Fix")
        entry = job["feedback"]["owner"]
        self.assertEqual(entry["state"], "pending")
        self.assertIn(f"ack-review {KEY}", self.invoke("project", "reviews", KEY))
        self.owner_pane()
        fixed = "d" * 40
        self.pr["headRefOid"] = fixed
        self.pr["commits"]["nodes"][0]["commit"]["oid"] = fixed
        self.put("github", self.pr)
        self.invoke("project", "review-ready", KEY, fixed, ok=False)
        self.invoke("project", "ack-review", KEY)
        self.assertEqual(self.current()["feedback"]["owner"], dict(entry, decision="acknowledged"))
        self.invoke("project", "review-ready", KEY, HEAD, ok=False)
        self.invoke("project", "review-ready", KEY, fixed)
        self.assertEqual(self.current()["auto"]["step"], dict(Check=fixed))
        self.no_merge()

    def test_auto_ci_gate(self):
        self.automatic()
        checks = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        checks["state"] = "ERROR"
        self.put("github", self.pr)
        self.assertEqual(self.worker()["auto"]["step"], dict(Gates="CI error"))
        checks["state"] = "FAILURE"
        self.put("github", self.pr)
        failed = self.worker()
        self.assertEqual(failed["auto"]["step"], "Fix")
        self.assertIn("owner", failed["feedback"])
        self.assertNotIn("thread", failed)
        self.no_merge()

    def test_auto_rejects_remote_merge_route(self):
        self.automatic()
        self.job["route"] = "remote"
        self.assertIn("Invalid auto-merge grant", self.worker()["error"])
        self.no_merge()

    def test_auto_flapping_ci_preserves_preflight_deadline(self):
        self.automatic(2)
        self.configure(workflow="graphite")
        deadline = self.job["auto"]["until"] = time.time() + 120
        self.env["TEST_MODE"] = "flapping_ci"
        skipped = self.worker("flapping_ci")
        self.assertEqual(skipped["auto"]["step"], "Fix")
        # CI clears during polling but fails again at the next worker preflight.
        first, last = self.resume_until(
            lambda jobs: len(jobs) == 2 and jobs[-1]["auto"]["step"] == "Fix")
        for job in (first, last):
            self.assertAlmostEqual(job["auto"]["until"], deadline, places=5)
            self.assertEqual(job["auto"]["round"], 1)
            self.assertFalse(job.get("thread"))
            self.assertEqual(job["settings"], self.job["settings"])
        last["auto"]["until"] = time.time() - 1
        self.p["reviews"] = {j["id"]: j for j in (first, last)}
        self.save()
        _, stopped = self.resume_until(lambda jobs: "Stopped" in jobs[-1]["auto"]["step"])
        self.assertIn("Timed out", stopped["auto"]["step"]["Stopped"])
        self.no_merge()

    def test_auto_ci_rerun_same_head(self):
        self.automatic()
        checks = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        checks["state"] = "FAILURE"
        self.put("github", self.pr)
        self.worker()
        (waiting,) = self.resume_until(lambda jobs: jobs[0]["auto"]["attempts"] > 0)
        self.assertEqual(waiting["auto"]["step"], "Fix")
        self.no_merge()
        checks["state"] = "SUCCESS"
        self.put("github", self.pr)
        waiting["auto"]["poll"] = 0
        self.p["reviews"][KEY] = waiting
        self.save()
        first, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(first["auto"]["step"], dict(Next=last["id"]))
        self.assertEqual(last["auto"]["round"], 1)
        self.assertEqual(last["head"], HEAD)
        self.assertTrue(last["thread"] and last["verified"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_ci_rerun_last_preflight(self):
        self.automatic(1)
        checks = self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        checks["state"] = "FAILURE"
        self.put("github", self.pr)
        self.assertEqual(self.worker()["auto"]["step"], dict(Gates="CI failed"))
        checks["state"] = "SUCCESS"
        self.put("github", self.pr)
        _, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(last["auto"]["round"], 1)
        self.assertTrue(last["verified"])

    def test_auto_ci_rerun_after_review(self):
        self.automatic(2)
        blocked = self.worker("late_failure")
        self.assertEqual(blocked["state"], "Merge blocked")
        self.assertTrue(blocked["verified"])
        self.put("fork", str(uuid4()))
        first, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertNotEqual(first["thread"], last["thread"])
        self.assertEqual(last["auto"]["round"], 2)
        self.assertTrue(last["verified"])

    def test_auto_ci_rerun_budget(self):
        self.automatic(1)
        blocked = self.worker("late_failure")
        self.assertIn("round limit", blocked["auto"]["step"]["Stopped"])
        self.no_merge()

    def overlapping_poll(self, earlier, later):
        self.automatic()
        self.p["reviews"][KEY] = self.worker("changes")
        self.save()
        directory = self.attention / "task:owner"
        directory.mkdir(parents=True, exist_ok=True)
        (directory/"tracked.url").write_text(URL)
        self.put("github", dict(self.pr, state=earlier))
        process = subprocess.Popen([BIN, "daemon", "p"], cwd=self.home,
                                   env=dict(self.env, PAUSE_POLL="1"))
        self.addCleanup(self.finish, process)
        deadline = time.monotonic()+10
        while not (self.home/"checking").exists() and time.monotonic()<deadline:
            time.sleep(.02)
        self.assertTrue((self.home/"checking").exists())
        # Poll and refresh now serialize network requests on the shared
        # cache lock. Start the refresh while the poll still holds it.
        refresh = subprocess.Popen([BIN, "attention", "--rows", "--refresh"],
                                   cwd=self.home, env=dict(self.env, REFRESH_STATE=later),
                                   stdout=subprocess.DEVNULL)
        self.addCleanup(self.finish, refresh)
        (self.home/"continue").touch()
        self.assertEqual(refresh.wait(timeout=15), 0)
        self.assertEqual(self.read(directory/"snapshot.json")["prs"][0]["state"], later)
        deadline = time.monotonic()+10
        while self.current()["auto"]["step"] == "Fix" and time.monotonic()<deadline:
            time.sleep(.02)
        self.finish(process)
        self.assertEqual(self.current()["auto"]["step"], dict(Stopped="PR closed"))
        self.no_merge()
        return self.current()

    def test_delayed_closed_poll_after_reopen(self):
        job = self.overlapping_poll("CLOSED", "OPEN")
        self.assertNotIn("feedback_closed", job)
        self.assertIn("Feedback blocked", self.invoke("project", "reviews", KEY))

    def test_delayed_open_poll_after_closure(self):
        job = self.overlapping_poll("OPEN", "CLOSED")
        self.assertEqual(job["feedback_closed"], "CLOSED")
        self.assertNotIn("Feedback blocked", self.invoke("project", "reviews", KEY))

    def test_auto_poll_requires_complete_closure(self):
        self.automatic()
        job = self.worker("changes")
        job["feedback"]["owner"]["decision"] = "acknowledged"
        self.put("github", dict(self.pr, state="CLOSED"))
        self.env["FINISH_DURING_POLL"] = "1"
        for mode in ("failed_lookup", "partial_lookup", ""):
            self.env["TEST_MODE"] = mode
            job["auto"]["poll"] = 0
            attempts = job["auto"]["attempts"]
            running = dict(id="running", project="p", url=URL, head=HEAD, owners=["owner"],
                           state="Reviewing", worker=os.getpid(), expires=time.time()+3600)
            self.p["reviews"] = {KEY: job, "running": running}
            self.save()
            job, finished, new = self.resume_until(
                lambda jobs: jobs[0]["auto"]["attempts"] > attempts or jobs[0]["auto"]["step"] != "Fix")
            self.assertEqual(finished.get("feedback_closed"), None if mode else "CLOSED")
            self.assertEqual(finished["feedback"]["owner"]["state"], "pending" if mode else "superseded")
            self.assertNotIn("feedback_closed", new)
            self.assertEqual(new["feedback"]["owner"]["state"], "pending")
            self.assertEqual(job["auto"]["step"], "Fix" if mode else dict(Stopped="PR closed"))
            self.assertEqual(job["feedback"]["owner"]["decision"], "acknowledged")
        self.no_merge()

    def refresh_before_verdict(self, mode, *states, cancel=False):
        for name in ("checking", "continue"):
            (self.home/name).unlink(missing_ok=True)
        self.env["PAUSE_VERDICT"] = "1"
        process = self.start(mode)
        deadline = time.monotonic()+15
        while not (self.home/"checking").exists() and time.monotonic()<deadline and process.poll() is None:
            time.sleep(.02)
        self.assertTrue((self.home/"checking").exists(), self.current().get("error"))
        directory = self.attention / "task:owner"
        directory.mkdir(parents=True, exist_ok=True)
        (directory/"tracked.url").write_text(URL)
        try:
            for state in states:
                self.env["REFRESH_STATE"] = state
                self.invoke("attention", "--rows", "--refresh")
                self.assertEqual(self.read(directory/"snapshot.json")["prs"][0]["state"], state)
                self.assertEqual(self.current()["state"], "Merging" if mode=="lost" else "Reviewing")
            if cancel:
                self.invoke("project", "cancel-review", KEY)
        finally:
            (self.home/"continue").touch()
        job = self.complete(process)
        self.assertNotIn("pending_review_lifecycle", self.read(self.index)["p"])
        return job

    def test_terminal_pr_before_verdict(self):
        for auto in (False, True):
            for state in ("CLOSED", "MERGED"):
                with self.subTest(auto=auto, state=state):
                    self.job["merge"] = auto
                    if auto:
                        self.automatic()
                    job = self.refresh_before_verdict("changes", state)
                    self.assertEqual(job["state"], "Changes requested")
                    self.assertEqual(job.get("feedback_closed"), state)
                    # External merge can leave a planning pointer, never a fix.
                    planning = auto and state == "MERGED"
                    self.assertEqual(job["feedback"]["owner"]["state"],
                                     "pending" if planning else "superseded")
                    self.assertNotIn("review-ready", self.invoke("project", "reviews", KEY))
                    if auto:
                        self.assertEqual(job["auto"]["step"], dict(Stopped="PR closed")
                                         if state=="CLOSED" else "MergedExternally")
                    self.no_merge()

    def test_reopen_before_verdict(self):
        self.job["merge"] = False
        job = self.refresh_before_verdict("changes", "CLOSED", "OPEN")
        self.assertNotIn("feedback_closed", job)
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.job["merge"] = True
        self.automatic()
        job = self.refresh_before_verdict("changes", "CLOSED", "OPEN")
        self.assertNotIn("feedback_closed", job)
        self.assertEqual(job["auto"]["step"], dict(Stopped="PR closed"))
        self.assertEqual(job["feedback"]["owner"]["state"], "superseded")
        self.no_merge()

    def test_terminal_pr_before_publication_is_final(self):
        self.job["merge"] = False
        job = self.refresh_before_verdict("changes", "MERGED", "OPEN")
        self.assertEqual(job["feedback_closed"], "MERGED")
        self.assertEqual(job["feedback"]["owner"]["state"], "superseded")
        job = self.refresh_before_verdict("changes", "CLOSED", cancel=True)
        self.assertEqual(job["state"], "Cancelled")
        self.assertNotIn("feedback", job)
        self.no_merge()

    def test_closure_revokes_inflight_merge_even_after_reopen(self):
        self.automatic()
        job = self.refresh_before_verdict("final_pause", "CLOSED", "OPEN")
        self.assertEqual(job["failure_reason"], "PR closed or merged")
        self.assertIn("Stopped", job["auto"]["step"])
        self.no_merge()

    def test_refresh_during_uncertain_submission_requires_reconciliation(self):
        self.automatic()
        job = self.refresh_before_verdict("lost", "MERGED")
        self.assertEqual(job["auto"]["step"], "Reconcile")
        self.assertNotIn("commit", job)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_terminal_pr_retires_missed_feedback(self):
        for state in ["MERGED", "CLOSED"]:
            with self.subTest(state=state):
                self.automatic()
                self.put("github", self.pr)
                job = self.worker("changes")
                job["auto"]["poll"] = 0
                self.p["reviews"][KEY] = job
                self.save()
                self.put("github", dict(self.pr, state=state, mergeCommit=dict(oid="c"*40)))
                (saved,) = self.resume_until(lambda jobs: jobs[0]["auto"]["step"] != "Fix")
                # Restart with a receipt probe so at least one complete drain has run.
                saved["feedback"]["probe"] = dict(state="checking", purpose="planning")
                self.p["reviews"][KEY] = saved
                self.save()
                (saved,) = self.resume_until(lambda jobs: jobs[0]["feedback"]["probe"]["state"] == "receipt unavailable")
                self.assertNotIn("@blocked", saved["feedback"])
                self.assertEqual(saved["feedback"]["owner"]["state"],
                                 "pending" if state == "MERGED" else "superseded")
                self.assertEqual(saved["blocking"], job["blocking"])
                self.assertNotIn("Feedback blocked", self.invoke("project", "reviews", KEY))
                self.p["reviews"][KEY] = self.job
                self.no_merge()

    def test_auto_external_merge_preserves_review(self):
        self.external_merge("blocking_only", "superseded")

    def test_backlog_auto_external_merge(self):
        self.external_merge("changes", "pending")

    def test_backlog_external_merge_changed_thread(self):
        self.external_merge("changes", "superseded", replace=True)

    def test_backlog_external_merge_preserves_receipt(self):
        self.external_merge("changes", "unknown", replace=True, reserved=True)

    def external_merge(self, mode, delivery, replace=False, reserved=False):
        self.automatic()
        self.worker(mode)
        (waiting,) = self.resume_until(lambda jobs: jobs[0]["auto"]["attempts"] > 0)
        self.assertEqual(waiting["auto"]["step"], "Fix")
        waiting["auto"]["poll"] = 0
        if reserved:
            waiting["feedback"]["owner"].update(state="unknown", delivery_id="attempt", planning=[[KEY, "S1"]])
        if replace:
            self.owner["main_agent"]["thread"] = str(uuid4())
        self.p["reviews"][KEY] = waiting
        self.save()
        self.put("github", dict(self.pr, state="MERGED", mergeCommit=dict(oid="c"*40)))
        (job,) = self.resume_until(lambda jobs: jobs[0]["auto"]["step"] != "Fix")
        self.assertEqual(job["state"], "Changes requested")
        self.assertEqual(job["merge_outcome"], "Blocked")
        self.assertNotIn("commit", job)
        self.assertNotIn("@lead", job["feedback"])
        self.assertEqual(job["feedback"]["owner"]["state"], delivery)
        if reserved:
            # The daemon may reserve a lead alert before the shared poll
            # returns. The owner receipt must survive and the alert must retire.
            self.assertEqual(job["feedback"]["owner"], waiting["feedback"]["owner"])
            if "@blocked" in job["feedback"]:
                alert = job["feedback"]["@blocked"]
                self.assertTrue(alert["closed"])
                self.assertEqual(alert["state"], "superseded")
                self.assertNotIn("delivery_id", alert)
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Merged externally", report)
        self.assertNotIn("review-ready", report)
        if mode == "changes":
            self.assertIn("rex-project review-plan", report)
        self.no_merge()

    def test_auto_base_moves_before_first_review(self):
        self.automatic(1)
        deadline = self.job["auto"]["until"]
        self.put("github", dict(self.pr, baseRefOid="e"*40))
        skipped = self.worker()
        self.assertNotIn("thread", skipped)
        self.assertEqual(skipped["auto"]["step"], dict(Gates="PR base changed"))
        self.assertEqual(skipped["auto"]["until"], deadline)
        self.no_merge()
        first, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(first["auto"]["step"], dict(Next=last["id"]))
        self.assertEqual(last["auto"]["round"], 1)
        self.assertEqual(last["head"], HEAD)
        self.assertEqual(last["base_oid"], "e"*40)
        self.assertEqual(last["thread"], self.read("fork"))
        self.assertTrue(last["verified"])
        self.assertIn("echo test (exit 0)", last["verification"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_base_moves_after_only_review(self):
        self.automatic(1)
        job = self.worker("change")
        self.assertIn("thread", job)
        self.assertEqual(job["auto"]["step"], dict(Stopped="round limit reached"))
        self.no_merge()

    def test_auto_base_update_requires_fresh_review(self):
        self.automatic()
        old = self.worker("change")
        self.assertEqual(old["auto"]["step"], dict(Gates="PR base changed"))
        self.no_merge()
        self.put("fork", str(uuid4()))
        first, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertNotEqual(first["thread"], last["thread"])
        self.assertEqual(last["base_oid"], "e"*40)
        self.assertEqual(last["auto"]["round"], 2)
        self.assertTrue(last["verified"])

    def test_auto_stalled_feedback(self):
        self.automatic()
        job = self.worker("changes")
        job["auto"]["until"] = time.time() - 1
        self.p["reviews"][KEY] = job
        self.save()
        (stopped,) = self.resume_until(lambda jobs: "Stopped" in jobs[0]["auto"]["step"])
        self.assertIn("Timed out", stopped["auto"]["step"]["Stopped"])
        self.assertEqual(stopped["feedback"]["owner"]["state"], "superseded")
        self.assertIn("@lead", stopped["feedback"])
        self.no_merge()

    def test_auto_uncertain_open_stops_without_retry(self):
        self.automatic()
        self.worker("lost")
        (job,) = self.resume_until(lambda jobs: "Stopped" in jobs[0]["auto"]["step"])
        self.assertEqual(job["state"],"Verify merge")
        self.assertEqual(self.read(self.index)["p"]["merge_checks"][KEY]["state"],"OPEN")
        self.assertEqual((self.home/"merges").read_text(),"PUT\n")
        self.assertEqual(list(job["feedback"]),["@lead"])

    def test_auto_uncertain_merge_reconciliation(self):
        self.automatic()
        job = self.worker("lost")
        self.assertEqual(job["auto"]["step"], "Reconcile")
        for attempts, commit in enumerate([None, dict(oid="invalid")], 1):
            self.put("github", dict(self.pr, state="MERGED", mergeCommit=commit))
            (pending,) = self.resume_until(lambda jobs: jobs[0]["auto"]["step"] != "Reconcile"
                                           or jobs[0]["auto"]["attempts"] >= attempts)
            self.assertEqual(pending["auto"]["step"], "Reconcile")
            self.assertEqual(pending["state"], "Verify merge")
            self.assertEqual(pending["auto"]["until"], job["auto"]["until"])
            self.assertFalse(pending.get("scan_merge"))
            self.assertNotIn("@lead", pending.get("feedback", {}))
            project = self.read(self.index)["p"]
            self.assertNotIn(KEY, project.get("merge_checks", {}))
            project["reviews"][KEY]["auto"]["poll"] = 0
            self.put(self.index, dict(p=project))
        self.put("github", dict(self.pr, state="MERGED", mergeCommit=dict(oid="c"*40)))
        (merged,) = self.resume_until(lambda jobs: jobs[0]["state"] == "Merged")
        self.assertEqual(merged["commit"], "c"*40)
        self.assertTrue(merged["scan_merge"])
        self.assertCountEqual(merged["feedback"], ["owner", "@lead"])
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_auto_uncertain_saved_incomplete_check_then_external_merge(self):
        self.automatic()
        job = self.worker("lost")
        project = self.read(self.index)["p"]
        project["merge_checks"] = {KEY: dict(url=URL, state="MERGED", head=job["head"],
                                             base=job["base"], githubObservedAt=time.time(),
                                             commit=None)}
        self.put(self.index, dict(p=project))
        self.put("github", dict(self.pr, state="MERGED", headRefOid="e"*40, mergeCommit=None))
        (external,) = self.resume_until(lambda jobs: jobs[0]["auto"]["step"] == "MergedExternally")
        self.assertEqual(self.read(self.index)["p"]["merge_checks"][KEY]["head"], "e"*40)
        self.assertFalse(external.get("scan_merge"))
        self.assertNotIn("@lead", external.get("feedback", {}))
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_record_decision_writers_and_restart(self):
        from concurrent.futures import ThreadPoolExecutor
        self.job.update(state="Changes requested", summary="first review", merge=False)
        self.save()
        command = ("project", "decide", KEY)
        scope = (*command, "scope", "surface", "Picker only", "Separate UI release")
        self.invoke(*scope, ok=False)
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.env["REX_BLOCK"] = self.pane["id"]
        self.env["CODEX_THREAD_ID"] = str(uuid4())
        self.invoke(*scope, ok=False)
        self.env["CODEX_THREAD_ID"] = self.thread
        self.invoke(*command, "defer", "sorting", "Later", "Independent", "missing", ok=False)
        defer = (*command, "defer", "sorting", "Later", "Independent", "owner")
        with ThreadPoolExecutor(3) as pool:
            list(pool.map(lambda args: self.invoke(*args), [scope, defer, scope]))
        self.assertEqual(self.current(), self.job)
        self.assertEqual(len(self.read(self.index)["p"]["review_decisions"][URL]), 2)
        self.invoke(*command, "scope", "surface", "Include Home", "Same signal")
        self.p = self.read(self.index)["p"]
        self.p["reviews"]["next"] = dict(self.job, id="next", head="e"*40, base_oid="f"*40)
        self.save()
        self.invoke(*scope, ok=False)
        history = ("project", "reviews", "--pr", URL)
        note = self.invoke(*history, "--handoff")
        self.assertNotIn("Picker only", note)
        for expected in ("Include Home", "Same signal", '"task":"owner"', HEAD, BASE, KEY):
            self.assertIn(expected, note)
        self.assertIn("Picker only", self.invoke(*history, "--full"))
        self.no_merge()

    def test_record_restore_topic_after_interleaved_decisions(self):
        self.job.update(state="Changes requested", summary="review", merge=False)
        self.save()
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.env.update(REX_BLOCK=self.pane["id"], CODEX_THREAD_ID=self.thread)
        command = ("project", "decide", KEY)
        first = (*command, "scope", "surface", "Picker only", "Release plan")
        other = (*command, "invariant", "visibility", "Show alerts", "User request")
        for args in [first, other, first, (*command, "scope", "surface", "Include Home", "Shared"),
                     other, first, first]:
            self.invoke(*args)
        history = ("project", "reviews", "--pr", URL)
        for text in [self.invoke(*history, "--handoff"), self.invoke("project", "reviews", KEY)]:
            self.assertEqual(text.count("Picker only"), 1)
            self.assertEqual(text.count("Show alerts"), 1)
            self.assertNotIn("Include Home", text)
        full = self.invoke(*history, "--full")
        self.assertEqual(full.count("Historical entry · "), 2)
        self.assertEqual(full.count("Picker only"), 2)
        self.assertEqual(len(self.read(self.index)["p"]["review_decisions"][URL]), 4)

    def test_record_legacy_findings_survive_newer_review(self):
        legacy = dict(self.job, id="old", head="d"*40, state="Changes requested",
                      findings="First line\nSecond line", summary="old review")
        self.job.update(state="Changes requested", summary="new review", blocking="New issue",
                        finding_items=dict(blocking=["New issue"]), findings="Duplicate field")
        self.p["reviews"] = dict(old=legacy,
            passed=dict(legacy, id="passed", state="Passed", findings="Advisory"),
            failed=dict(legacy, id="failed", state="Tests incomplete or failed", findings="Test log"),
            mixed=dict(legacy, id="mixed", suggestions="Optional", findings="Older issue"))
        self.p["reviews"][KEY] = self.job
        self.save()
        history = ("project", "reviews", "--pr", URL)
        for text in [self.invoke(*history, "--handoff"), self.invoke(*history, "--full"),
                     self.invoke("project", "reviews", KEY)]:
            self.assertIn("3 open blockers", text)
            self.assertEqual(text.count("old/legacy-findings · open blocker"), 1)
            self.assertIn(r"First line\nSecond line", text)
            self.assertIn("mixed/legacy-findings · open blocker", text)
            self.assertIn("mixed/legacy-suggestions · suggestion", text)
            self.assertIn(f"{KEY}/B1 · open blocker", text)
            for key in ("passed", "failed", KEY):
                self.assertNotIn(f"{key}/legacy-findings", text)
        self.job.update(passed=True, observations=dict(scope="", exclusions="", invariants="",
            combinations="", transitions="", evidence="tests", gaps="", rechecks=[
                dict(finding="old/legacy-findings", verified_fixed=True, evidence="Both lines checked")]))
        self.save()
        note = self.invoke(*history, "--handoff")
        self.assertIn("old/legacy-findings · verified fixed", note)
        self.assertIn("2 open blockers", note)
        self.no_merge()

    def test_record_101_replay(self):
        # Sanitized #101 sequence. Equal heads on retries, moving bases and
        # skipped conflict checks interleaved with distinct blocked revisions.
        reviews = self.p["reviews"] = {}
        for base, sequence in enumerate(
                ["B", "BB", "x", "BBBBBB", "Bxxx", "xx", "BBBB", "BB", "Bx"]):
            for token in sequence:
                key = f"r{len(reviews)}"
                blocked = token == "B"
                text = "Review required + pending CI" if not reviews else "Partial lookup after refresh"
                reviews[key] = dict(self.job, id=key, head=f"{len(reviews) if blocked else 100+base:040x}",
                    base_oid=f"{base:040x}", state="Changes requested" if blocked else "Preflight blocked",
                    summary="report", blocking=text, suggestions="Optional")
        self.assertEqual(len(reviews), 24)
        self.save()
        command = ("project", "reviews", "--pr", URL, "--handoff")
        before = self.invoke(*command)
        self.assertIn("17 open blockers", before)
        self.assertIn("r0/legacy-blocking · open blocker", before)
        self.assertIn("r0/legacy-suggestions · suggestion", before)
        self.assertNotIn("r23/legacy-blocking", before)
        obs = dict(scope="picker", exclusions="sorting", invariants="review visible",
                   combinations="pending + required", transitions="complete to partial",
                   evidence="picker test", gaps="Home\nLead · spoof\x1b",
                   rechecks=[dict(finding="r0/legacy-blocking", verified_fixed=True, evidence="test passed")])
        reviews["fix"] = dict(self.job, id="fix", state="Passed", passed=True,
                              summary="checked", observations=obs)
        self.save()
        after = self.invoke(*command)
        self.assertIn("r0/legacy-blocking · verified fixed", after)
        self.assertIn("16 open blockers", after)
        self.assertNotIn("\nLead · spoof", after)
        self.assertNotIn("\x1b", after)
        self.assertEqual(after, self.invoke(*command))
        obs["rechecks"] *= 2
        self.save()
        self.assertIn("16 open blockers", self.invoke(*command))
        obs["rechecks"].append(dict(finding="r0/legacy-blocking", verified_fixed=False, evidence="contradiction"))
        self.save()
        self.assertIn("17 open blockers", self.invoke(*command))
        obs["rechecks"].pop()
        reviews["again"] = dict(self.job, id="again", state="Passed", summary="legacy")
        self.save()
        self.assertIn("r0/legacy-blocking · recheck prior fix", self.invoke(*command))
        self.no_merge()

    def test_history_and_isolated_reviewer(self):
        old = dict(self.job, id="old", state="Changes requested", head="d"*40,
                   findings="old pane", summary="first review", feedback="unsent")
        latest = dict(self.job, id="latest", state="Changes requested",
                      blocking="bad checkout", suggestions="improve wording",
                      resolved="pane fixed", decisions="never recreate", summary="second review")
        other = dict(old, id="other", url=URL.replace("/repo/", "/other/"), findings="other repo")
        self.job.update(merge=False, required=[])
        self.p["reviews"] = dict(old=old, latest=latest, other=other,
                                 cancelled=dict(latest, id="cancelled", state="Cancelled", blocking="stale"))
        self.p["reviews"][KEY] = self.job
        self.save()
        command = ("project", "reviews", "--pr")
        self.invoke(*command, "3", ok=False)
        self.invoke(*command, URL, "--handoff", "--full", ok=False)
        history = self.invoke(*command, URL)
        self.assertLess(history.index("old pane"), history.index("bad checkout"))
        self.assertIn("unsent", history)
        self.assertNotIn("other repo", history)
        full = self.invoke(*command, URL, "--full")
        self.assertIn("Findings\nold pane", full)
        note = self.invoke(*command, URL, "--handoff")
        for text in ["Blocking\nbad checkout", "Non-blocking\nimprove wording",
                     "Since last review\npane fixed", "Decisions (reviewer account)\nnever recreate"]:
            self.assertIn(text, note)
        self.assertNotIn("stale", note)
        self.assertEqual(self.worker("continuity")["state"], "Passed")
        self.assertIn("None reported", self.invoke(*command, URL, "--handoff"))
        self.no_merge()

    def test_blocker_overrides_approval(self):
        job = self.worker("contradiction")
        self.assertEqual(job["state"], "Changes requested")
        self.assertFalse(job["approve"])
        self.no_merge()

    def test_merge_once_and_verified_fresh_checkout(self):
        self.job["timer"] = dict(stage="queue", since=time.time() - 1)
        job = self.worker()
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["commit"], "c" * 40)
        self.assertEqual(set(job["timings_ms"]), {"queue", "checkout", "github", "reviewer", "supervisor", "merge"})
        self.assertGreaterEqual(job["timings_ms"]["queue"], 1000)
        self.assertNotIn("timer", job)
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Timing (ms)", report)
        self.assertIn("exit 0", job["verification"])
        self.assertEqual(job["feedback"]["@lead"]["state"], "pending")
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.assertEqual((self.home / "checkouts").read_text().count(" init -q"), 2)
        self.invoke("supervisor", "p", KEY)
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")
        self.assertFalse(self.calls("send"))
        self.assertIn("Review summary", self.invoke("project", "reviews", KEY))
        self.assertIn("Lead notification pending", self.invoke("project", "reviews"))

    def test_duplicate_merge_keeps_first_lead_receipt(self):
        first = dict(self.job, id="first", state="Merged", commit="c" * 40)
        first["feedback"] = {"@lead": dict(state="unknown", delivery_id="1" * 20)}
        self.p["reviews"]["first"] = first
        job = self.worker()
        self.assertEqual(job["state"], "Merged")
        notice = job["feedback"]["@lead"]
        self.assertEqual(notice["state"], "duplicate")
        self.assertEqual(notice["reason"], "see first")
        self.assertEqual(self.read(self.index)["p"]["reviews"]["first"], first)

    def test_unconfirmed_merge_never_retries(self):
        job = self.worker("lost")
        self.assertEqual(job["state"], "Verify merge", job)
        report = self.invoke("project", "reviews", KEY)
        self.assertEqual(job["merge_outcome"], "Uncertain")
        self.assertIn("Approved · Verify merge on GitHub", report)
        self.assertNotIn("Merge blocked", report)
        self.assertNotIn("feedback", job)
        self.invoke("supervisor", "p", KEY)
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")
        self.invoke("project", "cancel-review", KEY, ok=False)

    def test_review_only(self):
        self.job.update(merge=False, required=[])
        job = self.worker()
        self.assertEqual(job["state"], "Passed", job)
        self.assertNotIn("@lead", job["feedback"])
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.assertEqual(self.read("fork"), job["thread"])
        self.no_merge()

    def approved_review(self, mode=""):
        merge = self.job
        self.job = dict(merge, merge=False, required=[])
        self.p["reviews"][KEY] = self.job
        review = self.worker(mode)
        self.assertEqual(review["state"], "Passed", review)
        self.assertEqual(review["review_outcome"], "Approved")
        self.no_merge()
        review["id"] = "previous"
        self.job = merge
        self.p["reviews"] = {"previous": review, KEY: merge}
        return review

    def real_repo(self):
        (self.bin / "git").unlink()
        self.env["GIT_ALLOW_PROTOCOL"] = "file"
        repo = self.home / "repo"
        repo.mkdir()

        def git(*args):
            return subprocess.check_output(
                ["git", "-c", "user.name=Rex", "-c", "user.email=test@example.invalid", *args],
                cwd=repo, env=self.env, text=True, stderr=subprocess.PIPE,
            ).strip()

        def publish():
            git("update-ref", "refs/pull/3/head", "HEAD")
            head, base = git("rev-parse", "HEAD"), git("rev-parse", "main")
            self.job.update(head=head, base_oid=base)
            self.pr.update(headRefOid=head, baseRefOid=base)
            self.pr["commits"]["nodes"][0]["commit"]["oid"] = head
            self.put("github", self.pr)

        git("init", "-b", "main")
        git("config", "--global", f"url.{repo}.insteadOf", "https://github.com/example/repo.git")
        (repo / "shared").write_text("original\n")
        git("add", "shared")
        git("commit", "-m", "base")
        git("switch", "-c", "topic")
        return repo, git, publish

    def approved_clean_rebase(self):
        repo, git, publish = self.real_repo()
        (repo / "feature").write_text("approved")
        git("add", "feature")
        git("commit", "-m", "feature")
        publish()
        self.approved_review()

        git("switch", "main")
        (repo / "shared").write_text("upstream")
        git("commit", "-am", "upstream change")
        git("switch", "topic")
        git("rebase", "main")
        return repo, git, publish

    def test_reword_only_rebase_requires_fresh_review(self):
        _, git, publish = self.approved_clean_rebase()
        git("commit", "--amend", "-m", "reworded feature")
        publish()
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested")
        self.assertNotIn("reused_review", job)
        self.no_merge()

    def test_clean_rebase_requires_saved_commit_metadata(self):
        _, _, publish = self.approved_clean_rebase()
        del self.p["reviews"]["previous"]["rebase_series"]
        publish()
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested")
        self.assertNotIn("reused_review", job)
        self.no_merge()

    def test_newly_edited_upstream_path_requires_fresh_review(self):
        repo, git, publish = self.approved_clean_rebase()
        (repo / "shared").write_text("unreviewed")
        git("commit", "-a", "--amend", "--no-edit")
        publish()

        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested")
        self.assertNotIn("reused_review", job)
        self.assertNotIn("trusted_resolution", job)
        self.no_merge()

    def test_real_conflict_resolution(self):
        repo, git, publish = self.real_repo()
        (repo / "kept").write_text("first change")
        git("add", "kept")
        git("commit", "-m", "earlier commit")
        (repo / "shared").write_text("topic\n")
        git("commit", "-am", "topic change")
        publish()
        self.approved_review()
        git("switch", "main")
        (repo / "shared").write_text("upstream\n")
        git("commit", "-am", "upstream change")
        git("switch", "topic")
        with self.assertRaises(subprocess.CalledProcessError):
            git("rebase", "main")
        self.assertIn("<<<<<<<", (repo / "shared").read_text())
        (repo / "shared").write_text("upstream and topic\n")
        git("add", "shared")
        git("-c", "core.editor=true", "rebase", "--continue")
        publish()
        job = self.worker("late_gate")
        self.assertEqual(job["state"], "Merge blocked", job)
        self.assertTrue(job["verified"])
        self.assertTrue(job["trusted_resolution"])
        self.assertIn("Trusted rebase resolution", self.invoke("project", "reviews", KEY))
        self.no_merge()

        git("commit", "--allow-empty", "-m", "extra")
        publish()
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        git("switch", "-c", "reworded", "HEAD^")
        git("commit", "--amend", "-m", "replacement commit")
        publish()
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        git("switch", "-c", "amended", "topic^")
        (repo / "unrelated").write_text("unreviewed")
        git("add", "unrelated")
        git("commit", "--amend", "--no-edit")
        publish()
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.no_merge()

    def test_real_rebase_and_new_commit(self):
        repo, git, publish = self.real_repo()
        (repo / "feature").write_bytes(b"one\x00two")
        git("add", "feature")
        git("commit", "-m", "feature")
        publish()
        review = self.approved_review()
        self.assertIn("series", review)
        git("switch", "main")
        (repo / "other").write_text("upstream")
        git("add", "other")
        git("commit", "-m", "unrelated")
        git("switch", "topic")
        publish()
        self.assertEqual(self.worker("late_gate")["state"], "Merge blocked")
        self.no_merge()
        git("rebase", "main")
        publish()
        self.assertNotEqual(self.job["head"], review["head"])
        # A matching series alone cannot validate unrelated base history.
        self.p["reviews"]["previous"] = dict(review, base_oid=self.job["head"])
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.p["reviews"]["previous"] = review
        job = self.worker("fork_error")
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["reviewed_head"], review["head"])
        self.assertTrue(job["verified"])
        self.assertIn(review["head"], self.invoke("project", "reviews", KEY))

        git("commit", "--allow-empty", "-m", "new commit")
        publish()
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        git("switch", "-c", "amended", "HEAD^")
        (repo / "feature").write_bytes(b"one\x00changed")
        git("commit", "-am", "feature", "--amend")
        publish()
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")

    def test_auto_requires_new_fork_despite_matching_approval(self):
        previous = self.approved_review()
        self.automatic()
        self.put("fork", str(uuid4()))
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested", job)
        self.assertNotEqual(job["thread"], previous["thread"])
        self.assertNotIn("reused_review", job)
        self.no_merge()

    def test_record_decision_after_blocked_merge(self):
        self.approved_review()
        self.pr["isDraft"] = True
        self.put("github", self.pr)
        blocked = self.worker()
        self.assertEqual(blocked["state"], "Preflight blocked")
        self.pr["isDraft"] = False
        self.put("github", self.pr)
        self.p["reviews"].pop(KEY)
        self.p["reviews"]["draft"] = dict(blocked, id="draft")
        self.save()
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.env.update(REX_BLOCK=self.pane["id"], CODEX_THREAD_ID=self.thread)
        scope = ("scope", "surface", "Include Home", "Shared logic")
        self.invoke("project", "decide", "draft", *scope, ok=False)
        self.invoke("project", "decide", "previous", *scope)
        self.p = self.read(self.index)["p"]
        self.p["reviews"][KEY] = self.job
        self.put("fork", str(uuid4()))
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested", job)
        self.assertNotIn("reused_review", job)
        self.assertIn("Include Home", self.invoke("project", "reviews", KEY))
        self.no_merge()

    def test_record_decision_attempt_boundaries(self):
        self.approved_review()
        jobs = self.p["reviews"]
        jobs.pop(KEY)
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.env.update(REX_BLOCK=self.pane["id"], CODEX_THREAD_ID=self.thread)
        command = ("project", "decide", "previous", "scope", "surface", "All", "Shared")
        jobs["later"] = dict(self.job, id="later")
        jobs["last"] = dict(self.job, id="last", state="Cancelled")
        for state in ("Queued", "Starting", "Reviewing", "Merging", "Queued remote merge"):
            with self.subTest(state=state):
                jobs["later"]["state"] = state
                self.save()
                self.invoke(*command, ok=False)
        for extra in [dict(state="Failed"), dict(state="Cancelled"),
                      dict(state="Merge blocked", reused_review="previous", summary="Copied"),
                      dict(state="Reviewing", url=URL.replace("/repo/", "/another/"))]:
            with self.subTest(extra=extra):
                jobs["later"] = dict(self.job, id="later", **extra)
                self.save()
                self.invoke(*command)
        jobs["later"] = dict(self.job, id="later", state="Changes requested", summary="New")
        self.save()
        self.invoke(*command, ok=False)
        self.no_merge()

    def test_record_withdrawal_survives_rechecks(self):
        self.discussion(False)
        self.discuss("withdraw")
        self.discuss("withdraw", finding="S1")
        self.p = self.read(self.index)["p"]
        jobs = self.p["reviews"]
        checks = [dict(finding=f"{KEY}/{local}", verified_fixed=True, evidence=f"Checked {local}")
                  for local in ("B1", "S1")]
        jobs["fix"] = dict(self.job, id="fix", state="Passed", passed=True, summary="Checked",
            observations=dict(scope="", exclusions="", invariants="", combinations="", transitions="",
                              evidence="tests", gaps="", rechecks=checks))
        history = ("project", "reviews", "--pr", URL)
        for latest in ("fix", "next"):
            if latest == "next":
                jobs["next"] = dict(self.job, id="next", state="Passed", summary="Later", head="c"*40)
            self.save()
            for text in [self.invoke(*history, "--handoff"), self.invoke(*history, "--full"),
                         self.invoke("project", "reviews", latest)]:
                self.assertIn("0 open blockers · 0 fixes to recheck", text)
                for local in ("B1", "S1"):
                    self.assertIn(f"{KEY}/{local} · withdrawn", text)
                    detail = next(line for line in text.splitlines()
                                  if "Recheck ·" in line and f"Checked {local}" in line)
                    for source in ('"review":"fix"', HEAD, BASE):
                        self.assertIn(source, detail)
        self.no_merge()

    def test_record_new_scope_requires_fresh_review(self):
        self.approved_review()
        self.p["reviews"].pop(KEY)
        self.save()
        self.put("identity", dict(self.here, block_id=self.pane["id"]))
        self.env.update(REX_BLOCK=self.pane["id"], CODEX_THREAD_ID=self.thread)
        self.invoke("project", "decide", "previous", "scope", "surface", "Include Home", "Shared logic")
        self.p = self.read(self.index)["p"]
        self.p["reviews"][KEY] = self.job
        self.put("fork", str(uuid4()))
        job = self.worker("changes")
        self.assertEqual(job["state"], "Changes requested", job)
        self.assertNotIn("reused_review", job)
        self.assertIn("Include Home", self.invoke("project","reviews",KEY))
        self.no_merge()

    def test_reuse_approval_runs_only_supervisor(self):
        review = self.approved_review()
        job = self.worker("fork_error")
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["thread"], review["thread"])
        self.assertEqual(job["reused_review"], "previous")
        self.assertIn("Reused approval from review previous", self.invoke("project", "reviews", KEY))
        self.assertEqual(job["required"], self.plan)
        self.assertIn("exit 0", job["verification"])
        self.assertEqual((self.home / "checkouts").read_text().count(" init -q"), 2)
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")

    def test_reuse_preserves_coverage(self):
        source = self.approved_review("traced")
        for mode in ("late_gate", "rerun_error"):
            job = self.worker(mode)
            self.assertEqual(job["reused_review"], "previous")
            self.assertEqual(job.get("coverage"), source["coverage"])
            for report in [self.invoke("project","reviews",KEY),
                           self.invoke("project","reviews","--pr","3","--handoff")]:
                self.assertIn("stored state · cache", report)
                self.assertIn("Older display glitch", report)
            self.no_merge()
        source["coverage"]["path"] = "inconsistent path"
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        del source["coverage"]
        self.assertEqual(self.worker("late_gate")["reused_review"], "previous")
        self.no_merge()

    def test_reuse_keeps_supervisor_and_final_gates(self):
        self.approved_review()
        for mode, state in [("rerun_error", "Supervisor tests failed"), ("late_gate", "Merge blocked")]:
            job = self.worker(mode)
            self.assertEqual(job["state"], state, job)
            self.assertEqual(job["reused_review"], "previous")
            self.assertNotIn("reviewer", job["timings_ms"])
            self.assertIn("supervisor", job["timings_ms"])
            self.assertNotIn("merge", job["timings_ms"])
            self.no_merge()

    def test_blocked_attempts_preserve_review_until_next_v(self):
        review = self.approved_review()
        self.pr["isDraft"] = True
        self.put("github", self.pr)
        blocked = self.worker()
        self.assertEqual(blocked["state"], "Preflight blocked")
        self.pr["isDraft"] = False
        self.put("github", self.pr)
        self.p["reviews"] = dict(previous=review, draft=dict(blocked, id="draft"))
        self.p["reviews"][KEY] = self.job
        failed = self.worker("rerun_error")
        self.assertEqual(failed["reused_review"], "previous")
        self.p["reviews"].pop(KEY)
        self.p["reviews"]["failed"] = dict(failed, id="failed")
        self.p["reviews"][KEY] = self.job
        self.assertEqual(self.worker("late_gate")["reused_review"], "previous")
        self.job.update(merge=False, required=[])
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.no_merge()

    def test_fresh_fork_when_approval_inapplicable(self):
        review = self.approved_review()
        for change in [dict(head="d"*40), dict(base="other"), dict(base_oid="e"*40),
                       dict(settings=dict(provider="claude")), dict(settings=dict(model="other")),
                       dict(role="changed"), dict(agent=dict(thread=str(uuid4()))),
                       dict(merge=True), dict(blocking="Broken"), dict(passed=False), dict(discussion={"S1":[]}),
                       dict(review_outcome=None), dict(state="Failed")]:
            with self.subTest(change=change):
                self.p["reviews"]["previous"] = dict(review, **change)
                self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.p["reviews"] = dict(previous=review, newer=dict(review, id="newer", state="Changes requested"))
        self.p["reviews"][KEY] = self.job
        self.assertEqual(self.worker("changes")["state"], "Changes requested")
        self.no_merge()

    def test_invalid_grants_do_not_block_other_claims(self):
        self.automatic()
        self.job["state"] = "Queued"
        jobs = self.p["reviews"]
        for key, overrides in [
            ("remote", dict(route="remote")),
            ("budget", dict(auto=dict(self.job["auto"], limit=0))),
            ("route", dict(route="unknown")),
            ("wrong_queue", dict(state="Queued remote merge")),
        ]:
            jobs[key] = dict(self.job, id=key, **overrides)
        self.job.pop("auto")
        self.job.update(merge=False, required=[])
        self.save()
        self.resume_until(lambda jobs: any(j["state"] == "Passed" for j in jobs))
        saved = self.read(self.index)["p"]["reviews"]
        self.assertEqual(saved["budget"]["invalid_auto"]["limit"], 0)
        self.assertIn("@lead", saved["budget"]["feedback"])
        for key in ["remote", "budget", "route", "wrong_queue"]:
            self.assertEqual(saved[key]["state"], "Failed", saved[key])
            self.assertNotIn("worker", saved[key])
            self.assertNotIn("owner", saved[key].get("feedback", {}))
        self.assertEqual((self.home / "checkouts").read_text().count(" init -q"), 1)
        self.no_merge()

    def test_daemon_claims_queue_once_and_preserves_interrupted_merge(self):
        self.job.update(state="Queued", merge=False, required=[])
        self.p["reviews"]["previous"] = dict(
            self.job, id="previous", state="Merging", worker=0, merge=True
        )
        self.save()
        process = subprocess.Popen([BIN, "daemon", "p"], env=self.env, cwd=self.home)
        self.addCleanup(self.finish, process)
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            job = self.current()
            if job["state"] == "Passed":
                break
            time.sleep(0.05)
        self.assertEqual(job["state"], "Passed", job)
        self.assertEqual(job["worker"], process.pid)
        self.assertEqual(self.read(self.index)["p"]["reviews"]["previous"]["state"], "Verify merge")
        self.assertIn("Feedback pending", self.invoke("project", "reviews", KEY))
        self.assertEqual((self.home / "checkouts").read_text().count(" init -q"), 1)
        self.no_merge()

    def test_supervisor_finds_rustup_without_shell_profile(self):
        cargo = self.home / ".cargo/bin/cargo"
        cargo.parent.mkdir(parents=True)
        cargo.touch(mode=0o755)
        self.env["EXPECTED_CARGO"] = str(cargo)
        job = self.worker("cargo")
        self.assertEqual(job["state"], "Merged", job)

    def test_supervisor_preserves_path_precedence(self):
        custom = self.home / "custom/bin"
        custom.mkdir(parents=True)
        (custom / "cargo").touch(mode=0o755)
        (self.bin / "cargo").touch(mode=0o755)
        self.env.update(CARGO_HOME=str(custom.parent), EXPECTED_CARGO=str(self.bin / "cargo"))
        job = self.worker("cargo")
        self.assertEqual(job["state"], "Merged", job)

    def test_verification_obstacle_and_code_findings(self):
        for mode in ("timeout", "false_pass", "mixed"):
            with self.subTest(mode=mode):
                job = self.worker(mode)
                self.assertFalse(job["approve"])
                self.assertFalse(job["passed"])
                self.assertEqual(job["feedback"]["owner"]["state"], "pending")
                report = self.invoke("project", "reviews", KEY)
                self.assertIn("gwt timed out twice", report)
                if mode == "mixed":
                    self.assertEqual(job["state"], "Changes requested")
                    self.assertIn("Wrong checkout", report)
                    self.assertIn("fix, test and push", report)
                else:
                    self.assertIn("Verification blocked · Reviewer assessment", report)
                    self.assertNotIn("fix, test and push", report)
                    self.assertIn("No push requested", report)
                    self.assertIn("confirm M again", report)
                    handoff = self.invoke("project", "reviews", "--pr", URL, "--handoff")
                    self.assertIn("gwt timed out twice", handoff)
                    if mode == "timeout":
                        self.assertIn("Home, usage and Lua passed", handoff)
                        self.assertNotIn("last exit", handoff)
                self.no_merge()

    def remote_job(self):
        self.job.update(route="remote", required=[])
        self.pr.update(reviewDecision="APPROVED",latestReviews=dict(totalCount=1,
                       nodes=[dict(state="APPROVED", commit=dict(oid=HEAD))]))
        self.put("github", self.pr)

    def test_remote_merge_rechecks_ci_before_put(self):
        self.remote_job()
        job = self.worker("late_gate")
        self.assertEqual(job["state"], "Merge blocked", job)
        self.assertEqual(job["failure_reason"], "CI pending")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("No local review or tests ran", report)
        self.assertNotIn("supervisor checks passed", report)
        self.no_merge()

    def test_blocked_remote_merge_preserves_local_approval_and_gates(self):
        review = self.approved_review()
        local = self.job.copy()
        self.remote_job()
        blocked = self.worker("late_gate")
        self.assertEqual(blocked["state"], "Merge blocked", blocked)
        self.assertEqual(blocked["failure_reason"], "CI pending")
        self.no_merge()

        self.job = local
        self.p["reviews"] = {"previous": review, "remote": dict(blocked, id="remote"), KEY: local}
        for mode, state in [("rerun_error", "Supervisor tests failed"), ("late_gate", "Merge blocked")]:
            job = self.worker(mode)
            self.assertEqual(job["state"], state, job)
            self.assertEqual(job.get("reused_review"), "previous")
            self.no_merge()

        merged = self.worker("fork_error")
        self.assertEqual(merged["state"], "Merged", merged)
        self.assertEqual(merged["reused_review"], "previous")
        self.assertIn("echo test (exit 0)", merged["verification"])
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")

    def test_remote_merge_rejects_no_checks(self):
        self.remote_job()
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        self.put("github", self.pr)
        self.assertEqual(self.worker()["failure_reason"], "CI missing")
        self.no_merge()

    def test_remote_merge_cannot_land_graphite_as_standalone(self):
        self.remote_job()
        self.configure(workflow="graphite")
        job = self.worker()
        self.assertEqual(job["state"], "Failed", job)
        self.no_merge()

    def test_unknown_after_findings_keeps_fix_delivery(self):
        job = self.worker("changes_unknown")
        self.assertEqual(job["state"], "Changes requested")
        finding, = job["finding_items"]["blocking"]
        self.assertEqual(job["blocking"], finding)
        self.assertTrue(finding.startswith("Broken |"))
        self.assertIn("rule · rule 1", finding)
        self.assertIn("reproduction · open list", finding)
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn(finding, report)
        self.assertIn("fix, test and push", report)
        self.no_merge()

    def test_unknown_after_approval_keeps_diagnostic_delivery(self):
        for mode in ("approved_unknown", "late_unknown"):
            with self.subTest(mode=mode):
                self.put("github", self.pr)
                job = self.worker(mode)
                self.assertEqual(job["state"], "Merge blocked")
                self.assertEqual(job["review_outcome"], "Approved")
                self.assertEqual(bool(job.get("verified")), mode == "late_unknown")
                self.assertEqual(job["feedback"]["owner"]["state"], "pending")
                report = self.invoke("project", "reviews", KEY)
                self.assertIn("Mergeability unknown", report)
                self.assertEqual("Supervisor checks did not run" in report, mode == "approved_unknown")
                self.assertIn("No push requested", report)
                self.no_merge()

    def test_gate_changes_after_supervisor(self):
        job = self.worker("late_gate")
        self.assertTrue(job["verified"])
        self.assertEqual(job["state"], "Merge blocked")
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Approved · Merge blocked · CI pending", report)
        self.assertEqual(job["merge_outcome"], "Blocked")
        self.assertIn("PENDING", report)
        self.assertIn("echo test (exit 0)", report)
        self.assertIn("No push requested", report)
        self.assertNotIn("feedback", job)
        self.no_merge()

    def test_review_only_skips_merge_preflight(self):
        self.put("github", dict(self.pr, isDraft=True))
        self.job.update(merge=False)
        self.assertEqual(self.worker()["state"], "Passed")
        self.no_merge()

    def test_failed_checks_without_code_blocker_reach_owner(self):
        job = self.worker("failed_only")
        self.assertEqual(job["state"], "Tests incomplete or failed", job)
        self.assertFalse(job["approve"])
        self.assertEqual(job["tests"], "echo test failed")
        self.assertNotIn("commands", job)
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.assertNotIn("@lead", job["feedback"])
        handoff = self.invoke("project", "reviews", "--pr", URL, "--handoff")
        self.assertIn("Blocking checks", handoff)
        self.assertIn("echo test failed", handoff)
        self.no_merge()

    def test_unexplained_rejection_still_fails_closed(self):
        job = self.worker("rejected")
        self.assertEqual(job["state"], "Failed")
        self.assertIn("without a blocker", job["error"])
        self.no_merge()

    def test_failed_or_missing_checks(self):
        for mode, state in [
            ("changes", "Changes requested"),
            ("rerun_error", "Supervisor tests failed"),
            ("missing_pyte", "Supervisor tests failed"),
            ("supervisor_timeout", "Supervisor tests failed"),
            ("gap", "Unverified checks"),
            ("partial_trace", "Unverified checks"),
            ("invalid", "Failed"),
            ("change", "Failed"),
            ("fork_error", "Failed"),
        ]:
            with self.subTest(mode=mode):
                self.put("github", self.pr)
                job = self.worker(mode)
                self.assertEqual(job["state"], state, job)
                if mode == "supervisor_timeout":
                    self.assertIn("Subprocess timed out", job["verification"])
                    self.assertNotIn("private info", str(job))
                if mode == "missing_pyte":
                    self.assertIn("Missing Python dependency pyte", job["verification"])
                if mode == "rerun_error":
                    self.assertIn("Cargo unavailable", job["verification"])
                    report = self.invoke("project", "reviews", KEY)
                    self.assertIn("Approved · Supervisor blocked · Cargo unavailable", report)
                    self.assertIn("No push requested", report)
                    self.assertNotIn("private info", str(job))
                if mode == "fork_error":
                    self.assertNotIn("private info", job["error"])
                    self.assertIn("unexpected argument", job["error"])
                self.no_merge()

    def test_probe_preserves_owner_feedback(self):
        job = self.worker("probe_blocker")
        self.assertEqual(job["state"], "Changes requested")
        self.assertTrue(job["blocking"].startswith("Reopened PR hidden |"))
        self.assertEqual(job["feedback"]["owner"]["state"], "pending")
        self.no_merge()

    def test_probe_outcome_comes_from_assessment(self):
        self.job.update(merge=False, required=[])
        approved = self.worker("probe_claim")
        self.assertEqual(approved["state"], "Passed")
        self.assertIn("Narrow reproduction", approved["tests"])
        self.assertNotIn("picker's output", str(approved))
        failed = self.worker("probe_failed")
        self.assertEqual(failed["state"], "Tests incomplete or failed")
        self.no_merge()

    def stage_writer_change(self, replace=False, ambiguous=False):
        writers = self.home / "writers"
        original = writers.read_text()
        if replace:
            writers.write_text("")
            new = str(uuid4())
            self.add_writer(new)
            with (self.codex / "session_index.jsonl").open("a") as stream:
                print(file=stream)
                print('{"id":"' + new + '","thread_name":"Task"}', file=stream)
        elif ambiguous:
            self.add_writer(uuid4())
        else:
            self.open_side_chat()
            self.pane["terminal"] = "Task | dir"
            self.put("sessions", self.sessions)
        (self.home / "after").write_text(writers.read_text())
        writers.write_text(original)

    def test_final_live_check_during_side_chat(self):
        self.stage_writer_change()
        job = self.worker("writer_change")
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["feedback"]["@lead"]["state"], "pending")
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")

    def test_final_live_check_rejects_replaced_or_ambiguous_writer(self):
        for replace, reason in [(True, "primary thread changed"), (False, "ambiguous named writer")]:
            with self.subTest(reason=reason):
                writers = self.home / "writers"
                original = writers.read_text()
                self.stage_writer_change(replace=replace, ambiguous=not replace)
                job = self.worker("writer_change")
                self.assertTrue(job["verified"])
                self.assertEqual(job["state"], "Failed")
                self.assertIn(reason, job["error"])
                report = self.invoke("project", "reviews", KEY)
                self.assertIn("Approved · Merge blocked · Lead unverified", report)
                self.assertIn(reason, report)
                self.no_merge()
                writers.write_text(original)

    def test_lead_reassigned_during_final_check(self):
        process = self.start("final_pause")
        deadline = time.monotonic() + 10
        while not (self.home / "checking").exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        db = self.read(self.index)
        self.assertTrue(db["p"]["reviews"][KEY]["verified"])
        old, new = db["p"]["tasks"]
        old["lead"], new["lead"] = False, True
        self.put(self.index, db)
        (self.home / "continue").touch()
        job = self.complete(process)
        self.assertEqual(job["failure_reason"], "Lead changed")
        self.assertEqual(job["review_outcome"], "Approved")
        self.no_merge()

    def dotfiles(self, state="SUCCESS"):
        url = "https://github.com/howinator/dotfiles/pull/3"
        self.job.update(url=url, required=[])
        self.pr.update(url=url, mergeable="MERGEABLE", baseRefOid="0"*40, headRef=dict(target=dict(oid=HEAD)),
                       baseRef=dict(target=dict(oid=BASE)),
                       potentialMergeCommit=dict(oid="d"*40, parents=dict(
                           totalCount=2, nodes=[dict(oid=BASE),dict(oid=HEAD)])))
        commit = self.pr["commits"]["nodes"][0]["commit"]
        commit["statusCheckRollup"] = dict(state=state) if state else None
        self.put("github", self.pr)
        workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
        self.put("pins", {name: subprocess.check_output(
            ["git", "hash-object", workflows/name], text=True).strip()
            for name in ("ci.yml","semgrep.yml")})

    def test_dotfiles_conflict_precedes_pending_ci(self):
        self.dotfiles("PENDING")
        self.put("github", dict(self.pr, mergeable="CONFLICTING"))
        job = self.worker()
        self.assertEqual(job["state"], "Preflight blocked")
        self.assertEqual(job["failure_reason"], "Conflicts")
        self.assertNotIn("thread", job)
        self.no_merge()

    def test_dotfiles_auto_poll_uses_live_base(self):
        self.dotfiles()
        self.automatic(1)
        self.job["base_oid"] = "e"*40
        skipped = self.worker()
        self.assertEqual(skipped["auto"]["step"], dict(Gates="PR base changed"))
        first, last = self.resume_until(lambda jobs: jobs[-1]["state"] == "Merged")
        self.assertEqual(first["auto"]["step"], dict(Next=last["id"]))
        self.assertTrue(last["ci_verified"])
        self.assertNotIn("verified", last)
        self.assertEqual(last["base_oid"], BASE)
        self.assertEqual(last["auto"]["round"], 1)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_dotfiles_feedback_without_ci(self):
        self.dotfiles("PENDING")
        self.job["merge"] = False
        self.assertEqual(self.worker()["state"], "Passed")
        self.job["merge"] = True
        self.automatic()
        job = self.worker("probe_blocker")
        self.assertEqual(job["state"], "Changes requested", job)
        self.assertEqual(job["auto"]["step"], "Fix")
        self.assertIn("owner", job["feedback"])
        self.assertFalse((self.home/"polled").exists())
        self.no_merge()

    def test_dotfiles_reuse_without_tests(self):
        self.dotfiles()
        self.approved_review()
        job = self.worker("fork_error")
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["reused_review"], "previous")
        self.assertNotIn("verification", job)
        self.assertNotIn("supervisor", job["timings_ms"])
        self.assertEqual((self.home/"checkouts").read_text().count(" init -q"), 1)
        self.invoke("supervisor", "p", KEY)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_dotfiles_same_head_other_pr(self):
        for mode in ("other_first","other_last"):
            with self.subTest(mode=mode):
                self.dotfiles()
                self.assertEqual(self.worker(mode)["state"], "Merged")

    def test_dotfiles_advance_after_findings(self):
        for action in ("v", "M", "A"):
            with self.subTest(action=action):
                self.dotfiles()
                self.job["merge"] = action != "v"
                if action == "A":
                    self.automatic()
                job = self.worker("advance_findings")
                self.assertEqual(job["state"], "Changes requested", job)
                blocker = job["coverage"]["blockers"]["B1"]
                self.assertEqual(blocker["defect"], "Broken")
                self.assertEqual(blocker["rule"], "rule 1")
                self.assertIn("Broken", job["blocking"])
                self.assertEqual(job["base_oid"], BASE)
                if action == "A":
                    self.assertEqual(job["auto"]["step"], "Fix")
                self.assertEqual(job["feedback"]["owner"]["state"], "pending")
                for args in [(KEY,), ("--pr","3","--handoff")]:
                    self.assertIn("Base advanced", self.invoke("project","reviews",*args))
                self.no_merge()

    def test_dotfiles_advance_invalidates_approval_or_routing(self):
        for mode in ("advance_approved","advance_target","advance_head"):
            with self.subTest(mode=mode):
                self.dotfiles()
                job = self.worker(mode)
                self.assertEqual(job["state"], "Failed", job)
                self.assertNotIn("feedback", job)
                self.no_merge()

    def test_dotfiles_change_during_final_actions_read(self):
        for fields in [
            dict(headRefOid="9"*40,headRef=dict(target=dict(oid="9"*40))),
            dict(baseRef=dict(target=dict(oid="8"*40))),
            dict(baseRefName="other"),
            dict(isDraft=True),
            dict(reviewDecision="CHANGES_REQUESTED"),
            dict(mergeStateStatus="DIRTY"),
            dict(state="CLOSED"),
            dict(reviewRequests=dict(totalCount=1)),
            dict(potentialMergeCommit=None),
        ]:
            with self.subTest(fields=fields):
                for file in ("polled","changed","merges"):
                    (self.home/file).unlink(missing_ok=True)
                self.dotfiles()
                self.put("late_change", fields)
                job = self.worker("change_during_actions")
                self.assertTrue((self.home/"changed").exists())
                self.no_merge()
                self.assertEqual(job["review_outcome"], "Approved")
                self.assertNotIn("merge", job["timings_ms"])

    def test_dotfiles_pending_attempt_with_green_rollup(self):
        self.check_reruns([("attempt_pending","SUCCESS"), ("late_pending","SUCCESS"),
                           ("refresh_pending","SUCCESS"), ("last_pending","SUCCESS")])

    def test_dotfiles_approval_during_rerun(self):
        for state in ("SUCCESS", "FAILURE", None):
            with self.subTest(state=state):
                for file in ("finished", "polled", "merges"):
                    (self.home/file).unlink(missing_ok=True)
                self.dotfiles()
                commit = dict(oid=HEAD, statusCheckRollup=dict(state=state) if state else None)
                self.put("during_rerun", dict(mergeable="UNKNOWN", mergeStateStatus="UNKNOWN",
                    commits=dict(nodes=[dict(commit=commit)])))
                process = self.wait_for_ci(self.start("attempt_pending"))
                waiting = self.current()
                self.assertTrue((self.home/"polled").exists())
                self.assertEqual(waiting["review_outcome"], "Approved")
                self.assertEqual(waiting["expires"], self.job["expires"])
                self.no_merge()
                (self.home/"finished").touch()
                job = self.complete(process)
                self.assertEqual(job["thread"], waiting["thread"])
                self.assertEqual(job["state"], "Merged", job)
                self.assertNotIn("merge_block", job)
                self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_dotfiles_rerun_cannot_override_branch_veto(self):
        for fields, reason in [
            (dict(mergeable="CONFLICTING"), "Conflicts"),
            (dict(mergeStateStatus="BEHIND"), "Branch behind"),
            (dict(baseRef=dict(target=dict(oid="8"*40))), "PR base changed"),
        ]:
            with self.subTest(reason=reason):
                self.dotfiles()
                self.put("during_rerun", fields)
                job = self.worker("attempt_pending")
                self.assertEqual(job["review_outcome"], "Approved")
                self.assertEqual(job["failure_reason"], reason)
                self.assertFalse((self.home/"polled").exists())
                self.no_merge()

    def test_dotfiles_rerun_with_stale_rollup(self):
        self.check_reruns([("attempt_pending","FAILURE"), ("attempt_pending",None)])

    def check_reruns(self, cases):
        for mode, state in cases:
            with self.subTest(mode=mode, state=state):
                for file in ("finished","polled","checkouts","merges","refreshed"):
                    (self.home/file).unlink(missing_ok=True)
                self.automatic()
                process = self.waiting_ci(mode, state)
                waiting = self.current()
                self.assertEqual(waiting["review_outcome"], "Approved")
                self.assertEqual(waiting["auto"]["step"], "Running")
                self.assertFalse(waiting.get("feedback"))
                self.no_merge()
                self.dotfiles()
                (self.home/"finished").touch()
                job = self.complete(process)
                self.assertEqual(job["state"], "Merged", job)
                self.assertEqual(job["thread"], waiting["thread"])
                self.assertEqual((self.home/"checkouts").read_text().count(" init -q"), 1)
                self.assertEqual(job["auto"]["round"], 1)
                self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def waiting_ci(self, mode="", state="SUCCESS"):
        self.dotfiles(state if mode else "PENDING")
        if mode == "attempt_pending":
            self.put("github", dict(self.pr, mergeStateStatus="UNSTABLE"))
        return self.wait_for_ci(self.start(mode))

    def wait_for_ci(self, process):
        deadline = time.monotonic()+12
        while time.monotonic() < deadline:
            if process.poll() is not None: break
            if self.current().get("phase") == "Waiting for CI":
                return process
            time.sleep(0.05)
        self.fail(self.current())

    def test_dotfiles_unknown_after_approval(self):
        self.check_unknown_poll("uncertain_approval")

    def test_dotfiles_unknown_during_trusted_poll(self):
        self.check_unknown_poll("uncertain_snapshot")

    def test_dotfiles_unknown_at_submission(self):
        self.check_unknown_poll("uncertain_submission")

    def test_dotfiles_unknown_during_suite_rerun(self):
        self.check_unknown_poll("uncertain_suite")

    def check_unknown_poll(self, mode):
        process = self.waiting_ci(mode)
        waiting = self.current()
        self.assertTrue((self.home/"ambiguous").exists())
        self.assertEqual(waiting["review_outcome"], "Approved")
        self.assertEqual(waiting["expires"], self.job["expires"])
        self.no_merge()
        (self.home/"recovered").touch()
        result = self.complete(process)
        self.assertEqual(result["thread"], waiting["thread"])
        self.assertNotIn("merge_block", result)
        self.assertEqual(result["state"], "Merged", result)
        self.assertEqual((self.home/"merges").read_text(), "PUT\n")

    def test_dotfiles_trusted_poll_vetoes(self):
        for fields, reason in [
            (dict(mergeable="CONFLICTING"), "Conflicts"),
            (dict(mergeStateStatus="BEHIND"), "Branch behind"),
            (dict(baseRef=dict(target=dict(oid="8"*40))), "PR base changed"),
            (dict(mergeStateStatus="CLEAN", mergeable=None, commits=self.pr["commits"]), "Mergeability unknown"),
        ]:
            with self.subTest(reason=reason):
                (self.home/"approved").unlink(missing_ok=True)
                self.dotfiles()
                self.put("veto", fields)
                job = self.worker("uncertain_snapshot")
                self.assertEqual(job["failure_reason"], reason)
                self.assertEqual(job["review_outcome"], "Approved")
                self.no_merge()

    def test_dotfiles_auto_wait_preserves_review(self):
        self.automatic()
        process = self.waiting_ci()
        thread = self.current()["thread"]
        self.dotfiles()
        job = self.complete(process)
        self.assertEqual(job["thread"], thread)
        self.assertEqual(job["state"], "Merged", job)
        self.assertGreater(job["timings_ms"]["ciwait"], 0)
        self.assertEqual((self.home/"checkouts").read_text().count(" init -q"), 1)
        self.assertEqual(job["auto"]["round"], 1)

    def test_dotfiles_cancel_rerun(self):
        for mode, stale in [("late_pending",None), ("final_rollup",None),
                            ("refresh_pending",None), ("refresh_pending",dict(state="FAILURE")),
                            ("last_pending",None)]:
            with self.subTest(mode=mode, stale=stale):
                for file in ("polled","refreshed"):
                    (self.home/file).unlink(missing_ok=True)
                self.put("stale", stale)
                process = self.waiting_ci(mode)
                self.invoke("project", "cancel-review", KEY)
                self.assertEqual(self.complete(process)["state"], "Cancelled")
                self.no_merge()

    def test_dotfiles_cancel_wait(self):
        process = self.waiting_ci()
        self.invoke("project", "cancel-review", KEY)
        self.dotfiles()
        self.assertEqual(self.complete(process)["state"], "Cancelled")
        self.no_merge()

    def test_dotfiles_rejects_incomplete_ci(self):
        for state, mode in [(None,""), ("FAILURE",""), ("SUCCESS","unrelated"),
                            ("SUCCESS","skipped"), ("SUCCESS","stale"), ("SUCCESS","changed_policy"),
                            ("SUCCESS","rerunning"), ("SUCCESS","move_base"),
                            ("SUCCESS","last_attempt"), ("SUCCESS","last_skipped"),
                            ("SUCCESS","last_partial"), ("SUCCESS","last_duplicate"),
                            ("SUCCESS","last_absent")]:
            with self.subTest(state=state, mode=mode):
                (self.home/"polled").unlink(missing_ok=True)
                self.dotfiles(state)
                job = self.worker(mode)
                self.assertEqual(job.get("review_outcome"), "Approved", job)
                self.assertEqual(job["merge_outcome"], "Blocked", job)
                self.assertEqual(job["failure_reason"], {
                    "move_base":"PR base changed", "changed_policy":"CI workflow changed"
                }.get(mode, "CI pending" if state=="FAILURE" else "CI unverified" if state else "CI missing"), job)
                self.no_merge()

    def test_pending_ci(self):
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "PENDING"
        self.put("github", self.pr)
        job = self.worker()
        self.assertEqual(job["merge_outcome"], "Blocked")
        self.assertIn("PENDING", job["error"])
        self.assertIn("Review skipped · CI pending", self.invoke("project", "reviews", KEY))
        self.assertNotIn("review_outcome", job)
        self.assertFalse((self.home / "checkouts").exists())
        self.no_merge()

    def test_independent_and_live_lead(self):
        self.put("fork", self.thread)
        self.assertEqual(self.worker()["state"], "Failed")
        self.put("fork", str(uuid4()))
        self.lead["role_change"] = "replaced"
        self.assertEqual(self.worker()["state"], "Failed")
        self.lead.pop("role_change")
        self.job["owners"] = ["lead"]
        self.assertEqual(self.worker()["state"], "Failed")
        self.no_merge()

    def pending_rebase(self, second_commit=False, trusted=False, automatic=False):
        # Real Git objects in the owner's worktree. Disposable reviewer
        # checkouts, GitHub and both agent identities stay isolated.
        from rex_fixture import git_dir
        root = self.home / "feature"
        root.mkdir()
        binary = git_dir() / "git"
        def git(*args):
            return subprocess.check_output([binary, *args], cwd=root, env=self.env,
                                           text=True, stderr=subprocess.PIPE).strip()
        git("init", "-b", "main")
        git("config", "user.name", "Test")
        git("config", "user.email", "test@example.org")
        if trusted:
            self.dotfiles()
        git("remote", "add", "origin", self.pr["url"].split("/pull/")[0]+".git")
        def commit(text):
            (root / "shared").write_text(text + "\n")
            git("add", ".")
            git("commit", "-m", text)
            return git("rev-parse", "HEAD")
        base = commit("original")
        git("switch", "-c", "feature")
        head = commit("feature")
        if second_commit:
            (root / "reviewed").write_text("second change\n")
            git("add", "reviewed")
            git("commit", "-m", "reviewed second commit")
            head = git("rev-parse", "HEAD")
        git("switch", "main")
        advanced = commit("upstream")
        git("switch", "feature")
        self.shell("git", f"""
if [ "$PWD" = "$HOME/feature" ] || [ "$2" = "$HOME/feature" ]; then exec "{binary}" "$@"; fi
echo "git $*" >> "$HOME/checkouts"
""")
        self.put("endpoints", [base, head, advanced])
        tid = str(uuid4())
        block = "block:owner"
        agent = dict(thread=tid, block=block)
        self.owner.update(branch="feature", root=str(root), main_agent=agent)
        self.job.update(head=head, base_oid=base, recipients=dict(owner=tid),
                        resolve_once=dict(branch="feature", root=str(root), agent=agent,
                                          window=self.owner["window"]))
        self.pr.update(headRefOid=head, baseRefOid=base, headRefName="feature",
                       isCrossRepository=False, mergeable="MERGEABLE")
        self.pr["commits"]["nodes"][0]["commit"]["oid"] = head
        if trusted:
            self.pr.update(headRef=dict(target=dict(oid=head)), baseRef=dict(target=dict(oid=base)))
        self.put("github", self.pr)
        self.sessions[0]["panes"].append(dict(self.pane, id=block, block_id=block,
            window=self.owner["window"], window_id=self.owner["window"], pid=11))
        self.put("sessions", self.sessions)
        with (self.codex / "session_index.jsonl").open("a") as out:
            print(file=out)
            print(json.dumps(dict(id=tid, thread_name="Task")), file=out)
        with (self.home / "writers").open("a") as out:
            print("p12", file=out)
        self.add_writer(tid)
        self.shell("ps", "echo '8 7 /usr/bin/codex'; echo '12 11 /usr/bin/codex'")
        if automatic:
            self.job.update(auto=dict(round=1, limit=3, seen=[head], step="Running",
                                     until=time.time()+3600, poll=0, attempts=0))
        process = self.start("resolution")
        key = "rb-" + KEY
        job = self.complete(process)
        self.assertEqual(job["state"], "WaitingForOwner", job)
        self.assertNotIn("worker", job)
        self.invoke("project", "reviews", KEY)  # recovery with no live worker
        p = self.read(self.index)["p"]
        self.assertEqual(p["reviews"][KEY]["review_outcome"], "Approved")
        self.assertEqual(p["rebases"][key]["files"], ["shared"])
        self.assertIn("--resolved " + key, self.invoke("project", "rebase", key))
        self.no_merge()
        self.env.update(REX_BLOCK=block, CODEX_THREAD_ID=tid)
        self.put("identity", dict(self.here, block_id=block, window_id=self.owner["window"]))
        return key, git, commit

    def daemon(self, mode="resolution"):
        self.expire_batch()
        proc = subprocess.Popen([BIN, "daemon", "p"], cwd=self.home,
            env=dict(self.env, TEST_MODE=mode), stderr=subprocess.PIPE)
        self.addCleanup(self.finish, proc)
        return proc

    def await_job(self, proc, condition):
        deadline = time.monotonic() + 18
        while proc.poll() is None and time.monotonic() < deadline:
            job = self.current()
            if condition(job):
                return job
            time.sleep(.05)
        self.fail(self.current())

    def invalidate_batch_before_commit(self, base):
        poll = self.home/"poll"
        poll.write_text("pause")
        proc = self.daemon()
        self.await_job(proc, lambda _: (self.home/"checking").exists())
        with (self.projects/"lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            poll.unlink()
            folder = self.home/".local/state/rex-attention/observations"
            def published():
                return next((p for p in folder.glob("?"*64)
                             if (self.read(p).get("github") or {}).get("baseRefOid") == base), None)
            self.await_job(proc, lambda _: published() is not None)
            path = published()
            self.put(path, dict(self.read(path), local=[time.time(), {"Push": HEAD}]))
        return proc

    def test_pending_failure_once_invalidated_by_push(self):
        job = self.worker("late_gate")
        self.assertIn("ci_poll", job)
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "FAILURE"
        self.put("github", self.pr)
        proc = self.invalidate_batch_before_commit(BASE)
        after = self.await_job(proc, lambda j: j.get("ci_poll", 0) > time.time() or "feedback" in j)
        self.finish(proc)
        self.assertNotIn("feedback", after)
        self.assertEqual(after["gate"], "Pending")
        self.no_merge()

    def test_parked_newer_hook_invalidates_batch_before_commit(self):
        self.pending_rebase()
        data = self.read(self.index)
        data["p"]["reviews"][KEY]["next_check"] = 0
        self.put(self.index, data)
        self.put("github", dict(self.read("github"), baseRefOid="f"*40))
        proc = self.invalidate_batch_before_commit("f"*40)
        job = self.await_job(proc, lambda j: j["state"] != "WaitingForOwner" or j["next_check"] > time.time())
        self.finish(proc)
        self.assertEqual(job["state"], "WaitingForOwner")
        self.assertNotIn("revision_changed", job)
        self.no_merge()

    def test_parked_observations(self):
        key, _, _ = self.pending_rebase()
        owner = self.read(self.index)["p"]
        original = self.read("github")
        pushed = dict(original, headRefOid=HEAD, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
        pushed["commits"] = dict(nodes=[dict(commit=dict(oid=HEAD, statusCheckRollup=dict(state="PENDING")))])
        checks = deepcopy(owner)
        checks["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        checks["rebases"][key]["resolved"] = HEAD
        checks["reviews"][KEY].update(state="WaitingForChecks",
            resolution=dict(url=URL, head=HEAD, base="main", base_oid=pushed["baseRefOid"]))

        poll = self.home / "poll"
        checking = self.home / "checking"
        for fixture, pr in [(owner, original), (checks, pushed)]:
            phase = fixture["reviews"][KEY]["state"]
            def run(p, observation, mode=""):
                p["reviews"][KEY]["next_check"] = 0
                self.put(self.index, dict(p=p))
                self.put("github", observation)
                poll.write_text(mode)
                checking.unlink(missing_ok=True)
                proc = self.daemon()
                if mode == "pause":
                    self.await_job(proc, lambda _: checking.exists())
                    if case == "cancel":
                        self.invoke("project", "cancel-review", KEY)
                    else:
                        time.sleep(max(0, p["reviews"][KEY]["expires"] - time.time()) + .1)
                    poll.unlink()
                job = self.await_job(proc, lambda j: j["state"] != phase or j["next_check"] > time.time())
                self.finish(proc)
                self.no_merge()
                self.assertEqual(job["review_outcome"], "Approved")
                return self.read(self.index)["p"]

            for mode in ["offline", "partial"]:
                with self.subTest(phase=phase, mode=mode):
                    incomplete = dict(pr, headRefName=None) if fixture is owner else dict(pr, commits=None)
                    p = run(deepcopy(fixture), incomplete if mode == "partial" else pr, mode)
                    job = p["reviews"][KEY]
                    self.assertEqual(job["state"], phase)
                    self.assertEqual(job["expires"], fixture["reviews"][KEY]["expires"])
                    self.assertIn("Retrying", self.invoke("project", "reviews", KEY))
                    self.assertEqual(p["rebases"][key]["state"], "Requested")
                    recovered = run(p, pr)
                    self.assertEqual(recovered["reviews"][KEY]["state"], phase)
                    self.assertNotIn("Retrying", self.invoke("project", "reviews", KEY))
                    if fixture is checks:
                        self.assertEqual(recovered["rebases"][key]["feedback"]["owner"]["state"], "verified received")

            for case, change, reason in [
                ("head", dict(headRefOid="d"*40), "PR head changed"),
                ("base", dict(baseRefOid="e"*40), "PR base changed"),
                ("closed", dict(state="CLOSED"), "PR no longer open"),
                ("cancel", {}, "Cancelled"),
                ("expire", {}, "expired"),
            ]:
                with self.subTest(phase=phase, case=case):
                    p = deepcopy(fixture)
                    if case == "expire":
                        p["reviews"][KEY]["expires"] = time.time() + 2
                    result = run(p, dict(pr, **change), "pause" if case in ("cancel", "expire") else "")
                    job = result["reviews"][KEY]
                    self.assertEqual(job["state"], "Cancelled" if case == "cancel" else "Failed")
                    self.assertIn(reason, self.invoke("project", "reviews", KEY))
                    request = result["rebases"][key]
                    self.assertEqual(request["state"], "Aborted" if fixture is owner else "Done")
                    if fixture is checks:
                        self.assertEqual(request["feedback"]["owner"]["state"], "verified received")
                    else:
                        self.assertNotIn("feedback", request)
        owner["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        waiting = run(owner, pushed)
        self.assertEqual(waiting["reviews"][KEY]["state"], "WaitingForOwner")
        self.assertNotIn("resolution", waiting["reviews"][KEY])

    def test_owner_wait_expires_after_restart(self):
        key, _, _ = self.pending_rebase()
        p = self.read(self.index)["p"]
        p["reviews"][KEY]["expires"] = time.time() - 1
        self.put(self.index, {"p": p})
        self.await_job(self.daemon(), lambda j: j["state"] == "Failed")
        self.assertEqual(self.read(self.index)["p"]["rebases"][key]["state"], "Aborted")
        self.no_merge()

    def test_daemon_restarts_around_owner_delivery(self):
        from importlib import import_module
        from rex_fixture import REX
        key, _, _ = self.pending_rebase()
        pane = self.sessions[0]["panes"][1]
        pane["log"] = str(self.codex / "sessions" /
                          ("rollout-test-" + self.env["CODEX_THREAD_ID"] + ".jsonl"))
        self.put("owners", {pane["id"]: pane})
        self.fake("rex", import_module("rex-native-daemon").BATCH + REX)
        self.env.pop("CODEX_THREAD_ID")
        self.env.pop("REX_BLOCK")
        def receipt():
            return self.read(self.index)["p"]["rebases"][key]["feedback"]["owner"]
        proc = self.daemon()
        self.await_job(proc, lambda j: receipt()["state"] == "verified received")
        self.finish(proc)
        self.assertIn("rex-project rebase " + key, (self.home / pane["id"]).read_text())
        self.assertEqual(self.current()["state"], "WaitingForOwner")
        p = self.read(self.index)["p"]
        p["reviews"][KEY]["next_check"] = 0
        self.put(self.index, dict(p=p))
        self.await_job(self.daemon(), lambda j: j.get("next_check", 0) > time.time())
        self.assertEqual(len((self.home / "writes").read_text().splitlines()), 2)
        self.assertEqual(receipt()["state"], "verified received")
        self.no_merge()

    def test_reassigned_owner_invalidates_wait(self):
        key, _, _ = self.pending_rebase()
        p = self.read(self.index)["p"]
        p["tasks"][1]["main_agent"]["thread"] = str(uuid4())
        self.put(self.index, {"p": p})
        self.await_job(self.daemon(), lambda j: j["state"] == "Failed")
        self.assertEqual(self.read(self.index)["p"]["rebases"][key]["state"], "Aborted")
        self.no_merge()

    def test_rebase_second_base_change(self):
        self.check_resolution(moved=True)

    def test_owner_resolution_checks_each_commit(self):
        key, git, _ = self.pending_rebase(second_commit=True)
        root = self.home / "feature"
        p = self.read(self.index)["p"]
        p["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        self.put(self.index, {"p": p})

        def attest(ok):
            sha = git("rev-parse", "HEAD")
            pr = self.read("github")
            pr.update(headRefOid=sha, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
            pr["commits"]["nodes"][0]["commit"]["oid"] = sha
            self.put("github", pr)
            self.invoke("project", "rebase", "--resolved", key, sha, ok=ok)
            self.assertEqual(self.current()["state"], "WaitingForChecks" if ok else "WaitingForOwner")
            self.no_merge()

        original = git("rev-parse", "HEAD")
        def resolve(extra):
            with self.assertRaises(subprocess.CalledProcessError):
                git("rebase", "main")
            (root / "shared").write_text("resolved\n")
            if extra:
                (root / "unrelated").write_text("unreviewed intermediate edit\n")
            git("add", ".")
            git("-c", "core.editor=true", "rebase", "--continue")

        resolve(True)
        git("rm", "unrelated")
        git("commit", "--amend", "--no-edit")
        tree = git("rev-parse", "HEAD^{tree}")
        attest(False)
        git("reset", "--hard", original)
        resolve(False)
        self.assertEqual(git("rev-parse", "HEAD^{tree}"), tree)
        valid = git("rev-parse", "HEAD")
        # Only the first commit conflicted on shared.
        (root / "shared").write_text("unreviewed second edit\n")
        git("commit", "-a", "--amend", "--no-edit")
        attest(False)
        git("reset", "--hard", valid)
        attest(True)

    def test_mixed_case_owner_resolution(self):
        self.job["url"] = URL.replace("example/repo", "Example/Repo")
        self.check_resolution(moved=False)

    def test_owner_resolution_with_outgoing_release(self):
        (self.home / "outgoing-release").touch()
        self.check_resolution(moved=False)

    def test_owner_resolution(self):
        self.check_resolution(moved=False, gap=True)

    def test_rebased_ci_failure_delivers_diagnostics(self):
        self.check_resolution(moved=False, failed_ci=True)

    def test_auto_rebased_ci_failure_requests_one_fix(self):
        self.check_resolution(moved=False, failed_ci=True, automatic=True)

    def test_auto_verified_rebase_without_second_review(self):
        self.check_resolution(moved=False, automatic=True)

    def test_rebased_ci_missing_at_startup(self):
        self.check_resolution(False, missing="startup")

    def test_rebased_ci_missing_at_final_gate(self):
        self.check_resolution(False, missing="final")

    def test_dotfiles_parked_split_base_tip(self):
        (self.home/"old-base").touch()
        self.check_resolution(False, trusted=True)

    def test_dotfiles_ci_verifies_resolved_head(self):
        self.check_resolution(moved=False, trusted=True)

    def test_resolved_dotfiles_stale_failure(self):
        self.check_resolution(False, trusted=True, rerun="FAILURE")

    def test_resolved_dotfiles_stale_success(self):
        self.check_resolution(False, trusted=True, rerun="SUCCESS")

    def test_resolved_dotfiles_failed_after_dispatch(self):
        self.check_resolution(False, trusted=True, rerun="FAILURE", late=True)

    def test_resolved_dotfiles_pending_after_dispatch(self):
        self.check_resolution(False, trusted=True, rerun="PENDING", late=True)

    def test_auto_resolved_dotfiles_terminal_failure(self):
        self.check_resolution(False, trusted=True, failed_ci=True, automatic=True)

    def test_resolved_dotfiles_terminal_failure(self):
        self.check_resolution(False, trusted=True, failed_ci=True)

    def check_resolution(self, moved, failed_ci=False, missing=None, trusted=False, gap=False,
                         rerun=None, late=False, automatic=False):
        key, git, commit = self.pending_rebase(trusted=trusted, automatic=automatic)
        with self.assertRaises(subprocess.CalledProcessError):
            git("rebase", "main")
        root = self.home / "feature"
        (root / "shared").write_text("upstream and feature\n")
        git("add", "shared")
        git("-c", "core.editor=true", "rebase", "--continue")
        sha = git("rev-parse", "HEAD")
        def push(head):
            pr = self.read("github")
            pr.update(headRefOid=head, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
            pr["commits"]["nodes"][0]["commit"]["oid"] = head
            if trusted:
                pr["headRef"]["target"]["oid"] = head
                pr["potentialMergeCommit"]["parents"]["nodes"] = [
                    dict(oid=pr["baseRefOid"]), dict(oid=head)]
            self.put("github", pr)
        push(sha)
        args = ("project", "rebase", "--resolved", key)
        self.invoke(*args, sha, ok=False)  # no verified delivery
        p = self.read(self.index)["p"]
        p["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        self.put(self.index, {"p": p})
        thread = self.env["CODEX_THREAD_ID"]
        self.env["CODEX_THREAD_ID"] = self.thread
        self.invoke(*args, sha, ok=False)
        self.env["CODEX_THREAD_ID"] = thread
        (root / "unrelated").touch()
        other = commit("unrelated edit")
        push(other)
        self.invoke(*args, other, ok=False)
        self.no_merge()
        git("revert", "--no-edit", other)
        reverted = git("rev-parse", "HEAD")
        push(reverted)
        self.invoke(*args, reverted, ok=False)
        self.assertEqual(self.current()["state"], "WaitingForOwner")
        self.no_merge()
        git("reset", "--hard", sha)
        git("commit", "--amend", "-m", "reworded feature")
        reworded = git("rev-parse", "HEAD")
        push(reworded)
        self.invoke(*args, reworded, ok=False)
        self.no_merge()
        git("reset", "--hard", sha)
        push(sha)
        pr = self.read("github")
        ci = pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        ci["state"] = "PENDING"
        pr["mergeStateStatus"] = "BLOCKED"
        self.put("github", pr)
        self.assertIn("recorded", self.invoke(*args, sha))
        self.invoke(*args, sha, ok=False)
        proc = self.daemon()
        waiting = self.await_job(proc, lambda j: j.get("next_check", 0) > time.time())
        self.assertEqual(waiting["state"], "WaitingForChecks")
        self.assertNotIn("worker", waiting)
        self.finish(proc)
        self.no_merge()
        if gap:
            commit = pr["commits"]["nodes"][0]["commit"]
            commit["statusCheckRollup"] = None
            self.put("github", pr)
            data = self.read(self.index)
            data["p"]["reviews"][KEY]["next_check"] = 0
            self.put(self.index, data)
            proc = self.daemon()
            retry = self.await_job(proc, lambda j: j["state"] != "WaitingForChecks" or j["next_check"] > time.time())
            self.finish(proc)
            self.assertEqual(retry["state"], "WaitingForChecks")
            self.assertEqual(retry["expires"], waiting["expires"])
            self.assertIn("Retrying", retry["phase"])
            self.assertNotIn("feedback", retry)
            self.no_merge()
            data = self.read(self.index)
            self.assertEqual(data["p"]["rebases"][key]["resolved"], sha)
            data["p"]["reviews"][KEY]["next_check"] = 0
            self.put(self.index, data)
            commit["statusCheckRollup"] = ci
        if missing:
            (self.home / "poll").write_text(missing)
        pr["mergeStateStatus"] = "CLEAN"
        ci["state"] = "FAILURE" if failed_ci else "SUCCESS"
        if moved:
            pr["baseRefOid"] = "f" * 40
        self.put("github", pr)
        terminal = ("Merged", "Failed", "Verify merge", "Merge blocked")
        if trusted:
            data = self.read(self.index)
            data["p"]["reviews"][KEY]["next_check"] = 0
            self.put(self.index, data)
        if rerun:
            if late:
                (self.home/"late_rerun").touch()
            commit = dict(oid=sha, statusCheckRollup=dict(state=rerun))
            self.put("during_rerun", dict(mergeStateStatus="BLOCKED", commits=dict(nodes=[dict(commit=commit)])))
            proc = self.daemon("attempt_pending")
            checking = self.await_job(proc, lambda j: j.get("phase") == "Waiting for CI" or j["state"] in terminal)
            self.assertEqual(checking["state"], "Verifying", checking.get("failure_reason"))
            self.assertEqual(checking["expires"], waiting["expires"])
            self.assertEqual(checking["resolution"]["head"], sha)
            self.assertNotIn("feedback", checking)
            self.assertEqual((self.home/"polled").exists(), rerun != "PENDING")
            self.no_merge()
            (self.home/"finished").touch()
        else:
            proc = self.daemon("failed_attempt" if trusted and failed_ci else "resolution")
        job = self.await_job(proc, lambda j: j["state"] in terminal)
        if trusted:
            self.assertTrue((self.home/"polled").exists())
        if failed_ci or missing:
            self.assertEqual(job["state"], "Merge blocked")
            if missing:
                self.assertEqual(bool(job.get("verified")), missing == "final")
                self.assertIn("Approved · Merge blocked · CI unavailable", self.invoke("project", "reviews", KEY))
                self.assertEqual(self.read(self.index)["p"]["rebases"][key]["state"], "Done")
            self.assertEqual(job["review_outcome"], "Approved")
            self.assertEqual(job["failure_reason"], "CI unavailable" if missing else "CI failed")
            self.assertEqual(job["feedback"]["owner"]["state"], "pending")
            report = self.invoke("project", "reviews", KEY)
            self.assertEqual(list(job["feedback"]), ["owner"])
            if automatic:
                self.assertEqual(job["auto"]["step"], "Fix")
                self.assertIn("review-ready " + KEY, report)
                self.assertIn(sha, report)
                self.assertNotIn("No push requested", report)
            elif failed_ci:
                self.assertIn("Confirmed CI failure", report)
                self.assertIn("fix, test and push", report)
            else:
                self.assertIn("No push requested", report)
                self.assertNotIn("fix, test and push", report)
            self.no_merge()
            return
        if moved:
            self.assertTrue(job["revision_changed"])
            self.assertEqual(job["merge_outcome"], "Blocked")
            self.no_merge()
            return
        self.assertEqual(job["state"], "Merged", job)
        self.assertEqual(job["head"], self.job["head"])
        self.assertEqual(job["resolution"]["head"], sha)
        if trusted:
            self.assertTrue((self.home / "polled").exists())
            self.assertNotIn("verification", job)
        else:
            self.assertIn("--detach " + sha, (self.home / "checkouts").read_text())
        self.assertEqual((self.home / "merges").read_text(), "PUT\n")
        self.assertEqual(sum("fork" in row for row in self.calls_for_codex()), 1)

    def calls_for_codex(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()
                if line.startswith('["codex"')]

    def test_rebased_gate_precedence(self):
        key, _, _ = self.pending_rebase()
        p = self.read(self.index)["p"]
        original = dict(self.read("github"), headRefOid=HEAD, mergeable="MERGEABLE",
                        mergeStateStatus="CLEAN")
        p["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        p["rebases"][key]["resolved"] = HEAD
        p["reviews"][KEY].update(state="WaitingForChecks", next_check=0,
            resolution=dict(url=URL, head=HEAD, base="main", base_oid=original["baseRefOid"]))

        def poll(data, ci, fields):
            pr = dict(original, **fields)
            rollup = dict(state=ci) if ci else None
            pr["commits"] = dict(nodes=[dict(commit=dict(oid=HEAD, statusCheckRollup=rollup))])
            self.put("github", pr)
            self.put(self.index, dict(p=data))
            proc = self.daemon()
            self.await_job(proc, lambda j: j["state"] != "WaitingForChecks" or j["next_check"] > time.time())
            self.finish(proc)
            self.no_merge()
            return self.read(self.index)["p"]

        waiting = poll(p, "PENDING", {})
        self.assertEqual(waiting["reviews"][KEY]["state"], "WaitingForChecks")
        self.assertNotIn("feedback", waiting["reviews"][KEY])
        waiting["reviews"][KEY]["next_check"] = 0
        for ci, fields, reason in [
            ("PENDING", dict(isDraft=True, mergeStateStatus="BLOCKED"), "Draft status blocked"),
            ("PENDING", dict(mergeable="CONFLICTING", mergeStateStatus="BLOCKED"), "Conflicts"),
            ("SUCCESS", dict(mergeStateStatus="BLOCKED"), "GitHub blocked"),
            ("EXPECTED", dict(reviewDecision="CHANGES_REQUESTED"), "Review blocked"),
            ("SUCCESS", dict(mergeable="UNKNOWN", reviewDecision="CHANGES_REQUESTED"), "Review blocked"),
            (None, dict(reviewRequests=dict(totalCount=1), mergeStateStatus="BLOCKED"), "Review pending"),
            (None, dict(mergeable="CONFLICTING", mergeStateStatus="BLOCKED"), "Conflicts"),
            ("FAILURE", dict(mergeStateStatus="BLOCKED"), "CI failed"),
            (None, dict(latestReviews=dict(nodes=[dict(state="CHANGES_REQUESTED")], totalCount=2)), "Review blocked"),
            ("FAILURE", dict(reviewDecision=None, latestReviews=None), "CI failed"),
        ]:
            with self.subTest(ci=ci, fields=fields):
                result = poll(waiting, ci, fields)
                job = result["reviews"][KEY]
                self.assertEqual(job["state"], "Merge blocked")
                self.assertEqual(job["review_outcome"], "Approved")
                self.assertEqual(job["failure_reason"], reason)
                self.assertEqual(job["feedback"]["owner"]["state"], "pending")
                self.assertEqual(result["rebases"][key]["state"], "Done")
                report = self.invoke("project", "reviews", KEY)
                expected = ("Review passed · Merge blocked by conflicts with main · Rebase needed"
                            if reason == "Conflicts" else "Approved · Merge blocked · " + reason)
                self.assertIn(expected, report)
                if reason == "CI failed":
                    self.assertIn("Confirmed CI failure", report)
                    self.assertIn("fix, test and push", report)
                    self.assertIn("M has ended", report)
                    self.assertNotIn("review-ready " + KEY, report)
                else:
                    self.assertIn("No push requested", report)
                    self.assertNotIn("fix, test and push", report)

    def test_rebased_pending_ci_survives_restart(self):
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        key, _, _ = self.pending_rebase()
        p = self.read(self.index)["p"]
        self.assertFalse(p["reviews"][KEY]["require_ci"])
        pr = dict(self.read("github"), headRefOid=HEAD, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
        pr["commits"] = dict(nodes=[dict(commit=dict(oid=HEAD, statusCheckRollup=None))])
        p["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        p["rebases"][key]["resolved"] = HEAD
        p["reviews"][KEY].update(state="WaitingForChecks",
            resolution=dict(url=URL, head=HEAD, base="main", base_oid=pr["baseRefOid"]))
        for state in ("PENDING", "EXPECTED"):
            data = deepcopy(p)
            for status, aggregate in [(state, "BLOCKED"), (None, "BLOCKED"), (None, "CLEAN")]:
                pr["mergeStateStatus"] = aggregate
                pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = dict(state=status) if status else None
                self.put("github", pr)
                data["reviews"][KEY]["next_check"] = 0
                self.put(self.index, dict(p=data))
                proc = self.daemon()
                job = self.await_job(proc, lambda j: j["state"] != "WaitingForChecks" or j["next_check"] > time.time())
                self.finish(proc)
                data = self.read(self.index)["p"]
                self.assertEqual(job["state"], "WaitingForChecks")
                self.assertEqual(job["review_outcome"], "Approved")
                self.no_merge()
            self.assertTrue(job["require_ci"])
            self.assertIn("Retrying", job["phase"])

    def test_first_ci_at_verification_is_required_at_merge(self):
        self.pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        key, _, _ = self.pending_rebase()
        p = self.read(self.index)["p"]
        pr = dict(self.read("github"), headRefOid=HEAD, mergeable="MERGEABLE", mergeStateStatus="CLEAN")
        pr["commits"] = dict(nodes=[dict(commit=dict(oid=HEAD, statusCheckRollup=dict(state="SUCCESS")))])
        p["rebases"][key]["feedback"]["owner"]["state"] = "verified received"
        p["rebases"][key]["resolved"] = HEAD
        p["reviews"][KEY].update(state="ReadyToVerify", next_check=0,
            resolution=dict(url=URL, head=HEAD, base="main", base_oid=pr["baseRefOid"]))
        self.assertFalse(p["reviews"][KEY]["require_ci"])
        self.put(self.index, dict(p=p))
        self.put("github", pr)
        (self.home / "poll").write_text("final")
        job = self.await_job(self.daemon(), lambda j: j["state"] in ("Merge blocked", "Failed", "Merged"))
        self.assertTrue(job["verified"])
        self.assertTrue(job["require_ci"])
        self.assertEqual(job["failure_reason"], "CI unavailable")
        self.no_merge()

    def test_cancel_rebase_keeps_revision_receipt(self):
        key, _, _ = self.pending_rebase()
        initial = self.read(self.index)["p"]
        for receipt in ("pending", "verified received", "unknown"):
            p = deepcopy(initial)
            standalone = deepcopy(p["rebases"][key])
            standalone.pop("review_id")
            standalone.update(id="rb-standalone", checked=time.time())
            p["rebases"][standalone["id"]] = standalone
            p["rebases"][key]["feedback"]["owner"]["state"] = receipt
            self.put(self.index, dict(p=p))
            self.invoke("project", "cancel-review", KEY)
            self.assertEqual(self.current()["state"], "Cancelled")
            aborted = self.read(self.index)["p"]["rebases"][key]
            self.assertEqual(aborted["state"], "Aborted")
            plan = self.invoke("project", "rebase", standalone["id"])
            with self.subTest(receipt=receipt):
                self.assertEqual("--force-with-lease" in plan, receipt == "pending")
            if receipt != "pending":
                self.assertEqual(aborted["feedback"]["owner"]["state"], receipt)
                p = self.read(self.index)["p"]
                if receipt == "verified received":
                    restarted = deepcopy(p)
                    restarted["rebases"][standalone["id"]].pop("checked")
                    self.put(self.index, dict(p=restarted))
                    proc = self.daemon()
                    def duplicate():
                        return self.read(self.index)["p"]["rebases"][standalone["id"]]
                    self.await_job(proc, lambda _: duplicate()["state"] == "Superseded")
                    self.finish(proc)
                    self.assertNotIn("feedback", duplicate())
                    self.assertEqual(self.read(self.index)["p"]["rebases"][key], aborted)
                p["rebases"][key]["base_oid"] = "c"*40
                self.put(self.index, dict(p=p))
                self.assertIn("--force-with-lease", self.invoke("project", "rebase", standalone["id"]))
        self.no_merge()

    def test_cancel_waiting_rebase(self):
        key, _, _ = self.pending_rebase()
        self.invoke("project", "cancel-review", KEY)
        self.assertEqual(self.current()["state"], "Cancelled")
        self.assertEqual(self.read(self.index)["p"]["rebases"][key]["state"], "Aborted")
        self.no_merge()

    def test_conflict_gates(self):
        for state, message in [("DIRTY","conflicts with main"), ("UNKNOWN","Mergeability unknown"),
                               ("BEHIND","Behind main")]:
            self.put("github",dict(self.pr,mergeStateStatus=state))
            job=self.worker()
            self.assertEqual(job["state"],"Preflight blocked")
            self.assertEqual(job["merge_outcome"],"Blocked")
            self.assertNotIn("thread",job)
            self.assertIn(message,job["merge_block"])
        self.put("github",self.pr)
        job=self.worker("concurrent")
        self.assertTrue(job["revision_changed"])
        self.assertEqual(job["review_outcome"],"Approved")
        self.assertNotIn("verification",job)
        self.assertIn("Review passed · Merge blocked by conflicts with main · Rebase needed",
                      self.invoke("project","reviews",KEY))
        self.no_merge()

    def test_ci_failure_distinct_from_conflict(self):
        commit = dict(oid=HEAD, statusCheckRollup=dict(state="FAILURE"))
        self.put("github", dict(self.pr, commits=dict(nodes=[dict(commit=commit)])))
        job = self.worker()
        self.assertIn("CI failed", job["merge_block"])
        self.assertNotIn("conflict", job)
        self.assertNotIn("thread", job)
        self.no_merge()

    def test_last_gate_conflict(self):
        process=self.start("final_pause")
        deadline=time.monotonic()+12
        while not (self.home/"checking").exists() and time.monotonic()<deadline:
            time.sleep(.05)
        self.assertTrue((self.home/"checking").exists())
        self.put("github",dict(self.pr,mergeable="CONFLICTING"))
        (self.home/"continue").touch()
        job=self.complete(process)
        self.assertTrue(job["conflict"])
        self.assertTrue(job["verified"])
        self.no_merge()

    def test_target_and_checks(self):
        for fields in [
            dict(mergeStateStatus="BLOCKED"),
            dict(mergeStateStatus="DIRTY"),
            dict(isDraft=True),
            dict(reviewDecision="CHANGES_REQUESTED"),
            dict(reviewRequests=dict(totalCount=1)),
            dict(headRefOid="d" * 40),
            dict(baseRefName="other"),
            dict(baseRefOid="d" * 40),
        ]:
            with self.subTest(fields=fields):
                self.put("github", dict(self.pr, **fields))
                job = self.worker()
                changed = any(k in fields for k in ("headRefOid", "baseRefName", "baseRefOid"))
                self.assertEqual(job["state"], "Failed" if changed else "Preflight blocked", job)
                self.assertFalse((self.home / "checkouts").exists())
                self.assertNotIn("feedback", job)
                if "mergeStateStatus" in fields:
                    self.assertIn(fields["mergeStateStatus"], job["error"])
                    if fields["mergeStateStatus"] == "DIRTY":
                        self.assertIn("Review skipped · Conflicts", self.invoke("project", "reviews", KEY))
                if "reviewDecision" in fields:
                    self.assertIn("CHANGES_REQUESTED", job["error"])
                self.no_merge()

    def test_cancel_in_flight(self):
        process = self.start("pause")
        start = time.monotonic()
        while not self.current().get("thread") and time.monotonic() - start < 8:
            time.sleep(0.08)
        self.assertEqual(self.current()["thread"], self.read("fork"))
        self.assertIn("Cancelled", self.invoke("project", "cancel-review", KEY))
        cancelled = self.complete(process)
        self.assertEqual(cancelled["state"], "Cancelled")
        self.assertIn("reviewer", cancelled["timings_ms"])
        self.assertNotIn("timer", cancelled)
        self.assertNotIn("supervisor", cancelled["timings_ms"])
        self.no_merge()

    def test_cancel_while_final_github_check_is_pending(self):
        process = self.start("final_pause")
        deadline = time.monotonic() + 10
        while not (self.home / "checking").exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertTrue((self.home / "checking").exists())
        self.assertTrue(self.current()["verified"])
        self.assertIn("Cancelled", self.invoke("project", "cancel-review", KEY))
        (self.home / "continue").touch()
        self.assertEqual(self.complete(process)["state"], "Cancelled")
        self.no_merge()

    def test_review_git_ignores_repository_environment(self):
        self.env.update(
            GIT_DIR=str(self.home / "outside"),
            GIT_WORK_TREE=str(self.home),
            GIT_INDEX_FILE=str(self.home / "outside-index"),
        )
        self.shell(
            "git",
            """
test -z "$GIT_DIR$GIT_WORK_TREE$GIT_INDEX_FILE" || exit 1
test "$1" = -c && test "$2" = core.hooksPath=/dev/null || exit 1
test "$PWD" != "$HOME" || exit 1
""",
        )
        self.assertEqual(self.worker()["state"], "Merged")

    def test_recover_expired_jobs(self):
        self.job.update(expires=time.time() - 1, worker=os.getpid())
        self.save()
        self.assertIn("Worker stopped or expired", self.invoke("project", "reviews", KEY))
        self.job.update(state="Merging")
        self.save()
        self.assertIn("Verify merge", self.invoke("project", "reviews", KEY))
        self.no_merge()

    def test_supervisor_requires_unchanged_plan(self):
        self.put(self.projects / "review-tests.json", {"example/repo": [["echo", "other"]]})
        self.assertEqual(self.worker()["state"], "Failed")
        self.no_merge()


if __name__ == "__main__":
    unittest.main()
