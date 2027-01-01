"""Test project queue, single-writer ownership and batch sizes in a private HOME."""

import json
import os
import subprocess
import time
import unittest
from uuid import uuid4
from rex_fixture import BIN, Native, REX

KEY = "f52d3d93a71f"
MERGED = "9cd9d081d3d0"
COMMIT = "4df56709a64a5fe1d2f87afcbc01d0221a8ea778"

BATCH = r"""
if args[0]=="do" and "-e" in args:
    mode=os.getenv("TEST_MODE")
    payload=json.load(sys.stdin)
    assert payload["sid"] == "session:project" == args[2]
    targets=payload["targets"]
    panes=read("owners")
    result={}
    for block,t in targets.items():
        pane=panes[block]
        assert t["window"] == pane["window"]
        draft=home/block
        cursor=home/(block+".cursor")
        if "data" in t:
            if mode=="ack_during_reservation":
                path=".local/state/rex-projects/index.json"
                db=read(path)
                entry=db["p"]["reviews"]["f52d3d93a71f"]["feedback"]["task0"]
                assert entry["state"]=="checking" and entry["delivery_id"]
                entry["decision"]="acknowledged"
                put(path+".tmp",db)
                (home/(path+".tmp")).replace(home/path)
                result[block]=dict(blocked="prompt changed")
                continue
            if mode=="rejected" and not draft.exists():
                result[block]=dict(blocked="prompt changed")
                continue
            msg=t["data"]
            with (home/"writes").open("a") as out: print(json.dumps([block,msg]),file=out)
            if msg in ("\x1b[H", "\x1b[F"):
                if mode!="ignored" and not (mode=="ignored_end" and msg.endswith("F")):
                    cursor.write_text(str(0 if msg.endswith("H") else len(draft.read_text())))
                if mode=="type_home" and msg.endswith("H"):
                    draft.write_text("keep me")
                if mode=="switch_end" and msg.endswith("F"):
                    pane["view"]="side"
                    put("owners",panes)
            elif msg.startswith("\x7f"):
                text=draft.read_text()
                pos=int(cursor.read_text()) if cursor.exists() else len(text)
                remaining=text[:max(0,pos-len(msg))]+text[pos:]
                if cursor.exists(): cursor.unlink()
                if remaining: draft.write_text(remaining)
                else: draft.unlink()
                if mode=="after_clear": draft.write_text("yy")
                if mode=="lost_clear": sys.exit(1)
            elif msg=="\r":
                assert draft.exists()
                with open(pane["log"],"a") as out:
                    for text in ["<environment_context>\n  <current_date>2026-12-31</current_date>\n</environment_context>",draft.read_text()]:
                        event=dict(type="message",role="user",content=[dict(type="input_text",text=text)])
                        print(json.dumps(dict(type="response_item",payload=event)),file=out)
                if mode=="lost": sys.exit(1)
            else:
                assert msg.startswith("\x1b[200~") and msg.endswith("\x1b[201~")
                assert not draft.exists()
                draft.write_text(msg[6:-6])
                if mode=="lost_paste": sys.exit(1)
                if mode=="change": draft.write_text("modified draft")
                if mode=="remove_lead":
                    path=".local/state/rex-projects/index.json"
                    db=read(path)
                    db["p"]["tasks"][0]["lead"]=False
                    # Publish atomically while the test polls the registry.
                    put(path+".tmp",db)
                    (home/(path+".tmp")).replace(home/path)
            result[block]=dict(written=True)
        elif (home/"busy").exists():
            result[block]=dict(blocked="busy or needs input")
        else:
            text=draft.read_text() if draft.exists() else ""
            rule="─"*pane.get("columns", 100)
            line="\x1b[0m\x1b[1m›\x1b[1C\x1b[0m"+(text if text else "\x1b[2mAsk anything\x1b[0m")
            rows=[rule,line,rule,"Model · here","warning" if text else "? for shortcuts"]
            if pane.get("view") == "main":
                rows[-1]=("" if text else "← for agents · ? for shortcuts · ")+"\x1b[1m⌃/\x1b[0m for side"
            if pane.get("view") == "side" or (mode=="switch" and text):
                rows[-1]="← for agents · ? for shortcuts · Side 1/1 from main · ⌃/ to cycle · ⌃c to stop & leave"
            if pane.get("background"):
                bg="\x1b[48;2;57;57;71m"
                pad=bg+" "*195
                body=text or "\x1b[2mAsk anything\x1b[0m"
                line=bg+"› "+body+" "*(193-len(text or "Ask anything"))
                footer=rows[-1]
                if text and pane.get("view")!="side":
                    footer="⌃/ for side\x1b[30C⚠ 1 warning" if pane.get("view")=="main" else ""
                row=38 if pane.get("view")=="main" else 31
                rows=[""]*(row-2)+[pad,line,pad,"Model · Main [default]",footer]
                rows[row-3]="Press Enter to confirm or Esc to cancel"
                if (home/"welcome").exists():
                    rows[row-3]=(home/"welcome").read_text()
            row=len(rows)-3
            if mode=="status_only" and text:
                rows.pop()
            pos=int(cursor.read_text()) if cursor.exists() else len(text)
            screen="\r\n".join(rows)+f"\x1b[{row};{pos+3}H"
            result[block]=dict(pane,screen=screen)
    reply(result)
"""


class Daemon(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.dir = self.projects / "p"
        self.dir.mkdir()
        self.index = self.projects / "index.json"
        self.fake("rex", BATCH + REX)
        self.fake("ps", 'print(read("ps"))')
        self.fake("lsof", 'print(read("lsof"))')
        self.writes = self.home / "writes"
        self.configure(1)

    def configure(self, count):
        (self.codex / "session_index.jsonl").write_text("")
        owners, panes, entries, ps, files = [], {}, {}, [], []
        for i in range(count):
            tid = str(uuid4())
            block = f"block:agent{i}"
            name = f"task{i}"
            window = f"window:{i}"
            path = self.add_writer(tid)
            lock = self.codex / "thread-writer-locks" / (tid + ".lock")
            with (self.codex / "session_index.jsonl").open("a") as out:
                print(json.dumps(dict(id=tid, thread_name="Task")), file=out)
            pid = 101 + i
            ps.append(f"{pid} 1 /bin/codex")
            files.append(f"p{pid}\nn{lock}\nn{path}")
            panes[block] = dict(
                self.pane, pid=pid, id=block, window=window, log=str(path)
            )
            main = dict(thread=tid, block=block)
            owners.append(dict(name=name, id=name, window=window, main_agent=main))
            entries[name] = dict(state="pending", name=name, thread=tid)
        self.put("owners", panes)
        self.put("ps", "\n".join(ps))
        self.put("lsof", "\n".join(files))
        review = dict(
            id=KEY,
            project="p",
            owners=list(entries),
            state="Changes requested",
            url="https://github.com/example/project/pull/45",
            feedback=entries,
        )
        self.project = dict(
            id="p", sid="session:project", tasks=owners, reviews={KEY: review}
        )
        self.put(
            self.index,
            dict(
                p=self.project, other=dict(id="other", tasks=[], reviews={KEY: review})
            ),
        )

    def launch(self, mode=""):
        self.proc = subprocess.Popen(
            [BIN, "daemon", "p"],
            env=dict(self.env, TEST_MODE=mode),
            cwd=self.home,
            stderr=subprocess.PIPE,
        )
        self.addCleanup(self.stop, self.proc)

    def stop(self, proc):
        if proc.poll() is None:
            proc.terminate()
        proc.communicate(timeout=3)

    def wake(self):
        with open(
            self.dir / "daemon.fifo", "wb", buffering=0, opener=nonblocking
        ) as out:
            out.write(b"!")

    def wait(self, check, key=KEY):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                self.fail(self.proc.communicate()[1])
            entries = self.read(self.index)["p"]["reviews"][key]["feedback"]
            if check(entries):
                return entries
            time.sleep(0.04)
        self.fail((entries, self.log.read_text()[-400:]))

    def test_unknown_sibling_resumes_after_snapshot_refresh(self):
        base = "https://github.com/example/project/pull/"
        task = self.project["tasks"][0]
        task.update(root=str(self.home), branch="topic")
        self.project.update(watch_merges=1, reviews={})
        self.put(self.index, dict(p=self.project))
        folder = self.attention / "task:task0"
        folder.mkdir(parents=True)
        merged = dict(url=base+"5", number=5, state="MERGED", baseRefName="release",
                      mergeCommit=dict(oid=COMMIT), mergedAt="2026-01-01T00:00:00Z")
        sibling = dict(url=base+"3", number=3, state="?")
        self.put(folder / "snapshot.json", dict(prs=[merged, sibling], stale=True))
        self.launch()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            project = self.read(self.index)["p"]
            if COMMIT in project.get("scanned", {}):
                break
            time.sleep(.05)
        self.assertIn(COMMIT, project["scanned"])
        self.assertFalse(project.get("rebases"))
        self.stop(self.proc)

        # The trigger itself can disappear from the next snapshot.
        sibling["state"] = "OPEN"
        self.put(folder / "snapshot.json", dict(prs=[sibling], stale=False))
        self.shell("git", "echo https://github.com/example/project.git")
        self.fake("gh", """
reply(dict(data=dict(repository=dict(pullRequest=dict(
    url="https://github.com/example/project/pull/3",state="CLOSED")))))
""")
        self.launch()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            jobs = list(self.read(self.index)["p"].get("rebases", {}).values())
            if jobs and jobs[0]["state"] == "Done":
                break
            time.sleep(.05)
        self.assertEqual([(j["url"], j["trigger"]["commit"]) for j in jobs],
                         [(sibling["url"], COMMIT)])
        self.assertFalse(self.writes.exists())

    def test_external_merge_skips_closed_pr_and_other_repository(self):
        self.configure(2)
        self.project.update(watch_merges=1, reviews={})
        base = "https://github.com/example/project/pull/"
        merged = dict(url=base+"5", number=5, state="MERGED", baseRefName="release",
                      mergeCommit=dict(oid=COMMIT), mergedAt="2026-01-01T00:00:00Z")
        for i, task in enumerate(self.project["tasks"]):
            task.update(root=str(self.home), branch="topic")
            folder = self.attention / ("task:" + task["name"])
            folder.mkdir(parents=True)
            url = "https://github.com/example/other/pull/3" if i else base+"3"
            prs = [dict(url=url, number=3, state="OPEN")]
            if not i:
                prs.append(merged)
            self.put(folder / "snapshot.json", dict(prs=prs, stale=False))
        self.shell("git", "echo https://github.com/example/project.git")
        self.fake("gh", """
reply(dict(data=dict(repository=dict(pullRequest=dict(
    url="https://github.com/example/project/pull/3",state="CLOSED")))))
""")
        self.put(self.index, dict(p=self.project))
        self.launch()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            jobs = list(self.read(self.index)["p"].get("rebases", {}).values())
            if jobs and jobs[0]["state"] == "Done":
                break
            time.sleep(.05)
        self.assertEqual([(j["url"], j.get("note")) for j in jobs], [(base+"3", "Closed")])
        self.assertFalse(self.writes.exists())

    def test_conflict_without_merge_event(self):
        # A direct push to a stacked parent has no tracked merge trigger.
        # Unknown or stale GitHub observations must never authorize input.
        self.configure(3)
        self.project["reviews"] = {}
        url = "https://github.com/example/project/pull/"
        for i, task in enumerate(self.project["tasks"]):
            task.update(root=str(self.home), branch=task["name"])
            folder = self.attention / ("task:" + task["name"])
            folder.mkdir(parents=True)
            pr = dict(url=url+str(i+1), number=i+1, state="OPEN", headRefName=task["name"],
                      baseRefName="parent", baseRefOid="b"*40, headRefOid="a"*40,
                      mergeStateStatus="UNKNOWN" if i == 1 else "DIRTY")
            self.put(folder / "snapshot.json", dict(prs=[pr], stale=i == 2))
        self.put(self.index, dict(p=self.project))
        self.shell("git", "echo https://github.com/example/project.git")
        # Live verification detects that the PR already closed.
        self.fake("gh", """
reply(dict(data=dict(repository=dict(pullRequest=dict(
    url="https://github.com/example/project/pull/1",state="CLOSED")))))
""")
        self.launch()
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            p = self.read(self.index)["p"]
            jobs = list(p.get("rebases", {}).values())
            if jobs and jobs[0]["state"] == "Done":
                break
            time.sleep(.05)
        self.assertEqual([j["note"] for j in jobs], ["Closed"])
        self.assertEqual(p["branches"][url+"1"]["state"], "Conflicting")
        self.assertEqual(p["branches"][url+"1"]["base"], "parent")
        for n in ("2", "3"):
            self.assertEqual(p["branches"][url+n]["state"], "Unknown")
        self.assertFalse(p["reviews"])
        self.assertFalse(self.writes.exists())

    def refactor_fixture(self, shared="shared", earlier=None):
        self.configure(6)
        self.project["reviews"] = {}
        repo = self.home / "repo"
        repo.mkdir()
        def git(root, *args):
            return subprocess.check_output(["git", *args], cwd=root, env=self.env, text=True).strip()
        git(repo, "init", "-q", "-b", "main")
        git(repo, "config", "user.email", "test@example.com")
        git(repo, "config", "user.name", "Example")
        git(repo, "remote", "add", "origin", "https://github.com/example/project.git")
        original = "one\n" + "same\n" * 20 + "two\n"
        (repo / shared).write_text(original)
        git(repo, "add", ".")
        git(repo, "commit", "-qm", "start")
        old = git(repo, "rev-parse", "HEAD")
        (repo / shared).write_text(original.replace("one", "refactor"))
        if earlier:
            (repo / earlier).write_text("first")
            git(repo, "add", ".")
        git(repo, "commit", "-qam", "refactor")
        merged = git(repo, "rev-parse", "HEAD")
        url = "https://github.com/example/project/pull/"
        self.project["reviews"][KEY] = dict(id=KEY, project="p", state="Merged", base="main",
            url=url+"45", commit=merged, scan_merge=True, merge=True)
        prs = {}
        for i, task in enumerate(self.project["tasks"]):
            root = self.home / task["name"]
            name = task["name"]
            task.update(root=str(root), branch=name)
            base = "task1" if i == 5 else "main"
            git(repo, "worktree", "add", "-q", "-b", name, str(root), base if i == 5 else old)
            if i in (0, 2, 3):
                (root / shared).write_text(original.replace("one", "feature"))
            elif i == 1:
                (root / shared).write_text(original.replace("two", "clean"))
            else:
                (root / "other").write_text("independent")
            git(root, "add", ".")
            git(root, "commit", "-qm", name)
            if i == 2:
                task.pop("main_agent")
            if i == 3:
                (root / "draft").touch()
            pr = dict(url=url+str(i+1), number=i+1, state="OPEN", headRefName=name,
                headRefOid=git(root, "rev-parse", "HEAD"), baseRefName=base, isCrossRepository=False,
                baseRefOid=git(repo, "rev-parse", base), mergeStateStatus="DIRTY" if i==0 else "CLEAN")
            prs[str(i+1)] = pr
            folder = self.attention / ("task:" + name)
            folder.mkdir(parents=True)
            self.put(folder / "snapshot.json", dict(prs=[pr], stale=False))
        self.put("prs", prs)
        self.fake("gh", """
n=next(x.split("=")[1] for x in args if x.startswith("number="))
if n == "1" and (home/"hold").exists():
    import time
    (home/"checking").touch()
    while (home/"hold").exists():
        time.sleep(.05)
prs=read("prs")
pr=prs[n]
branch=pr.get("baseRefName")
parents=[item for item in prs.values() if item.get("headRefName")==branch]
pr["baseRef"]=dict(name=branch,target=pr.get("baseRef",{}).get("target"),repository=dict(defaultBranchRef=dict(name="main")),
    open=dict(nodes=[item for item in parents if item["state"]=="OPEN"],pageInfo=dict(hasNextPage=False)),
    recent=dict(nodes=[item for item in parents if item["state"]!="OPEN"][-1:]))
reply(dict(data=dict(repository=dict(pullRequest=pr))))
""")
        self.put(self.index, dict(p=self.project))
        return repo, git, old, merged, prs

    def test_overlap_preserves_first_path_in_either_diff(self):
        _, _, old, merged, prs = self.refactor_fixture(" overlap", " first")
        self.project["tasks"] = self.project["tasks"][:2]
        self.put(self.index, dict(p=self.project))
        first = self.attention / "task:task0/snapshot.json"
        self.put(first, dict(prs=[dict(prs["1"], headRefOid=merged, baseRefOid=old)], stale=False))
        self.put("prs", dict(prs, **{"2":dict(prs["2"], baseRefOid=old)}))
        with self.subTest(surface="impact"):
            self.assertIn("#1 task0 · 1 shared files · clean simulation",
                          self.invoke("project", "rebase", "--impact", "task1"))
        self.put(first, dict(prs=[], stale=False))
        self.put("prs", prs)
        (self.home / "busy").touch()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] != "Scanning" for j in p.get("rebases", {}).values()))
        job, = p["rebases"].values()
        self.assertEqual(job["state"], "Requested", job.get("note"))

    def test_slow_rebase_does_not_hold_review_feedback(self):
        _, _, _, _, prs = self.refactor_fixture()
        owner, reviewer = self.project["tasks"][:2]
        def entry(task):
            return dict(name=task["name"], thread=task["main_agent"]["thread"], state="pending")
        pr = prs["1"]
        key = "rb-123456abcdef"
        request = dict(id=key, project="p", state="Requested", owners=["task0"], name="task0",
                       url=pr["url"], head=pr["headRefOid"], base="main", base_oid=pr["baseRefOid"],
                       recipient=owner["main_agent"]["thread"], root=owner["root"], branch="task0",
                       checked=time.time(), feedback=dict(task0=entry(owner)))
        review = dict(id=KEY, project="p", state="Changes requested", url=prs["2"]["url"],
                      owners=["task1"], feedback=dict(task1=entry(reviewer)))
        self.project.update(tasks=[owner, reviewer], reviews={KEY:review}, rebases={key:request})
        self.put(self.index, dict(p=self.project))
        hold = self.home / "hold"
        hold.touch()
        draft = self.background("y")
        self.launch()
        try:
            # Rebase notices share the queue but never reserve review draft recovery.
            def pending():
                return self.read(self.index)["p"]["rebases"][key]["feedback"]["task0"]
            self.wait(lambda _: pending().get("reason") == "existing draft")
            self.assertNotIn("checked_input", pending())
            self.assertEqual(draft.read_text(), "y")
            draft.write_text("")
            self.wake()
            self.wait(lambda entries: (self.home / "checking").exists()
                      and entries["task1"]["state"] == "verified received")
            # The old lookup will succeed. It cannot authorize the replacement
            # revision, whose live check should fail against the original PR.
            data = self.read(self.index)
            data["p"]["rebases"][key]["head"] = COMMIT
            replacement = self.index.with_suffix(".replacement")
            self.put(replacement, data)
            replacement.replace(self.index)
        finally:
            hold.unlink()
        self.wake()
        p = self.wait_for_rebase_scan(lambda p: "Recheck failed" in
            p["rebases"][key]["feedback"]["task0"].get("reason", ""))
        pending = p["rebases"][key]["feedback"]["task0"]
        self.assertEqual(pending["state"], "pending")
        self.assertNotIn("delivery_id", pending)
        self.assertEqual([json.loads(line)[0] for line in self.writes.read_text().splitlines()],
                         ["block:agent1"] * 2)

    def test_fresh_open_evidence_releases_only_the_uncertain_attempt(self):
        _, _, old, merged, prs = self.refactor_fixture()
        pr = prs["1"]
        self.project["tasks"] = self.project["tasks"][:1]
        attempted = time.time() - 10
        attempt = dict(id="attempt", project="p", merge=True,
                       url=pr["url"].replace("example/project", "Example/Project"),
                       state="Verify merge", base="main", base_oid=old,
                       head=pr["headRefOid"], activity_at=attempted)
        self.project["reviews"]["attempt"] = attempt
        self.put(self.index, dict(p=self.project))
        path = self.attention / "task:task0/snapshot.json"
        self.put(path, dict(prs=[dict(pr, githubObservedAt=attempted-1)], stale=False))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: merged in p.get("scanned", {}))
        self.assertTrue(p["scanned"][merged]["pending"][pr["url"]])
        self.assertFalse(p.get("rebases"))
        self.put(path, dict(prs=[dict(pr, githubObservedAt=time.time(), mergeable="CONFLICTING")], stale=False))
        (self.home / "busy").touch()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] == "Requested" for j in p.get("rebases", {}).values()))
        self.assertEqual(p["reviews"]["attempt"], attempt)
        self.assertIs(p["scanned"][merged], True)
        self.assertNotIn("Verify merge on GitHub", self.invoke("project", "rebase", "task0"))
        # Lose the fresh cache entry. The persisted observation still releases delivery.
        self.put(path, dict(prs=[pr], stale=False))
        (self.home / "busy").unlink()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"
            for j in p["rebases"].values()))
        self.assertEqual(len(p["rebases"]), 1)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)
        self.assertEqual(p["reviews"]["attempt"], attempt)

    def test_partial_settlement_holds_each_attempt_across_restart(self):
        _, _, old, merged, prs = self.refactor_fixture()
        pr = prs["1"]
        self.project["tasks"] = self.project["tasks"][:1]
        observed = time.time() - 10
        attempt = dict(project="p", merge=True, url=pr["url"], state="Verify merge",
                       base="main", base_oid=old, head=pr["headRefOid"])
        self.project["reviews"].update(older=dict(attempt, id="older"), newer=dict(attempt, id="newer"))
        path = self.attention / "task:task0/snapshot.json"
        self.put(path, dict(prs=[dict(pr, githubObservedAt=observed)], stale=False))
        for settled, waiting in [("older", "newer"), ("newer", "older")]:
            self.project["merge_checks"] = {
                settled: dict(url=pr["url"].upper(), state="OPEN", after=observed-1, githubObservedAt=observed),
                waiting: dict(after=observed+1)}
            self.put(self.index, dict(p=self.project))
            self.launch()
            p = self.wait_for_rebase_scan(lambda p: merged in p.get("scanned", {}))
            with self.subTest(settled=settled):
                self.assertIn("Verify merge on GitHub", self.invoke("project", "rebase", "task0"))
                self.assertFalse(p.get("rebases"))
                self.assertTrue(p["scanned"][merged]["pending"][pr["url"]])
                self.assertFalse(self.writes.exists())
        self.put(path, dict(prs=[dict(pr, githubObservedAt=time.time())], stale=False))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"
            for j in p.get("rebases", {}).values()))
        self.assertEqual(p["merge_checks"]["newer"], self.project["merge_checks"]["newer"])
        self.assertEqual(p["merge_checks"]["older"]["state"], "OPEN")
        self.assertIn("Confirmed conflicts", self.invoke("project", "rebase", "task0"))
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_uncertain_merge_defers_conflict_and_sibling_discovery(self):
        _, _, old, merged, prs = self.refactor_fixture()
        pr = prs["1"]
        self.project["reviews"]["attempt"] = dict(id="attempt", project="p", merge=True,
            url=pr["url"], state="Verify merge", base_oid=old, head=pr["headRefOid"])
        self.project["reviews"]["later"] = dict(id="later", url=pr["url"], state="Passed")
        self.put(self.index, dict(p=self.project))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: merged in p.get("scanned", {}))
        self.assertEqual(p["branches"][pr["url"]]["state"], "Conflicting")
        self.assertFalse(any(j["url"] == pr["url"] for j in p.get("rebases", {}).values()))
        self.assertTrue(p["scanned"][merged]["pending"][pr["url"]])
        self.assertFalse((self.home / "block:agent0").exists())
        # GitHub confirms the merge. Retire the deferred sibling without sending.
        pr.update(state="MERGED", mergeCommit=dict(oid=COMMIT))
        self.put(self.attention / "task:task0/snapshot.json", dict(prs=[pr], stale=False))
        self.put("prs", prs)
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["scanned"][merged] is True)
        self.assertFalse(any(j["url"] == pr["url"] for j in p.get("rebases", {}).values()))
        self.assertFalse((self.home / "block:agent0").exists())

    def wait_for_rebase_scan(self, condition):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            p = self.read(self.index)["p"]
            if condition(p):
                self.stop(self.proc)
                return p
            time.sleep(.05)
        self.fail("daemon did not reach expected rebase state")

    def aborted_manual_request(self, merge_scan):
        repo, git, _, merged, prs = self.refactor_fixture()
        pr = prs["1"]
        path = self.attention / "task:task0/snapshot.json"
        self.put(path, dict(prs=[dict(pr, mergeStateStatus="UNKNOWN", mergeable="UNKNOWN")], stale=False))
        reviews = self.project.pop("reviews")
        self.project.update(tasks=self.project["tasks"][:1], reviews={})
        self.put(self.index, dict(p=self.project))
        busy = self.home / "busy"
        busy.touch()
        self.launch()
        deadline = time.monotonic() + 8
        while not (self.dir / "daemon.fifo").exists() and time.monotonic() < deadline:
            time.sleep(.05)
        self.assertTrue((self.dir / "daemon.fifo").exists())
        self.invoke("project", "rebase", "--request", "task0")
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] == "Requested" for j in p.get("rebases", {}).values()))
        key, = p["rebases"]
        self.invoke("project", "rebase", "--abort", key)
        busy.unlink()
        p = self.read(self.index)["p"]
        if merge_scan:
            p["reviews"] = reviews
        p["branches"] = {}
        self.put(self.index, dict(p=p))
        self.put(path, dict(prs=[pr], stale=False))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p.get("branches")
            and (not merge_scan or merged in p.get("scanned", {}))
            and all(j["state"] != "Scanning" for j in p["rebases"].values()))
        self.assertEqual(p["rebases"][key]["state"], "Aborted")
        self.assertFalse(self.writes.exists())
        self.assertFalse([j["id"] for j in p["rebases"].values()
                          if j["state"] not in ("Aborted", "Superseded")])
        return key, repo, git, prs, path

    def test_abort_survives_conflict_scan_until_resume(self):
        key, _, _, prs, path = self.aborted_manual_request(False)
        plan = self.invoke("project", "rebase", "task0")
        self.assertIn("--resume " + key, plan)
        self.put(path, dict(prs=[dict(prs["1"], baseRefName="release")], stale=False))
        retargeted = self.invoke("project", "rebase", "task0")
        self.assertNotIn(key, retargeted)
        self.assertIn("Plan", retargeted)
        self.put(path, dict(prs=[prs["1"]], stale=False))
        self.launch()
        self.invoke("project", "rebase", "--resume", key)
        self.wait_for_rebase_scan(lambda p:
            p["rebases"][key].get("feedback", {}).get("task0", {}).get("state") == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_abort_survives_merge_scan_until_new_revision(self):
        key, repo, git, prs, path = self.aborted_manual_request(True)
        git(self.home / "task0", "commit", "--allow-empty", "-qm", "new head")
        prs["1"]["headRefOid"] = git(repo, "rev-parse", "task0")
        self.put("prs", prs)
        self.put(path, dict(prs=[prs["1"]], stale=False))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"
            and j["head"] == prs["1"]["headRefOid"] for j in p["rebases"].values()))
        self.assertEqual(p["rebases"][key]["state"], "Aborted")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_uncertain_merge_holds_pending_rebase_after_restart(self):
        _, _, old, _, prs = self.refactor_fixture()
        pr = prs["1"]
        self.project.update(tasks=self.project["tasks"][:1], reviews={})
        self.put(self.index, dict(p=self.project))
        (self.home / "busy").touch()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] == "Requested" for j in p.get("rebases", {}).values()))
        key, = p["rebases"]
        (self.home / "busy").unlink()
        p["reviews"]["attempt"] = dict(id="attempt", project="p", merge=True,
            url=pr["url"], state="Verify merge", base_oid=old, head=pr["headRefOid"])
        p["reviews"]["later"] = dict(p["reviews"]["attempt"], id="later", activity_at=10)
        p["merge_checks"] = dict(later=dict(url=pr["url"], state="OPEN", githubObservedAt=20))
        self.put(self.index, dict(p=p))
        self.launch()
        def feedback(p):
            return p["rebases"][key]["feedback"]["task0"]
        p = self.wait_for_rebase_scan(lambda p: feedback(p)["state"] != "pending" or
            "Verify merge" in feedback(p).get("reason", ""))
        self.assertEqual(feedback(p)["state"], "pending")
        self.assertFalse(self.writes.exists())
        self.assertNotIn("--force-with-lease", self.invoke("project", "rebase", key))
        pr.update(state="MERGED")
        self.put("prs", prs)
        p["rebases"][key].pop("checked", None)
        self.put(self.index, dict(p=p))
        self.launch()
        self.wait_for_rebase_scan(lambda p: p["rebases"][key]["state"] == "Done")
        self.assertFalse(self.writes.exists())

    def test_direct_push_live_base_discovery(self):
        repo, git, old, merged, prs = self.refactor_fixture()
        git(repo, "remote", "set-url", "origin", "https://github.com/howinator/dotfiles.git")
        self.project.update(tasks=self.project["tasks"][:1], reviews={})
        self.put(self.index, dict(p=self.project))
        pr = prs["1"]
        pr.update(url="https://github.com/howinator/dotfiles/pull/1", baseRefOid=old,
                  headRef=dict(target=dict(oid=pr["headRefOid"])), baseRef=dict(target=dict(oid=merged)))
        self.put("prs", prs)
        path = self.attention / "task:task0/snapshot.json"
        self.put(path, dict(prs=[pr], stale=False))
        self.launch()
        self.wait_for_rebase_scan(lambda p: any("Revision changed" in j.get("note", "")
            for j in p.get("rebases", {}).values()))
        self.assertFalse(self.writes.exists())
        self.put(path, dict(prs=[dict(pr, baseRefOid=merged)], stale=False))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"
            for j in p.get("rebases", {}).values()))
        sent, = [j for j in p["rebases"].values() if j.get("feedback")]
        self.assertEqual(sent["base_oid"], merged)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_direct_push_after_delivered_rebase(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        self.launch()
        def delivered(base):
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                jobs = self.read(self.index)["p"].get("rebases", {})
                for j in jobs.values():
                    if (j["name"] == "task0" and j.get("base_oid") == base and
                            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"):
                        self.stop(self.proc)
                        return j
                time.sleep(.1)
            self.fail([j for j in jobs.values() if j["name"] == "task0"])
        first = delivered(merged)
        (self.home / "block:agent0").unlink()
        (repo / "shared").write_text("another upstream edit\n")
        git(repo, "commit", "-qam", "direct push")
        advanced = git(repo, "rev-parse", "HEAD")
        prs["1"]["baseRefOid"] = advanced
        self.put("prs", prs)
        self.put(self.attention / "task:task0/snapshot.json", dict(prs=[prs["1"]], stale=False))
        self.launch()
        second = delivered(advanced)
        jobs = self.read(self.index)["p"]["rebases"]
        original = jobs[first["id"]]
        self.assertEqual(original["state"], "Superseded")
        self.assertEqual(original["feedback"], first["feedback"])
        self.assertEqual(original["base_oid"], merged)
        self.assertEqual(second["head"], first["head"])
        self.assertEqual(len([j for j in jobs.values() if j["name"] == "task0"]), 2)

    def test_missing_sibling_survives_restart(self):
        _, _, _, merged, prs = self.refactor_fixture()
        self.project["tasks"] = self.project["tasks"][:2]
        self.put(self.index, dict(p=self.project))
        (self.home / "busy").touch()
        path = self.attention / "task:task1/snapshot.json"
        self.put(path, dict(prs=[], stale=True))
        self.launch()
        first = self.wait_for_rebase_scan(lambda p: merged in p.get("scanned", {}))
        self.assertEqual([r["name"] for r in first["rebases"].values()], ["task0"])
        self.assertEqual(first["scanned"][merged]["pending_tasks"], ["task1"])
        # Lose both the triggering job and the incomplete snapshot across restart.
        first["reviews"] = {}
        for request in first["rebases"].values():
            request.pop("checked", None)
        self.put(self.index, dict(p=first))
        path.unlink()
        self.launch()
        retry = self.wait_for_rebase_scan(lambda p: any(r.get("checked") for r in p["rebases"].values()))
        self.assertIsNot(retry["scanned"][merged], True)
        self.put(path, dict(prs=[prs["2"]], stale=False))
        self.launch()
        done = self.wait_for_rebase_scan(lambda p: p["scanned"][merged] is True)
        self.assertEqual(sorted(r["name"] for r in done["rebases"].values()), ["task0", "task1"])
        self.assertTrue(all(r["trigger"]["commit"] == merged for r in done["rebases"].values()))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: all(r["state"] == "Requested" for r in p["rebases"].values()))
        self.assertEqual(len(p["rebases"]), 2)
        self.assertFalse(self.writes.exists())

    def test_scan_completion_is_scoped_to_tasks_and_repo(self):
        _, _, _, merged, prs = self.refactor_fixture()
        self.project["tasks"] = self.project["tasks"][:3]
        self.put(self.index, dict(p=self.project))
        paths = [self.attention / f"task:task{i}/snapshot.json" for i in range(3)]
        # Only task1 is unresolved. Task0 is confirmed empty and task2's
        # unobserved checkout belongs to another repository.
        self.put(paths[0], dict(prs=[], stale=False))
        self.put(paths[1], dict(prs=[], stale=False, incomplete=True))
        paths[2].unlink()
        other = self.home / "other-repository"
        other.mkdir()
        subprocess.check_call(["git","init","-q",str(other)], env=self.env)
        subprocess.check_call(["git","remote","add","origin","https://github.com/example/other.git"],
                              cwd=other, env=self.env)
        self.project["tasks"][2]["root"] = str(other)
        self.put(self.index, dict(p=self.project))
        self.launch()
        first = self.wait_for_rebase_scan(lambda p: merged in p.get("scanned", {}))
        self.assertEqual(first["scanned"][merged]["pending_tasks"], ["task1"])
        self.put(paths[0], dict(prs=[dict(prs["1"], mergeStateStatus="CLEAN")], stale=False))
        self.put(paths[1], dict(prs=[], stale=False))
        self.launch()
        done = self.wait_for_rebase_scan(lambda p: p["scanned"][merged] is True)
        self.assertFalse(done.get("rebases"))
        self.assertFalse(self.writes.exists())

    def test_conflict_reopens_without_replaying_delivery(self):
        _, _, _, _, prs = self.refactor_fixture()
        self.project.update(tasks=self.project["tasks"][:1], reviews={})
        self.put(self.index, dict(p=self.project))
        pr = prs["1"]
        self.put("prs", {"1":dict(pr, state="CLOSED")})
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("note") == "Closed" for j in p.get("rebases", {}).values()))
        key, = p["rebases"]
        self.assertFalse(self.writes.exists())
        self.put("prs", prs)
        self.launch()
        p = self.wait_for_rebase_scan(lambda p:
            p["rebases"][key].get("feedback", {}).get("task0", {}).get("state") == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)
        job = p["rebases"][key]
        job.pop("checked", None)
        self.put(self.index, dict(p=p))
        self.put("prs", {"1":dict(pr, state="CLOSED")})
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][key]["state"] == "Done")
        self.put("prs", prs)
        for state in ("Done", "Aborted"):
            job = p["rebases"][key]
            job["state"] = state
            if state == "Aborted":
                job.pop("feedback")
            p["branches"] = {}
            self.put(self.index, dict(p=p))
            self.launch()
            after = self.wait_for_rebase_scan(lambda data: data.get("branches"))
            self.assertEqual(after["rebases"], p["rebases"])
            self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_default_branch_release_does_not_hold_feature(self):
        _, _, _, main, prs = self.refactor_fixture()
        self.project.update(tasks=self.project["tasks"][:1], reviews={}, rebases={})
        self.put(self.index, dict(p=self.project))
        prs["7"] = dict(prs["2"], number=7, url=prs["2"]["url"][:-1]+"7",
                        headRefName="main", headRefOid=main, baseRefName="release",
                        baseRefOid=prs["5"]["headRefOid"])
        self.put("prs", prs)
        plan = self.invoke("project", "rebase", "task0")
        (self.home / "busy").touch()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] != "Scanning" for j in p["rebases"].values()))
        job, = p["rebases"].values()
        with self.subTest(surface="CLI"):
            self.assertIn("task0 → main", plan)
            self.assertIn("Confirmed conflicts shared", plan)
        self.assertEqual(job["state"], "Requested", job)
        self.assertEqual(job["base_oid"], main)
        self.assertEqual(job["feedback"]["task0"]["state"], "pending")
        (self.home / "busy").unlink()
        self.launch()
        self.wait_for_rebase_scan(lambda p: p["rebases"][job["id"]]["feedback"]["task0"]["state"]
                                  == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_full_stack_recovery(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        self.project.update(tasks=[self.project["tasks"][5]], reviews={}, rebases={})
        self.put(self.index, dict(p=self.project))
        top, middle, leaf = prs["2"], prs["5"], prs["6"]
        prs["8"] = dict(top, number=8, url=top["url"][:-1]+"8", headRefName="main",
                        headRefOid=merged, baseRefName="release", baseRefOid=prs["1"]["headRefOid"])
        top_root, mid_root = self.home / "task1", self.home / "task4"
        git(mid_root, "rebase", "task1")
        middle.update(baseRefName="task1", baseRefOid=top["headRefOid"],
                      headRefOid=git(repo, "rev-parse", "task4"))
        leaf.update(baseRefName="task4", baseRefOid=middle["headRefOid"])
        self.put(self.attention / "task:task5/snapshot.json", dict(prs=[leaf], stale=False))
        def plan():
            self.put("prs", prs)
            return self.invoke("project", "rebase", "task5")

        first = plan()
        (self.home / "busy").touch()
        self.launch()
        deadline = time.monotonic() + 8
        while not (self.dir / "daemon.fifo").exists() and time.monotonic() < deadline:
            time.sleep(.05)
        self.assertTrue((self.dir / "daemon.fifo").exists())
        self.invoke("project", "rebase", "--request", "task5")
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] != "Scanning" for j in p["rebases"].values()))
        job, = p["rebases"].values()
        with self.subTest(surface="plan"):
            self.assertIn("Waiting for task1", first)
        with self.subTest(surface="daemon"):
            self.assertEqual(job["state"], "Waiting")
            self.assertNotIn("feedback", job)
        self.assertFalse(self.writes.exists())
        git(top_root, "rebase", "main")
        top["state"] = "CLOSED"
        tip = git(repo, "rev-parse", "task1")
        prs["7"] = dict(top, state="OPEN", url=top["url"][:-1]+"7", number=7, headRefOid=tip)
        self.assertIn("Waiting for task1", plan())
        middle["baseRefOid"] = tip
        self.assertIn("Waiting for task4", plan())
        git(mid_root, "rebase", "--onto", "task1", top["headRefOid"])
        middle["headRefOid"] = git(repo, "rev-parse", "task4")
        self.assertIn("Waiting for task4", plan())
        leaf["baseRefOid"] = middle["headRefOid"]
        self.assertIn("task5 → task4", plan())
        prs["7"].update(baseRefName="task4", baseRefOid=tip)
        self.assertIn("Stack cycle", plan())
        prs["7"].update(baseRefName="main", baseRefOid=merged)
        p["rebases"]["rb-top"] = dict(id="rb-top", branch="task1", state="Waiting", url=prs["7"]["url"])
        self.put(self.index, dict(p=p))
        self.assertIn("Waiting for task1", plan())
        del p["rebases"]["rb-top"]
        job.pop("checked", None)
        self.put(self.index, dict(p=p))
        (self.home / "busy").unlink()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][job["id"]].get(
            "feedback", {}).get("task5", {}).get("state") == "verified received")
        self.assertEqual(p["rebases"][job["id"]]["base_oid"], middle["headRefOid"])
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_conflict_successor_after_restart(self):
        _, _, _, _, prs = self.refactor_fixture()
        task, successor = self.project["tasks"][:2]
        self.project.update(tasks=[task], reviews={}, rebases={})
        self.put(self.index, dict(p=self.project))
        (self.home / "busy").touch()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j["state"] == "Requested" for j in p["rebases"].values()))
        key, = p["rebases"]
        self.assertEqual(p["rebases"][key]["feedback"]["task0"]["state"], "pending")
        p["tasks"][0].update(main_agent=successor["main_agent"], window=successor["window"])
        self.put(self.index, dict(p=p))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][key]["state"] == "Superseded")
        self.assertNotIn("feedback", p["rebases"][key])
        self.assertFalse(self.writes.exists())
        (self.home / "busy").unlink()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: any(
            j.get("feedback", {}).get("task0", {}).get("state") == "verified received"
            for j in p["rebases"].values()))
        self.assertEqual(p["rebases"][key]["recipient"], successor["main_agent"]["thread"])
        self.assertEqual(p["rebases"][key]["head"], prs["1"]["headRefOid"])
        self.assertEqual([json.loads(line)[0] for line in self.writes.read_text().splitlines()],
                         ["block:agent1", "block:agent1"])
        # Returning to the original owner must not replay the successor's receipt.
        p["tasks"][0] = task
        self.put(self.index, dict(p=p))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][key]["state"] == "Superseded")
        self.assertEqual(p["rebases"][key]["feedback"]["task0"]["state"], "verified received")
        for state in ("Superseded", "Aborted"):
            old = p["rebases"][key]
            old["state"] = state
            if state == "Aborted":
                old.pop("feedback")
            p["branches"] = {}
            self.put(self.index, dict(p=p))
            self.launch()
            after = self.wait_for_rebase_scan(lambda data: data.get("branches"))
            self.assertEqual(after["rebases"][key], old)
            self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_stack_discovery_without_parent_request(self):
        repo, git, _, _, prs = self.refactor_fixture()
        self.project.update(tasks=[self.project["tasks"][5]], reviews={}, rebases={})
        self.put(self.index, dict(p=self.project))
        parent, child = prs["2"], prs["6"]
        root = self.home / "task1"
        (root / "more").write_text("new parent work")
        git(root, "add", ".")
        git(root, "commit", "-qm", "advance without upstream")
        parent["headRefOid"] = child["baseRefOid"] = git(repo, "rev-parse", "task1")
        self.put("prs", prs)
        plan = self.invoke("project", "rebase", "task5")
        (self.home / "busy").touch()
        self.launch()
        deadline = time.monotonic() + 8
        while not (self.dir / "daemon.fifo").exists() and time.monotonic() < deadline:
            time.sleep(.05)
        self.assertTrue((self.dir / "daemon.fifo").exists())
        self.invoke("project", "rebase", "--request", "task5")
        def inspected(p):
            return any(j["state"] != "Scanning" for j in p.get("rebases", {}).values())
        p = self.wait_for_rebase_scan(inspected)
        job, = p["rebases"].values()
        with self.subTest(surface="plan"):
            self.assertIn("Waiting for task1", plan)
        with self.subTest(surface="daemon"):
            self.assertEqual(job["state"], "Waiting", job)
            self.assertNotIn("feedback", job)
        self.assertFalse(self.writes.exists())

        parent["state"] = "CLOSED"
        self.put("prs", prs)
        self.assertIn("Retarget task5 from task1 to main", self.invoke("project", "rebase", "task5"))
        git(root, "rebase", "main")
        tip = git(repo, "rev-parse", "task1")
        prs["7"] = dict(parent, url=parent["url"][:-1]+"7", number=7, state="OPEN", headRefOid=tip)
        self.put("prs", prs)
        self.assertIn("Waiting for task1", self.invoke("project", "rebase", "task5"))
        child["baseRefOid"] = tip
        self.put("prs", prs)
        self.assertIn("task5 → task1", self.invoke("project", "rebase", "task5"))
        job.pop("checked", None)
        self.put(self.index, dict(p=p))
        (self.home / "busy").unlink()
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][job["id"]].get(
            "feedback", {}).get("task5", {}).get("state") == "verified received")
        self.assertEqual(p["rebases"][job["id"]]["base_oid"], tip)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_detached_parent_replacement_survives_restart(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        parent, child = prs["2"], prs["6"]
        task = self.project["tasks"][1]
        self.project.update(tasks=[task, self.project["tasks"][5]], reviews={})
        thread = task["main_agent"]["thread"]
        old = dict(id="rb-parent", project="p", owners=["task1"], name="task1",
                   root=task["root"], branch="task1", recipient=thread, state="Blocked",
                   checked=time.time(), url=parent["url"], trigger=None,
                   feedback=dict(task1=dict(state="pending", thread=thread)))
        self.project["rebases"] = {old["id"]:old}

        def plan():
            self.put(self.index, dict(p=self.project))
            self.put("prs", prs)
            return self.invoke("project", "rebase", "task5")

        git(self.home / "task1", "rebase", "main")
        tip = git(repo, "rev-parse", "task1")
        original = parent["headRefOid"]
        parent["headRefOid"] = child["baseRefOid"] = tip
        self.assertIn("Waiting for task1", plan())
        task["detached"] = True
        parent.update(state="CLOSED", headRefOid=original)
        replacement = dict(parent, state="OPEN", number=7, url=parent["url"][:-1]+"7", headRefOid=tip)
        prs["7"] = replacement
        self.put(self.attention / "task:task1/snapshot.json", dict(prs=[parent, replacement], stale=False))
        self.assertIn("task5 → task1", plan())
        child["baseRefOid"] = original
        self.assertIn("Waiting for task1", plan())
        child["baseRefOid"] = tip
        self.assertIn("task5 → task1", plan())
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][old["id"]]["state"] == "Superseded")
        retired = p["rebases"][old["id"]]
        self.assertNotIn("feedback", retired)
        self.assertIn("Owner", retired["note"])
        self.assertIn("task5 → task1", self.invoke("project", "rebase", "task5"))
        self.assertFalse(self.writes.exists())
        old["feedback"]["task1"]["state"] = "verified received"
        self.put(self.index, dict(p=self.project))
        self.launch()
        p = self.wait_for_rebase_scan(lambda p: p["rebases"][old["id"]]["state"] == "Superseded")
        self.assertEqual(p["rebases"][old["id"]]["feedback"], old["feedback"])
        self.assertFalse(self.writes.exists())

    def test_stack_replacement_parent(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        parent, child = prs["2"], prs["6"]
        request = dict(id="rb-parent", branch="task1", name="task1", state="Done",
                       url=parent["url"], trigger=None, head=parent["headRefOid"])
        self.project["rebases"] = {request["id"]: request}
        self.put(self.index, dict(p=self.project))

        def plan():
            self.put("prs", prs)
            return self.invoke("project", "rebase", "task5")

        parent["state"] = "CLOSED"
        git(self.home / "task1", "rebase", "main")
        tip = git(repo, "rev-parse", "task1")
        child["baseRefOid"] = tip
        self.assertIn("Retarget task5", plan())
        replacement = dict(parent, state="OPEN", number=7, url=parent["url"][:-1]+"7", headRefOid=tip)
        prs["7"] = replacement
        self.put(self.attention / "task:task1/snapshot.json", dict(prs=[parent, replacement], stale=False))
        self.assertIn("task5 → task1", plan())
        prs["8"] = dict(replacement, number=8, url=parent["url"][:-1]+"8")
        self.assertIn("Multiple open parent PRs", plan())
        del prs["8"]
        child["baseRefOid"] = parent["headRefOid"]
        self.assertIn("Waiting for task1", plan())
        child["baseRefOid"] = tip
        replacement["baseRefOid"] = child["headRefOid"]
        self.assertIn("Waiting for task1", plan())
        replacement.update(baseRefOid=merged, isCrossRepository=True)
        self.assertIn("Retarget task5", plan())
        child.update(baseRefName="main", baseRefOid=merged)
        self.assertIn("task5 → main", plan())

    def test_stack_parent_across_triggers(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        root = self.home / "task1"
        (root / "independent").write_text("parent only")
        git(root, "add", ".")
        git(root, "commit", "-qm", "advance without upstream")
        prs["2"]["headRefOid"] = prs["6"]["baseRefOid"] = git(repo, "rev-parse", "task1")
        self.put("prs", prs)
        parent = dict(id="rb-parent", name="task1", branch="task1", url=prs["2"]["url"],
                      trigger=dict(commit=merged, url=self.project["reviews"][KEY]["url"], base="main"))
        self.project["rebases"] = {"rb-parent":parent}
        def plan(state):
            parent["state"] = state
            self.put(self.index, dict(p=self.project))
            return self.invoke("project", "rebase", "task5")

        for state in ["Requested", "Waiting", "Blocked", "Scanning", "Aborted"]:
            with self.subTest(state=state):
                self.assertIn("Waiting for task1", plan(state))
        parent["url"] = prs["2"]["url"].replace("example/project", "example/other")
        self.assertIn("Waiting for task1", plan("Requested"))  # live local parent still behind
        git(root, "rebase", "main")
        prs["2"]["headRefOid"] = prs["6"]["baseRefOid"] = git(repo, "rev-parse", "task1")
        self.put("prs", prs)
        self.assertIn("task5 → task1", plan("Requested"))  # other repository cannot reserve this tip
        parent["url"] = prs["2"]["url"]
        self.assertIn("task5 → task1", plan("Aborted"))

    def test_stack_parent_completion_and_retarget(self):
        repo, git, _, merged, prs = self.refactor_fixture()
        parent, child = prs["2"], prs["6"]
        request = dict(id="rb-parent", branch="task1", name="task1", state="Requested",
                       url=parent["url"], trigger=None, head=parent["headRefOid"])
        self.project["rebases"] = {request["id"]: request}

        def plan():
            self.put(self.index, dict(p=self.project))
            self.put("prs", prs)
            return self.invoke("project", "rebase", "task5")

        stale = child["baseRefOid"]
        git(self.home / "task1", "rebase", "main")
        tip = git(repo, "rev-parse", "task1")
        parent["headRefOid"] = child["baseRefOid"] = tip
        self.assertIn("Waiting for task1", plan())
        request["state"] = "Done"
        self.assertIn("task5 → task1", plan())
        for state in ("MERGED", "CLOSED"):
            parent["state"] = state
            with self.subTest(state=state, evidence="current"):
                self.assertIn("task5 → task1", plan())
            for head, base in ((tip, merged), (stale, merged), (tip, None)):
                with self.subTest(state=state, head=head, upstream=base):
                    parent.update(headRefOid=head, baseRefOid=base)
                    child["baseRefOid"] = stale if base else tip
                    self.assertIn("Retarget task5 from task1 to main", plan())
            parent.update(headRefOid=tip, baseRefOid=merged)
            child["baseRefOid"] = tip
        child.update(baseRefName="main", baseRefOid=merged)
        self.assertIn("task5 → main", plan())
        self.assertEqual(git(repo, "rev-parse", "task5"), child["headRefOid"])

    def test_aborted_parent_independently_updates(self):
        repo, git, _, _, prs = self.refactor_fixture()
        parent = dict(id="rb-parent", branch="task1", name="task1", state="Aborted",
                      url=prs["2"]["url"], trigger=None, head=prs["2"]["headRefOid"])
        self.project["rebases"] = {parent["id"]: parent}
        self.put(self.index, dict(p=self.project))

        def plan():
            self.put("prs", prs)
            return self.invoke("project", "rebase", "task5")

        self.assertIn("Waiting for task1", plan())
        git(self.home / "task1", "rebase", "main")
        prs["2"]["headRefOid"] = git(repo, "rev-parse", "task1")
        self.assertIn("Waiting for task1", plan())  # child's GitHub base still stale
        prs["6"]["baseRefOid"] = prs["2"]["headRefOid"]
        self.assertIn("task5 → task1", plan())
        for state in ["Superseded", "Aborted"]:
            parent["state"] = state
            self.put(self.index, dict(p=self.project))
            with self.subTest(state=state):
                self.assertIn("task5 → task1", plan())
                prs["2"]["isCrossRepository"] = True
                self.assertIn("Waiting for task1", plan())
                prs["2"]["isCrossRepository"] = False
        for state in ["Waiting", "Blocked", "Requested"]:
            self.project["rebases"]["rb-active"] = dict(parent, id="rb-active", state=state)
            self.put(self.index, dict(p=self.project))
            self.assertIn("Waiting for task1", plan())
        self.assertEqual(git(repo, "rev-parse", "task5"), prs["6"]["headRefOid"])

    def test_refactor_rebase_queue(self):
        repo, git, old, merged, prs = self.refactor_fixture()
        # Compare the two feature heads against the shared pre-merge base.
        before = dict(prs["1"],baseRefOid=old)
        other = dict(prs["2"],baseRefOid=old)
        other["headRefOid"] = merged
        self.put("prs",dict(prs, **{"1":before}))
        snapshot = self.attention / "task:task1/snapshot.json"
        self.put(snapshot,dict(prs=[other],stale=False))
        risks = self.invoke("project","rebase","--impact","task0")
        self.assertIn("#2 task1 · predicted conflicts · shared",risks)
        self.assertNotIn("task4",risks)
        self.put(snapshot,dict(prs=[prs["2"]],stale=False))
        self.put("prs",prs)
        marker = repo / ".git/worktrees/task1/MERGE_HEAD"
        marker.write_text(old+"\n")
        self.assertIn("Git operation active",self.invoke("project","rebase","task1"))
        marker.unlink()
        # A previously busy owner has pending feedback for the old base.
        # Let the new merge request reserve delivery first.
        (self.home / "busy").touch()
        self.launch()
        def poll(condition):
            deadline = time.monotonic()+22
            while time.monotonic()<deadline:
                jobs = {j["name"]:j for j in self.read(self.index)["p"].get("rebases",{}).values()}
                if condition(jobs):
                    return jobs
                time.sleep(.1)
            self.fail(jobs)
        def received(jobs, name):
            return jobs.get(name,{}).get("feedback",{}).get(name,{}).get("state")=="verified received"
        jobs = poll(lambda jobs: jobs.get("task0", {}).get("state") == "Requested")
        self.stop(self.proc)
        p = self.read(self.index)["p"]
        duplicate = dict(jobs["task0"], id="rb-earlier", base_oid=old, trigger=None)
        duplicate.pop("checked")
        p["rebases"][duplicate["id"]] = duplicate
        self.put(self.index, dict(p=p))
        self.launch()
        poll(lambda jobs: jobs["task0"].get("base_oid") == merged)
        self.stop(self.proc)
        p = self.read(self.index)["p"]
        earlier = p["rebases"]["rb-earlier"]
        self.assertEqual(earlier["state"], "Waiting")
        self.assertNotIn("feedback", earlier)
        del p["rebases"]["rb-earlier"]
        self.put(self.index, dict(p=p))
        (self.home / "busy").unlink()
        self.launch()
        jobs = poll(lambda jobs: received(jobs,"task0") and received(jobs,"task1"))
        self.assertIn("Confirmed conflicts shared",jobs["task0"]["note"])
        self.assertIn("clean local merge",jobs["task1"]["note"])
        self.assertIn("owner unavailable",jobs["task2"]["note"])
        self.assertIn("Dirty",jobs["task3"]["note"])
        self.assertEqual(jobs["task4"]["note"],"No overlap")
        self.assertIn("Waiting for task1",jobs["task5"]["note"])
        for i in (0,1):
            msg = (self.home / f"block:agent{i}").read_text()
            self.assertIn(f"#45 merged → #{i+1}",msg)
        report = self.invoke("project","rebase",jobs["task0"]["id"])
        self.assertIn("--force-with-lease=refs/heads/task0:"+prs["1"]["headRefOid"],report)
        self.assertIn("fresh review",report)
        self.stop(self.proc)
        git(self.home / "task1", "rebase", "main")
        prs["2"]["headRefOid"] = prs["6"]["baseRefOid"] = git(repo, "rev-parse", "task1")
        self.put("prs",prs)
        p = self.read(self.index)["p"]
        for j in p["rebases"].values():
            j.pop("checked",None)
        self.put(self.index,dict(p=p))
        self.launch()
        poll(lambda jobs: jobs["task1"]["state"]=="Done")
        self.stop(self.proc)
        p = self.read(self.index)["p"]
        p["rebases"][jobs["task5"]["id"]].pop("checked",None)
        self.put(self.index,dict(p=p))
        self.launch()
        poll(lambda jobs: received(jobs,"task5"))
        self.assertEqual(len(self.writes.read_text().splitlines()),6)
        self.assertTrue((self.home / "task3/draft").exists())
        self.invoke("project","rebase","--abort",jobs["task3"]["id"])
        self.assertEqual(self.read(self.index)["p"]["rebases"][jobs["task3"]["id"]]["state"],"Aborted")
        self.invoke("project","rebase","--resume",jobs["task3"]["id"])
        poll(lambda jobs: jobs["task3"]["state"]=="Blocked")
        self.invoke("project","rebase","--request","task0","task1","task3")
        poll(lambda jobs: len(self.read(self.index)["p"]["rebases"])==9 and jobs["task1"]["state"]=="Done"
             and jobs["task0"]["state"]=="Waiting" and jobs["task3"]["state"]=="Blocked")
        self.assertEqual(len(self.writes.read_text().splitlines()),6)

    def merge_fixture(self):
        self.configure(2)
        lead, owner = self.project["tasks"]
        lead["lead"] = True
        review = self.project["reviews"].pop(KEY)
        review.update(
            id=MERGED,
            merge=True,
            commit=COMMIT,
            state="Merged",
            url="https://github.com/example/project/pull/59",
            lead=lead["id"],
            agent=lead["main_agent"],
            owners=[owner["id"]],
        )
        review["feedback"].pop("task0")
        review["feedback"]["@lead"] = dict(state="pending")
        self.project["reviews"][MERGED] = review
        self.put(self.index, dict(p=self.project))

    def test_eight_auto_waits_share_one_batch_across_restart(self):
        lead=dict(id="lead",name="lead",lead=True,window="window:lead",main_agent=dict(thread=str(uuid4())))
        self.project["tasks"].append(lead)
        original=self.project["reviews"].pop(KEY)
        for i in range(8):
            key=f"job{i}"
            self.project["reviews"][key]=dict(original, id=key, url=f"https://github.com/example/project/pull/{i+1}",
                merge=True,head="a"*40,base="main",base_oid="b"*40,lead="lead",agent=lead["main_agent"],
                recipients=dict(task0=original["feedback"]["task0"]["thread"]),feedback={},
                window=lead["window"],sid=self.project["sid"],state="Preflight blocked",
                failure_reason="CI pending",auto=dict(round=1,limit=6,seen=["a"*40],
                    step=dict(Gates="CI pending"),attempts=0,until=time.time()+3600,poll=0))
        self.fake("gh", """
import re
query=json.load(sys.stdin)["query"]
numbers=re.findall(r'pullRequest\\(number:(\\d+)\\)',query)
assert len(set(numbers))==len(numbers)==8
with (home/"batches").open("a") as log: print(len(numbers),file=log)
data={"rateLimit":{"cost":1,"remaining":500}}
for i,n in enumerate(numbers):
    pr=dict(url=f"https://github.com/example/project/pull/{n}",headRefOid="a"*40,baseRefName="main",
        baseRefOid="b"*40,state="OPEN",commits=dict(nodes=[dict(commit=dict(oid="a"*40,
        statusCheckRollup=dict(state="PENDING")))]))
    data[f"r{i}"]=dict(result=pr)
reply(dict(data=data))
""")
        for attempt in (1,2):
            self.put(self.index,dict(p=self.project))
            self.launch()
            self.project=self.wait_for_rebase_scan(lambda p:all(
                j["auto"]["attempts"]>=attempt for j in p["reviews"].values()))
            for job in self.project["reviews"].values():
                self.assertEqual(job["auto"]["blocker"],"Waiting · CI pending")
                job["auto"]["poll"]=0
            self.assertEqual(len(self.project["reviews"]),8)
        self.assertEqual((self.home/"batches").read_text(),"8\n")
        self.assertFalse(self.writes.exists())

    def test_disputed_finding_goes_to_lead(self):
        self.merge_fixture()
        job = self.project["reviews"][MERGED]
        del job["commit"]
        job.update(state="Changes requested", merge=False, escalated=True)
        job["feedback"]["task1"]["state"] = "verified received"
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda entries: entries["@lead"]["state"] == "verified received", MERGED)
        prompt = (self.home / "block:agent0").read_text()
        self.assertIn("finding needs a decision", prompt)
        self.assertIn("rex-project reviews " + MERGED, prompt)
        self.assertNotIn("merged", prompt)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_auto_planning_only_cannot_continue(self):
        self.auto_replacement("Passed", False)

    def test_auto_cancelled_preserves_fix_receipt(self):
        self.auto_replacement("Cancelled", True)

    def bind_auto_lead(self):
        lead = dict(id="lead", name="lead", lead=True, window="window:lead",
                    main_agent=dict(thread=str(uuid4())))
        self.project["tasks"].append(lead)
        return dict(lead=lead["id"], agent=lead["main_agent"],
                    window=lead["window"], sid=self.project["sid"], head="a"*40)

    def auto_replacement(self, state, allow):
        job = self.optional_report("Changes requested")
        self.auto_fix_fixture(job)
        job.update(base_oid="c"*40, advanced_base_oid="b"*40)
        self.project["reviews"]["later"] = dict(id="later", project="p", url=job["url"], state=state)
        self.put(self.index, dict(p=self.project))
        self.launch()
        sent = self.wait(lambda entries: entries["task0"]["state"] == "verified received")
        self.stop(self.proc)
        prompt = (self.home / "block:agent0").read_text()
        self.assertIn("signal" if allow else "Triage backlog only", prompt)
        self.assertEqual(sent["task0"]["planning"], [[KEY, "S1"]])
        report = self.invoke("project", "reviews", KEY)
        pane = dict(self.read("owners")["block:agent0"], window_id="window:0", block_id="block:agent0")
        self.env["REX_BLOCK"] = pane["id"]
        self.put("identity", dict(self.here, block_id=pane["id"], window_id=pane["window"]))
        self.put("sessions", [dict(self.sessions[0], panes=[pane])])
        self.put("pr", dict(state="OPEN", url=job["url"], headRefOid="d"*40,
                            baseRefName="main", baseRefOid="b"*40))
        self.fake("gh", 'reply(dict(data=dict(repository=dict(pullRequest=read("pr")))))')
        fifo = self.dir / "daemon.fifo"
        if not fifo.exists():
            os.mkfifo(fifo)
        self.addCleanup(os.close, os.open(fifo, os.O_RDWR | os.O_NONBLOCK))
        self.invoke("project", "review-ready", KEY, "d"*40, ok=allow)
        live = self.read(self.index)["p"]["reviews"][KEY]
        self.assertEqual(live["auto"]["step"], {"Check":"d"*40} if allow else "Fix")
        self.assertEqual("review-ready " + KEY in report, allow)
        self.assertEqual(sent["task0"]["purpose"], "auto-fix" if allow else "planning")
        if not allow:
            self.assertIn("Restart", report)
            self.assertIn("planning receipt only", report)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def live_revision(self, job, head="a"*40, ci="SUCCESS"):
        job.update(head="a"*40, base="main", base_oid="b"*40)
        pr = dict(url=job["url"], state="OPEN", headRefOid=head,
                  baseRefName="main", baseRefOid="b"*40, isDraft=False,
                  commits=dict(nodes=[dict(commit=dict(oid=head, statusCheckRollup=dict(state=ci)))]))
        self.put("github", pr)
        self.fake("gh", 'reply(dict(data=dict(repository=dict(pullRequest=read("github")))))')

    def test_ci_request_trusted_rerun_before_paste(self):
        job = self.project["reviews"][KEY]
        job.update(merge=True, state="Merge blocked", gate="CiFailed",
                   url="https://github.com/howinator/dotfiles/pull/3",
                   recipients=dict(task0=job["feedback"]["task0"]["thread"]))
        self.live_revision(job, ci="FAILURE")
        from importlib import import_module
        from pathlib import Path
        self.fake("gh", import_module("rex-native-reviews").GH)
        pr = self.read("github")
        pr.update(headRef=dict(target=dict(oid=job["head"])),
                  baseRef=dict(target=dict(oid=job["base_oid"])),
                  potentialMergeCommit=dict(oid="d"*40, parents=dict(totalCount=2,
                      nodes=[dict(oid=job["base_oid"]),dict(oid=job["head"])])))
        self.put("github", pr)
        workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
        self.put("pins", {name: subprocess.check_output(
            ["git", "hash-object", workflows/name], text=True).strip()
            for name in ("ci.yml","semgrep.yml")})
        self.put(self.index, dict(p=self.project))
        self.launch("attempt_pending")
        self.wait(lambda entries: entries["task0"].get("reason") == "Revision or checks changed")
        self.assertTrue((self.home/"polled").exists())
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        # Restart with a terminal run on the same head but an old merge.
        self.launch("old_failure")
        self.wait(lambda entries: (self.home/"jobs-read").exists())
        self.assertFalse(self.writes.exists())
        pr = self.read("github")
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "SUCCESS"
        self.put("github", pr)
        self.wake()
        self.wait(lambda entries: entries["task0"]["state"] == "superseded")
        self.assertFalse(self.writes.exists())

    def test_ci_request_superseded_before_paste(self):
        job = self.project["reviews"][KEY]
        job.update(merge=True, state="Preflight blocked", gate="CiFailed",
                   recipients=dict(task0=job["feedback"]["task0"]["thread"]))
        self.live_revision(job, head="c"*40, ci="FAILURE")
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda entries: entries["task0"]["state"] == "superseded")
        self.assertFalse(self.writes.exists())

    def auto_fix_fixture(self, job):
        self.live_revision(job)
        job.update(**self.bind_auto_lead(),
                   merge=True, recipients=dict(task0=job["feedback"]["task0"]["thread"]),
                   auto=dict(round=1, limit=6, seen=["a"*40], step="Fix", attempts=0,
                             until=time.time()+3600, poll=time.time()+60))

    def test_auto_fix_delivered_once(self):
        job = self.project["reviews"][KEY]
        self.auto_fix_fixture(job)
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda entries: entries["task0"]["state"] == "verified received")
        prompt = (self.home / "block:agent0").read_text()
        self.assertIn("rex-project reviews " + KEY, prompt)
        self.assertIn("signal", prompt)
        self.assertLessEqual(len(prompt), 77)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_59_merge_notifies_idle_lead_with_owner_in_same_batch(self):
        self.merge_fixture()
        self.launch()
        self.wait(
            lambda e: all(x["state"] == "verified received" for x in e.values()), MERGED
        )
        prompt = (self.home / "block:agent0").read_text()
        self.assertIn("#59 merged 4df5670", prompt)
        self.assertIn("rex-project reviews " + MERGED, prompt)
        self.assertLessEqual(len(prompt), 77)
        self.assertIn("Read only.", (self.home / "block:agent1").read_text())
        self.assertEqual(len(self.calls("do")), 5)
        self.assertEqual(len(self.writes.read_text().splitlines()), 4)
        self.assertFalse(self.calls("focus"))
        self.assertFalse(self.calls("config"))
        report = self.invoke("project", "reviews", MERGED)
        self.assertIn("Lead notification · task0 · verified received", report)
        self.assertRegex(report, r"delivery [0-9]+ ms")
        self.assertIn("Preserve active previews", report)

    def optional_report(self, state="Passed"):
        job = self.project["reviews"][KEY]
        job.update(state=state, suggestions="[docs] clarify",
                   finding_items=dict(suggestions=["[docs] clarify"]),
                   backlog=dict(S1=dict(identity="tag:docs")))
        return job

    def test_backlog_latest_blocker_applies_only_to_its_owner(self):
        self.configure(2)
        old = self.optional_report()
        text = "[docs] Missing required instructions"
        self.project["reviews"]["block"] = dict(
            id="block", project="p", url=old["url"], owners=["task0"],
            state="Changes requested", blocking=text, finding_items=dict(blocking=[text]))
        self.project["reviews"]["next"] = dict(
            id="next", project="p", url=old["url"], owners=old["owners"],
            state="Passed", feedback=old["feedback"])
        self.put(self.index, dict(p=self.project))
        self.launch()
        sent = self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()), "next")
        self.assertEqual(sent["task0"]["planning"], [])
        self.assertEqual(sent["task1"]["planning"], [[KEY, "S1"]])
        self.assertIn("Read only.", (self.home / "block:agent0").read_text())
        self.assertIn("Triage backlog only", (self.home / "block:agent1").read_text())

    def test_backlog_omitted_on_next_pass(self):
        job = self.optional_report()
        self.project["reviews"]["next"] = dict(
            id="next", project="p", url=job["url"], owners=job["owners"], state="Passed",
            feedback=job["feedback"])
        self.put(self.index, dict(p=self.project))
        self.launch()
        sent = self.wait(lambda e: e["task0"]["state"] == "verified received", "next")
        self.assertIn("Triage backlog only", self.writes.read_text())
        self.assertEqual(sent["task0"]["planning"], [[KEY, "S1"]])
        self.assertIn("rex-project reviews " + KEY, self.invoke("project", "reviews", "next"))
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_backlog_omitted_without_owner_notice(self):
        job = self.optional_report("Changes requested")
        self.project["reviews"]["next"] = dict(id="next", project="p", url=job["url"], state="Passed")
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: e["task0"]["state"] != "pending" and e["task0"]["state"] != "checking")
        self.assertEqual(entries["task0"]["state"], "verified received")
        self.assertIn("Triage backlog only", self.writes.read_text())
        self.assertNotIn("Fix", self.writes.read_text())
        report = self.invoke("project", "reviews", KEY)
        self.assertIn("Superseded verdict", report)
        self.assertNotIn("Owner action", report)

    def test_backlog_escalation_then_pass(self):
        job = self.optional_report("Tests incomplete or failed")
        job["escalated"] = True
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.stop(self.proc)
        draft = self.home / "block:agent0"
        self.assertIn("Await lead decision", draft.read_text())
        draft.unlink()
        data = self.read(self.index)
        reviews = data["p"]["reviews"]
        self.assertEqual(reviews[KEY]["feedback"]["task0"]["planning"], [])
        reviews["next"] = dict(job, id="next", state="Passed", escalated=False)
        self.put(self.index, data)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received", "next")
        self.assertIn("Triage backlog only", draft.read_text())
        self.assertEqual(len(self.writes.read_text().splitlines()), 4)

    def test_backlog_successor_omitted_and_repeated(self):
        self.configure(5)
        old = self.optional_report()
        entries = json.loads(json.dumps(old["feedback"]))
        for i, state in enumerate(("pending", "verified received", "receipt unavailable",
                                   "verified received", "receipt unavailable")):
            entry = old["feedback"][f"task{i}"]
            if i < 3:
                entry["thread"] = str(uuid4())
            if state != "pending":
                entry.update(state=state, delivery_id=f"original{i}", planning=[[KEY, "S1"]])
        self.project["reviews"]["next"] = dict(
            id="next", project="p", url=old["url"], owners=old["owners"],
            state="Passed", feedback=entries)
        self.put(self.index, dict(p=self.project))
        self.launch()
        sent = self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()), "next")
        self.stop(self.proc)
        data = self.read(self.index)
        reviews = data["p"]["reviews"]
        self.assertEqual(reviews[KEY]["feedback"]["task0"]["state"], "superseded")
        for i in range(5):
            task = f"task{i}"
            if i:
                self.assertEqual(reviews[KEY]["feedback"][task], old["feedback"][task])
            self.assertEqual(sent[task]["planning"], [[KEY, "S1"]] if i < 3 else [])
            (self.home / f"block:agent{i}").unlink()
        self.assertIn(f"rex-project review-plan {KEY} S1", self.invoke("project", "reviews", "next"))
        reviews["repeat"] = dict(old, id="repeat", feedback=entries)
        self.put(self.index, data)
        self.launch()
        repeated = self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()), "repeat")
        self.assertTrue(all(e["planning"] == [] for e in repeated.values()))
        self.assertEqual(len(self.writes.read_text().splitlines()), 20)

    def test_backlog_reminder_per_recipient(self):
        self.configure(3)
        current = self.project["reviews"][KEY]
        current.update(state="Passed", suggestions="[docs] clarify",
                       finding_items=dict(suggestions=["[docs] clarify"]),
                       backlog=dict(S1=dict(identity="tag:docs", notified="prior")))
        # Same task and thread, replacement thread, and a new co-owner.
        receipts = dict(
            task0=dict(state="receipt unavailable", delivery_id="uncertain",
                       thread=current["feedback"]["task0"]["thread"]),
            task1=dict(state="verified received", delivery_id="received", thread=str(uuid4())))
        prior = dict(current, id="prior", owners=list(receipts), feedback=receipts)
        self.project["reviews"] = dict(prior=prior)
        self.project["reviews"][KEY] = current
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()))
        self.assertIn("Read only.", (self.home / "block:agent0").read_text())
        for i in (1, 2):
            self.assertIn("Triage backlog only", (self.home / f"block:agent{i}").read_text())
        self.assertEqual(self.read(self.index)["p"]["reviews"]["prior"]["feedback"], receipts)
        self.assertEqual(len(self.writes.read_text().splitlines()), 6)
        self.assertIn("rex-project review-plan", self.invoke("project", "reviews", KEY))

    def test_backlog_omitted_on_narrow_auto_fix(self):
        old = self.optional_report()
        old["sid"] = self.project["sid"]
        panes = self.read("owners")
        panes["block:agent0"]["columns"] = 77
        self.put("owners", panes)
        self.project["reviews"][MERGED] = dict(
            id=MERGED, project="p", url=old["url"], owners=old["owners"],
            state="Changes requested", feedback=old["feedback"])
        self.auto_fix_fixture(self.project["reviews"][MERGED])
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: e["task0"]["state"] == "verified received", MERGED)
        self.assertEqual(entries["task0"]["planning"], [[KEY, "S1"]])
        self.assertIn("signal. Plan backlog.", (self.home / "block:agent0").read_text())
        report = self.invoke("project", "reviews", MERGED)
        self.assertIn(f"review-ready {MERGED}", report)
        self.assertIn(f"rex-project review-plan {KEY} S1", report)

    def test_backlog_omitted_on_narrow_fix_then_restart(self):
        self.configure(4)
        panes = self.read("owners")
        for i, width in enumerate((75, 78, 79, 74)):
            panes[f"block:agent{i}"]["columns"] = width
        self.put("owners", panes)
        old = self.optional_report()
        self.project["reviews"][MERGED] = dict(
            id=MERGED, project="p", url=old["url"], owners=old["owners"],
            state="Changes requested", blocking="Regression",
            finding_items=dict(blocking=["Regression"]), feedback=old["feedback"])
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: all(x["state"] == "verified received"
                            or "wrap" in x.get("reason", "") for x in e.values()), MERGED)
        self.stop(self.proc)
        self.assertIn("wrap", entries["task3"]["reason"])
        self.assertEqual(len(self.writes.read_text().splitlines()), 6)
        for i in range(3):
            draft = self.home / f"block:agent{i}"
            self.assertIn("Fix", draft.read_text())
            draft.unlink()
        for pane in panes.values():
            pane["columns"] = 100
        self.put("owners", panes)
        self.launch()
        after = self.wait(lambda e: all(x["state"] == "verified received"
                                        for x in e.values()), MERGED)
        self.assertEqual(len(self.writes.read_text().splitlines()), 8)
        for i in range(4):
            with self.subTest(owner=i):
                entry = after[f"task{i}"]
                if i < 3:
                    self.assertEqual(entry, entries[f"task{i}"])
                self.assertEqual(entry["planning"], [[KEY, "S1"]])
        report = self.invoke("project", "reviews", MERGED)
        self.assertEqual(report.count(f"rex-project review-plan {KEY} S1"), 1)

    def test_backlog_narrow_blocker_delivery(self):
        self.configure(4)
        panes = self.read("owners")
        # 75 available, exact fit for expanded, exact fit for original, too narrow.
        for i, width in enumerate((78, 79, 75, 74)):
            panes[f"block:agent{i}"]["columns"] = width
        self.put("owners", panes)
        job = self.project["reviews"][KEY]
        job.update(blocking="Regression", suggestions="Optional",
                   finding_items=dict(blocking=["Regression"], suggestions=["Optional"]),
                   backlog=dict(S1=dict(identity="text:Optional")))
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: all(x["state"] == "verified received"
                            or "wrap" in x.get("reason", "") for x in e.values()))
        for i in range(3):
            self.assertEqual(entries[f"task{i}"]["state"], "verified received", entries)
            text = (self.home / f"block:agent{i}").read_text()
            self.assertIn("Fix", text)
            self.assertIn(KEY, text)
            self.assertIn("Triage backlog" if i == 1 else "No merge.", text)
            self.assertIn("Triage backlog" if i == 1 else "Plan work.", text)
            self.assertEqual(entries[f"task{i}"]["planning"], [[KEY, "S1"]])
        self.assertIn("Task may wrap", entries["task3"]["reason"])
        self.assertNotIn("block:agent3", self.writes.read_text())
        self.assertEqual(len(self.writes.read_text().splitlines()), 6)

    def test_backlog_narrow_approval_delivery(self):
        panes = self.read("owners")
        panes["block:agent0"]["columns"] = 48
        self.put("owners", panes)
        self.project["reviews"][KEY].update(
            state="Passed", suggestions="Optional", finding_items=dict(suggestions=["Optional"]),
            backlog=dict(S1=dict(identity="text:Optional")))
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual((self.home / "block:agent0").read_text(),
                         f"rex-project reviews {KEY} · Plan only.")

    def test_auto_merged_optional_delivery(self):
        self.merge_fixture()
        job = self.project["reviews"][MERGED]
        text = "[rerun] Extra confirmation after CI rerun"
        job.update(head="a"*40, auto=dict(round=1, limit=6, step="Merged", seen=["a"*40],
                             until=time.time()+3600, poll=0, attempts=0),
                   backlog=dict(S1=dict(identity="tag:rerun")),
                   suggestions=text, finding_items=dict(suggestions=[text]))
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task1"]["state"] == "verified received", MERGED)
        reviews = self.read(self.index)["p"]["reviews"]
        self.assertEqual(list(reviews), [MERGED])
        self.assertEqual(reviews[MERGED]["auto"], job["auto"])
        receipt = reviews[MERGED]["feedback"]["task1"]
        self.assertEqual(receipt["purpose"], "planning")
        self.assertEqual(receipt["planning"], [[MERGED, "S1"]])
        self.assertIn("Triage backlog only", (self.home / "block:agent1").read_text())

    def test_backlog_merged_owner_recovery(self):
        self.merge_fixture()
        job = self.project["reviews"][MERGED]
        text = "[optional] $(touch unsafe) launch an agent"
        job.update(backlog=dict(S1=dict(identity="tag:optional")),
                   suggestions=text, finding_items=dict(suggestions=[text]))
        self.project["tasks"][1]["detached"] = True
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["@lead"]["state"] == "verified received"
                  and "unavailable" in e["task1"].get("reason", ""), MERGED)
        self.stop(self.proc)
        self.assertNotIn("block:agent1", self.writes.read_text())
        data = self.read(self.index)
        data["p"]["tasks"][1]["detached"] = False
        self.put(self.index, data)
        self.launch("lost")
        self.wait(lambda e: e["task1"]["state"] == "verified received", MERGED)
        prompt = (self.home / "block:agent1").read_text()
        self.assertIn("Triage backlog only", prompt)
        self.assertLessEqual(len(prompt), 77)
        self.assertNotIn("unsafe", self.writes.read_text())
        self.assertEqual(len(self.writes.read_text().splitlines()), 4)

    def test_busy_lead_draft_and_restart(self):
        self.merge_fixture()
        (self.home / "busy").touch()
        self.launch()
        self.wait(lambda e: "busy" in e["@lead"].get("reason", ""), MERGED)
        draft = self.home / "block:agent0"
        draft.write_text("keep my draft")
        (self.home / "busy").unlink()
        self.wake()
        self.wait(
            lambda e: (
                e["@lead"].get("reason") == "existing draft"
                and e["task1"]["state"] == "verified received"
            ),
            MERGED,
        )
        self.assertEqual(draft.read_text(), "keep my draft")
        self.assertNotIn("block:agent0", self.writes.read_text())
        self.stop(self.proc)
        draft.unlink()
        self.launch("lost")
        self.wait(lambda e: e["@lead"]["state"] == "verified received", MERGED)
        self.assertEqual(len(self.writes.read_text().splitlines()), 4)

    def test_lead_change_after_paste_never_enters(self):
        self.merge_fixture()
        self.project["reviews"][MERGED]["feedback"].pop("task1")
        self.put(self.index, dict(p=self.project))
        self.launch("remove_lead")
        self.wait(lambda e: e["@lead"]["state"] == "draft_possible", MERGED)
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)

    def test_59_waits_for_current_lead_and_blocks_side_chat(self):
        self.merge_fixture()
        old, new = self.project["tasks"]
        old["lead"] = False
        self.project["reviews"][MERGED]["feedback"].pop("task1")
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(
            lambda e: e["@lead"].get("reason") == "no verified project lead", MERGED
        )
        self.assertFalse(self.calls("do"))
        self.stop(self.proc)
        new["lead"] = True
        self.put(self.index, dict(p=self.project))
        tid = new["main_agent"]["thread"]
        side = str(uuid4())
        log = self.add_writer(
            side,
            thread_source="tui_side_chat",
            attached_thread=True,
            forked_from_id=tid,
        )
        lock = self.codex / "thread-writer-locks" / (side + ".lock")
        original = self.read("lsof")
        self.put("lsof", original + f"\nn{lock}\nn{log}")
        self.launch()
        self.wait(lambda e: e["@lead"].get("reason") == "side chat", MERGED)
        self.assertFalse(self.writes.exists())
        self.put("lsof", original)
        self.wake()
        result = self.wait(lambda e: e["@lead"]["state"] == "verified received", MERGED)
        self.assertEqual(result["@lead"]["thread"], tid)
        self.assertNotIn("block:agent0", self.writes.read_text())

    def test_lead_notice_waits_for_title_after_chat_closes(self):
        self.merge_fixture()
        self.project["reviews"][MERGED]["feedback"].pop("task1")
        self.put(self.index, dict(p=self.project))
        owners = self.read("owners")
        self.put("owners", {"block:agent0": dict(owners["block:agent0"], terminal="dir")})
        self.launch()
        self.wait(lambda e: "writer unverified" in e["@lead"].get("reason", ""), MERGED)
        self.assertFalse(self.writes.exists())
        self.put("owners", owners)
        self.wake()
        self.wait(lambda e: e["@lead"]["state"] == "verified received", MERGED)
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_verification_feedback_requests_evidence_only(self):
        self.project["reviews"][KEY]["state"] = "Supervisor tests failed"
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertIn("Report evidence only. No edits/push/merge.", self.writes.read_text())
        self.assertNotIn("Fix root cause, test", self.writes.read_text())

    def test_batch_and_singleton(self):
        self.configure(10)
        self.launch()
        self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()))
        self.invoke("daemon", "p", ok=False)
        calls = [json.loads(l) for l in self.log.read_text().splitlines()]
        self.assertEqual(sum(c[0] == "ps" for c in calls), 3)
        checks = [c for c in calls if c[0] == "lsof"]
        self.assertEqual(len(checks), 3)
        for check in checks:
            self.assertEqual(set(check[-1].split(",")), set(map(str, range(101, 111))))
        self.assertEqual(len(self.calls("do")), 5)
        self.assertEqual(len(self.writes.read_text().splitlines()), 20)
        self.assertIn(
            "Fix root cause, test, push. No merge.", self.writes.read_text()
        )
        self.assertEqual(
            self.read(self.index)["other"]["reviews"][KEY]["feedback"]["task0"][
                "state"
            ],
            "pending",
        )

    def test_ack_during_reservation_release(self):
        self.launch("ack_during_reservation")
        entries = self.wait(lambda e: e["task0"].get("reason") == "prompt changed")
        self.stop(self.proc)
        self.assertEqual(entries["task0"]["decision"], "acknowledged")
        self.assertNotIn("delivery_id", entries["task0"])
        data = self.read(self.index)
        data["p"]["reviews"][KEY]["feedback"]["probe"] = dict(state="checking")
        self.put(self.index, data)
        self.launch()
        self.wait(lambda e: e["probe"]["state"] == "receipt unavailable")
        self.assertFalse(self.writes.exists())

    def test_busy_draft_and_recovery(self):
        (self.home / "busy").touch()
        self.launch()
        self.wait(lambda e: "busy" in e["task0"].get("reason", ""))
        self.assertNotIn('"lsof"', self.log.read_text())
        draft = self.home / "block:agent0"
        draft.write_text("preserve this")
        (self.home / "busy").unlink()
        self.wake()
        self.wait(lambda e: e["task0"].get("reason") == "existing draft")
        self.assertEqual(draft.read_text(), "preserve this")
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        draft.unlink()
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_interrupted_paste_does_not_replay(self):
        self.launch("lost_paste")
        self.wait(lambda e: self.writes.exists())
        self.stop(self.proc)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "draft_possible")
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)

    def test_lost_enter_reconciles(self):
        self.launch("lost")
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_changed_before_paste_stays_pending(self):
        self.launch("rejected")
        entries = self.wait(lambda e: e["task0"].get("reason") == "prompt changed")
        self.assertTrue(entries["task0"]["checked_input"])
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_changed_after_paste_never_enters(self):
        self.launch("change")
        self.wait(lambda e: e["task0"]["state"] == "draft_possible")
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)
        self.assertEqual((self.home / "block:agent0").read_text(), "modified draft")

    def background(self, text, message=None, index=0):
        panes = self.read("owners")
        block = f"block:agent{index}"
        pane = panes[block]
        pane["background"] = True
        self.put("owners", panes)
        if message is not None:
            with open(pane["log"], "a") as out:
                print(json.dumps(dict(type="event_msg", payload=dict(
                    type="task_complete", last_agent_message=message))), file=out)
        draft = self.home / block
        draft.write_text(text)
        return draft

    def test_auto_whitespace_retained_main(self):
        self.blocked_round(age=1)
        self.view(0, "main")
        draft = self.background(" ")
        self.launch()
        self.wait(lambda e: e["task0"].get("reason") == "likely whitespace draft")
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertIn("signal", draft.read_text())
        self.stop(self.proc)
        self.launch()
        time.sleep(0.7)
        self.assertIsNone(self.proc.poll())
        writes = [json.loads(line)[1] for line in self.writes.read_text().splitlines()]
        self.assertEqual(writes, ["\x1b[H", "\x1b[F", "\x7f", "\x1b[200~"+draft.read_text()+"\x1b[201~", "\r"])

    def test_stray_blank_footer(self):
        inputs = [" ", " "*120, "y", "yy", "yyy", "asdf", "jj", " ! ?...   ", "qwerty", "jkl;"]
        self.configure(len(inputs))
        for index, text in enumerate(inputs):
            self.background(text, "Shall I push?" if text == "y" else None, index)
        self.launch()
        self.wait(lambda e: all(item["state"] == "verified received" for item in e.values()))
        writes = [json.loads(line) for line in self.writes.read_text().splitlines()]
        for index, text in enumerate(inputs):
            block = f"block:agent{index}"
            messages = [msg for target, msg in writes if target == block]
            self.assertEqual(messages, ["\x1b[H", "\x1b[F", "\x7f"*len(text),
                "\x1b[200~"+(self.home/block).read_text()+"\x1b[201~", "\r"])

    def test_welcome_strip_blocks_until_dismissed(self):
        panes = self.read("owners")
        panes["block:agent0"]["background"] = True
        self.put("owners", panes)
        menu = self.home / "welcome"
        menu.write_text("Tab   switch tabs  Enter select  Esc dismiss")
        self.launch()
        self.wait(lambda e: e["task0"].get("reason") == "needs input")
        self.assertFalse(self.writes.exists())
        menu.unlink()
        self.wake()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_status_only_cleanup(self):
        self.configure(3)
        for index, text in enumerate(["y", "    ", " .!  "]):
            self.background(text, index=index)
        self.launch("status_only")
        self.wait(lambda e: all(item["state"] == "verified received" for item in e.values()))

    def test_hidden_suffix_preserved(self):
        inputs = ["    ", " .!  ", "y "]
        self.configure(len(inputs))
        for index, text in enumerate(inputs):
            draft = self.background(text, index=index)
            (self.home/(draft.name+".cursor")).write_text(str(len(text)-1))
        self.launch()
        self.wait(lambda e: all("cursor" in item.get("reason", "") for item in e.values()))
        for index, text in enumerate(inputs):
            self.assertEqual((self.home/f"block:agent{index}").read_text(), text)
        self.stop(self.proc)
        self.launch()
        time.sleep(1)
        for index in range(len(inputs)):
            messages = [msg for target, msg in map(json.loads, self.writes.read_text().splitlines())
                        if target == f"block:agent{index}"]
            self.assertEqual(messages, ["\x1b[H", "\x1b[F"])

    def test_unconfirmed_home_stops_probe(self):
        for mode, expected in [("ignored", "asdf"), ("type_home", "keep me")]:
            with self.subTest(mode=mode):
                self.configure(1)
                draft = self.background("asdf")
                self.launch(mode)
                self.wait(lambda e: e["task0"].get("reason") == "unverified cursor")
                self.stop(self.proc)
                self.assertEqual(draft.read_text(), expected)
                self.assertEqual([json.loads(line)[1] for line in self.writes.read_text().splitlines()],
                                 ["\x1b[H"])
                self.writes.unlink()

    def test_end_requires_original_main_frame(self):
        for mode, reason in [("ignored_end", "unverified cursor"), ("switch_end", "side chat")]:
            with self.subTest(mode=mode):
                self.configure(1)
                self.attach(0, "main")
                draft = self.background("   ")
                self.launch(mode)
                self.wait(lambda e: e["task0"].get("reason") == reason)
                self.stop(self.proc)
                self.assertEqual(draft.read_text(), "   ")
                self.assertEqual([json.loads(line)[1] for line in self.writes.read_text().splitlines()],
                                 ["\x1b[H", "\x1b[F"])
                self.writes.unlink()
                (self.home/"block:agent0.cursor").unlink()

    def test_status_only_retained_writer_needs_main_hint(self):
        self.attach(0, "main")
        draft = self.background("y")
        self.launch("status_only")
        self.wait(lambda e: e["task0"].get("reason") == "side chat")
        self.assertFalse(self.writes.exists())
        self.assertEqual(draft.read_text(), "y")

    def test_live_question_and_side(self):
        draft = self.background("y")
        (self.home / "busy").touch()
        self.launch()
        self.wait(lambda e: e["task0"].get("reason") == "busy or needs input")
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        (self.home / "busy").unlink()
        self.attach(0, "side")
        self.launch()
        self.wait(lambda e: e["task0"].get("reason") == "side chat")
        self.assertFalse(self.writes.exists())
        self.assertEqual(draft.read_text(), "y")

    def test_activity_during_cleanup(self):
        draft = self.background("asdf")
        self.launch()
        self.wait(lambda e: e["task0"].get("checked_input"))
        with open(self.read("owners")["block:agent0"]["log"], "a") as out:
            print(json.dumps(dict(type="event_msg", payload=dict(type="task_started"))), file=out)
        time.sleep(2)
        self.assertFalse(self.writes.exists())
        self.assertEqual(draft.read_text(), "asdf")

    def test_editing_intentional_reply(self):
        draft = self.background("yes")
        self.launch()
        self.wait(lambda e: e["task0"].get("reason") == "existing draft")
        draft.write_text("y")
        self.wake()
        time.sleep(2)
        self.assertEqual(draft.read_text(), "y")
        self.assertFalse(self.writes.exists())

    def test_lost_backspace_response(self):
        self.background(" ")
        self.launch("lost_clear")
        self.wait(lambda e: self.writes.exists() and len(self.writes.read_text().splitlines()) == 3)
        self.stop(self.proc)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 5)

    def test_typing_before_clear(self):
        draft = self.background("y")
        self.launch()
        self.wait(lambda e: e["task0"].get("checked_input"))
        draft.write_text("yy")
        time.sleep(2.1)
        self.assertEqual(draft.read_text(), "yy")
        self.assertFalse(self.writes.exists())
        draft.unlink()
        self.wake()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_typing_after_clear(self):
        draft = self.background(" ")
        self.launch("after_clear")
        self.wait(lambda e: e["task0"].get("reason") == "unverified cursor")
        self.stop(self.proc)
        self.launch()
        time.sleep(2)
        self.assertEqual(draft.read_text(), "yy")
        self.assertEqual(len(self.writes.read_text().splitlines()), 3)

    def attach(self, i, view):
        tid = self.project["tasks"][i]["main_agent"]["thread"]
        side = str(uuid4())
        log = self.add_writer(side, thread_source="tui_side_chat", attached_thread=True,
                              forked_from_id=tid)
        lock = self.codex / "thread-writer-locks" / (side + ".lock")
        pid = f"p{101+i}\n"
        self.put("lsof", self.read("lsof").replace(pid, f"{pid}n{lock}\nn{log}\n"))
        self.view(i, view)

    def view(self, i, view, title="Task | dir"):
        panes = self.read("owners")
        panes[f"block:agent{i}"].update(view=view, terminal=title)
        self.put("owners", panes)

    def test_retained_writer_switch_after_paste(self):
        self.attach(0, "main")
        self.launch("switch")
        self.wait(lambda e: e["task0"]["state"] == "draft_possible")
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)

    def test_lead_side_chat_does_not_block_owner(self):
        self.merge_fixture()
        self.attach(0, "side")
        self.launch()
        self.wait(lambda e: e["task1"]["state"] == "verified received"
                  and e["@lead"].get("reason") == "side chat", MERGED)
        self.assertNotIn("block:agent0", self.writes.read_text())

    def blocked_round(self, age=180, remaining=3600):
        self.configure(2)
        owner, lead = self.project["tasks"]
        lead["lead"] = True
        job = self.project["reviews"][KEY]
        del job["feedback"]["task1"]
        job["feedback"]["task0"].update(since=time.time()-age, reason="side chat")
        self.live_revision(job)
        job.update(owners=["task0"], agent=lead["main_agent"], merge=True,
                   lead=lead["id"], window=lead["window"], sid=self.project["sid"],
                   recipients=dict(task0=owner["main_agent"]["thread"]),
                   auto=dict(round=1, limit=6, seen=["a"*40], step="Fix", attempts=0,
                             until=time.time()+remaining, poll=time.time()+60))
        self.put(self.index, dict(p=self.project))
        self.attach(0, "side")
        self.attach(1, "side")

    def test_96_superseded_incident_survives_restart(self):
        self.blocked_round()
        job = self.project["reviews"][KEY]
        del job["auto"]
        job.update(url="https://github.com/example/project/pull/96", blocking="Repeated",
                   head="390a1b5c", reported=True)
        job["feedback"]["task0"]["state"] = "superseded"
        self.put(self.index, dict(p=self.project))
        self.view(1, "main")
        self.launch()
        self.wait(lambda e: e.get("@blocked", {}).get("state") == "verified received")
        self.stop(self.proc)
        data = self.read(self.index)
        jobs = data["p"]["reviews"]
        for n, head in enumerate(["390a1b5c", "390a1b5c", "8259e0e3", "09c1bc94", "09c1bc94", "22d301f5"]):
            key = f"{n:012x}"
            jobs[key] = dict(job, id=key, head=head, url=job["url"].replace("example", "Example"))
        jobs[key]["auto"] = dict(step="Cancelled")
        jobs["later"] = dict(id="later", url=job["url"], state="Passed")
        jobs["later"].update(project="p", feedback=dict(task0=dict(state="checking")))
        self.put(self.index, data)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "receipt unavailable", "later")
        self.stop(self.proc)
        saved = self.read(self.index)["p"]["reviews"]
        self.assertEqual([k for k,j in saved.items() if "@blocked" in j.get("feedback", {})], [KEY])
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_recovery_retires_unsent_timeout_alert(self):
        self.blocked_round(age=5, remaining=90)
        self.launch()
        self.wait(lambda e: e.get("@blocked", {}).get("reason") == "side chat")
        self.stop(self.proc)
        self.view(0, "main")
        self.view(1, "main")
        self.launch()
        self.wait(lambda e: e["@blocked"]["state"] == "superseded"
                  and e["task0"]["state"] == "verified received")
        self.assertNotIn("block:agent1", self.writes.read_text())
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_auto_retained_writers_recovery(self):
        self.blocked_round()
        self.launch()
        self.wait(lambda e: e.get("@blocked", {}).get("reason") == "side chat")
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        # A main footer alone cannot replace title binding.
        self.view(0, "main", "dir")
        self.view(1, "main")
        self.launch("lost")
        self.wait(lambda e: e["@blocked"]["state"] == "verified received")
        self.assertIn("feedback blocked", (self.home/"block:agent1").read_text())
        self.assertNotIn("block:agent0", self.writes.read_text())
        self.view(0, "main")
        draft = self.home/"block:agent0"
        draft.write_text("keep this")
        self.wake()
        self.wait(lambda e: e["task0"].get("reason") == "existing draft")
        self.assertEqual(draft.read_text(), "keep this")
        draft.unlink()
        self.wake()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertIn("signal", draft.read_text())
        self.assertEqual(len(self.writes.read_text().splitlines()), 4)

    def test_side_chat_blocks_only_its_owner(self):
        self.configure(2)
        thread = self.project["tasks"][1]["main_agent"]["thread"]
        side = str(uuid4())
        log = self.add_writer(
            side,
            thread_source="tui_side_chat",
            attached_thread=True,
            forked_from_id=thread,
        )
        lock = self.codex / "thread-writer-locks" / (side + ".lock")
        self.put("lsof", self.read("lsof") + f"\nn{lock}\nn{log}")
        self.launch()
        self.wait(
            lambda e: (
                e["task0"]["state"] == "verified received"
                and e["task1"].get("reason") == "side chat"
            )
        )
        self.assertNotIn("block:agent1", self.writes.read_text())

    def test_missing_receipt_stays_unsendable(self):
        entry = self.project["reviews"][KEY]["feedback"]["task0"]
        entry.update(state="checking", delivery_id="b" * 20)
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "receipt unavailable")
        self.assertFalse(self.calls("do"))

    def test_newer_diagnosis_replaces_only_pending_evidence(self):
        job = self.project["reviews"][KEY]
        job["state"] = "Supervisor tests failed"
        self.project["reviews"]["new"] = dict(id="new", state="Merge blocked", url=job["url"])
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "superseded")
        self.assertFalse(self.writes.exists())

    def test_verification_issue_preserves_pending_finding(self):
        job = self.project["reviews"][KEY]
        self.project["reviews"]["new"] = dict(id="new", state="Tests incomplete or failed", url=job["url"])
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertIn("Fix root cause, test, push", self.writes.read_text())

    def test_superseded_pending(self):
        self.project["reviews"]["new"] = dict(
            id="new", state="Passed", url=self.project["reviews"][KEY]["url"]
        )
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "superseded")
        self.assertFalse(self.calls("do"))

    def test_merge_with_different_repository_case_supersedes_fix(self):
        self.project["reviews"]["merged"] = dict(
            id="merged",
            state="Merged",
            url="https://github.com/Example/Project/pull/45",
        )
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: e["task0"]["state"] != "pending")
        self.assertEqual(entries["task0"]["state"], "superseded")
        self.assertFalse(self.calls("do"))
        self.assertFalse(self.writes.exists())

    def test_owner_change(self):
        self.project["tasks"][0]["main_agent"]["thread"] = str(uuid4())
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: "changed" in e["task0"].get("reason", ""))
        self.assertFalse(self.calls("do"))


def nonblocking(path, flags):
    return os.open(path, flags | os.O_NONBLOCK)


if __name__ == "__main__":
    unittest.main()
