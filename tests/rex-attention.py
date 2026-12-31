"""Run with python3 -B tests/rex-attention.py. No Rex or GitHub access needed."""
import json
import os
import pty
import select
import termios
from concurrent.futures import ThreadPoolExecutor
from threading import Event
import subprocess
import sys
import time
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import attention


def pane(state, selected=True):
    return dict(id=state, state=state, selected=selected, updated_at="2026-12-29T00:00:00Z")


CASES = json.loads(Path(__file__).with_name("rex-pr-status.json").read_text())


class Dashboard(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        mock = patch.object(Path, "home", return_value=Path(home.name))
        mock.start()
        self.addCleanup(mock.stop)

    def test_status_contract(self):
        for case in CASES:
            with self.subTest(case=case["name"]):
                prs, stale = case["prs"], case["stale"]
                self.assertEqual([attention.pr_status(p, stale) for p in prs], case["statuses"])
                self.assertEqual([attention.pr_icon(p, stale) for p in prs], case["icons"])
                self.assertEqual(attention.aggregate_status(prs, stale), case["aggregate"])
                known = {p["url"]: p for p in prs}
                plan = dict(sid="task:test", key=False if stale else None, tracked=set(known),
                            previous=[], snapshot={"stale": False})
                attention.save_snapshot(plan, {}, known)
                snap = attention.read_snapshot(plan["sid"])
                self.assertEqual(snap["status"], case["aggregate"])
                self.assertEqual([p["status"] for p in snap["prs"]], case["statuses"])

    def test_empty_pr_prompt_closes_without_echo(self):
        for key in (b"\x1b", b"\r"):
            with self.subTest(key=key):
                master, slave = pty.openpty()
                self.addCleanup(os.close, master)
                self.addCleanup(os.close, slave)
                original = termios.tcgetattr(slave)
                code = 'import attention; attention.dismiss_pr_message("No open PRs here.")'
                with subprocess.Popen([sys.executable, "-B", "-c", code], cwd=attention.HERE.parent,
                                      stdin=slave, stdout=slave, stderr=slave) as proc:
                    try:
                        self.assertTrue(select.select([master], [], [], 3)[0])
                        self.assertIn(b"Esc or Enter", os.read(master, 1024))
                        os.write(master, key)
                        self.assertEqual(proc.wait(timeout=2), 0)
                        self.assertFalse(select.select([master], [], [], 0)[0])
                        self.assertEqual(termios.tcgetattr(slave), original)
                    finally:
                        if proc.poll() is None:
                            proc.kill()

    @patch.object(attention, "BLOCK", "block:1")
    @patch.object(attention.projects, "read", return_value={})
    @patch.object(attention, "browse_pr")
    def test_tab_prs(self, browse, projects):
        identity = dict(session_id="session:s", window_id="window:a", block_id="block:1")
        urls = [f"https://github.com/example/repo/pull/{i}" for i in range(4)]
        def lookup(keys, *_):
            return {key: [dict(url=urls[i], number=i, createdAt=str(i), isDraft=i == 1,
                               state="MERGED" if i == 2 else "OPEN")] for key in keys for i in [key[1]]}
        with patch.object(attention, "run", side_effect=lambda *a, **kw: json.dumps(identity)
                          if a[0] == "rex" else "main"), patch.object(attention, "lookup", lookup):
            attention.track(urls[:3])
            identity["window_id"] = "window:b"
            attention.track(urls[3:])
            identity["window_id"] = "window:a"
            attention.tab_prs(True)
            browse.assert_called_once_with(urls[1])
            with patch.object(attention, "pick_pr") as picker:
                attention.tab_prs(False)
                self.assertEqual([pr["number"] for pr in picker.call_args.args[0]], [1, 0])
            with patch.object(attention, "pick_pr", return_value=urls[0]) as pick, \
                    patch.object(attention, "show_report") as show:
                attention.tab_prs(False, report=True)
                self.assertTrue(pick.call_args.kwargs["report"])
                show.assert_called_once_with(urls[0])
            projects.return_value = {"p": dict(sid="session:s", tasks=[
                dict(window="window:a", id="demo", root="/project")])}
            with self.assertRaisesRegex(ValueError, "No open PRs"):
                attention.tab_prs(True)
            attention.track(urls[3:])
            attention.tab_prs(True)
            browse.assert_called_with(urls[3])
            with patch.object(attention, "show_report") as show:
                attention.tab_prs(False, report=True)
                show.assert_called_once_with(urls[3])

    def test_overview_shortcuts_keep_previous_branches(self):
        task = dict(id="t", name="task", root="/example")
        project = dict(sid="session:s", overview="window:board", tasks=[task], name="demo")
        identity = dict(session_id="session:s", window_id="window:board")
        old = dict(url="https://github.com/example/repo/pull/1", number=1, state="OPEN", createdAt="2025")
        new = dict(url="https://github.com/example/repo/pull/2", number=2, state="OPEN", createdAt="2026")
        (attention.session_dir("task:t") / "snapshot.json").write_text(json.dumps([old]))
        def run(*args, **kwargs):
            if args[0] == "rex":
                return json.dumps(identity)
            return "second" if args[1] == "branch" else "https://github.com/example/repo.git"
        def lookup(keys, *_):
            return {key: [old if key[1] == 1 else new] for key in keys}
        with patch.object(attention.projects, "read", return_value={"p": project}), \
                patch.object(attention, "run", run), patch.object(attention, "lookup", lookup), \
                patch.object(attention, "browse_pr") as browse, patch.object(attention, "pick_pr") as pick:
            attention.tab_prs(True)
            browse.assert_called_once_with(new["url"])
            attention.tab_prs(False)
            self.assertEqual([pr["number"] for pr in pick.call_args.args[0]], [2, 1])

    def test_focus_waiting_agent(self):
        panes = [pane("working", False), pane("error", False), pane("blocked"), pane("idle", False)]
        state, _, target = attention.agent(panes)
        self.assertEqual(state, "blocked")
        self.assertEqual(target["id"], "blocked")
        self.assertEqual(attention.agent([pane("shell")])[0], "shell")
        self.assertEqual(attention.agent([])[0], "unknown")

    @patch.object(attention, "BLOCK", "")
    def test_order(self):
        states = ["idle", "working", "done", "error", "blocked"]
        with patch.object(attention, "run", side_effect=[json.dumps([pane(s)]) for s in states]):
            rows = [attention.describe({"session_id": "session:" + s, "label": s}) for s in states]
        self.assertEqual([r[2].split("\t")[0].split(":")[1] for r in sorted(rows)], states[::-1])

    @patch.object(attention, "BLOCK", "block:1")
    def test_new_pr_after_merged_history(self):
        sid = "session:demo"
        folder = attention.session_dir(sid)
        old = dict(url="https://github.com/example/demo/pull/2", number=2,
                   state="MERGED", createdAt="2026-01-01")
        new = dict(url="https://github.com/example/demo/pull/4", number=4,
                   state="MERGED", createdAt="2026-01-02")
        snapshot = folder / "snapshot.json"
        snapshot.write_text(json.dumps([old]))
        (folder / "old.url").write_text(old["url"])
        self.assertFalse(attention.needs_refresh(sid))
        (folder / "new.url").write_text(new["url"])
        self.assertTrue(attention.needs_refresh(sid))
        key = ("example/demo", 4)
        with patch.object(attention, "github_batch", return_value={key: [new]}) as batch, patch.object(attention, "run") as run:
            self.assertEqual(attention.session_prs(sid, None, None), "2 Merged  latest #4")
            self.assertEqual(json.loads(snapshot.read_text())["prs"], [dict(new, status="merged"), dict(old, status="merged")])
            self.assertFalse(attention.needs_refresh(sid))
            attention.session_prs(sid, None, None)
            self.assertEqual(batch.call_count, 1)
            self.assertEqual(batch.call_args.args[0], [key])
            run.assert_called_once()
            self.assertEqual(run.call_args.args[-1], "badges=" + sid)

    @patch.object(attention, "BLOCK", "block:1")
    def test_pending_task_during_refresh(self):
        sid = "task:demo"
        folder = attention.session_dir(sid)
        marker = folder / "pending"
        old, new = [dict(url=f"https://github.com/{repo}/demo/pull/2", number=2,
                         state="MERGED", createdAt="2026-01-01") for repo in ("first", "second")]
        (folder / "snapshot.json").write_text(json.dumps(dict(prs=[old], stale=False)))
        identity = json.dumps(dict(session_id="session:demo", block_id="block:1"))
        with patch.object(attention.projects, "scope", return_value=sid), patch.object(
                attention, "run", return_value=identity) as run:
            attention.track([old["url"].replace("first", "First")])
            self.assertFalse(marker.exists())
            # A refresh that started before the hook cannot clear its marker.
            plan = dict(sid=sid, key=None)
            earlier = attention.load_history(plan)
            attention.track([new["url"]])
            self.assertEqual(run.call_args.args[-1], "badges=session:demo")
            self.assertTrue(marker.exists())
            known = {pr["url"]: pr for pr in (old, new)}
            attention.save_snapshot(earlier, {}, known)
            self.assertTrue(marker.exists())
            attention.save_snapshot(attention.load_history(plan), {}, known)
            self.assertFalse(marker.exists())
            self.assertFalse(attention.needs_refresh(sid))

    @patch.object(attention, "BLOCK", "")
    def test_timeout_preserves_branch_alert_and_retries(self):
        sid = "session:demo"
        pr = dict(url="https://github.com/example/demo/pull/1", number=1, state="OPEN", attention=True)
        path = attention.session_dir(sid) / "snapshot.json"
        path.write_text(json.dumps(dict(prs=[pr], stale=False, refreshed_at=42)))
        with patch.object(attention, "run", side_effect=subprocess.TimeoutExpired("rex", 6)):
            attention.describe(dict(session_id=sid, label="demo"))
        snap = attention.read_snapshot(sid)
        self.assertEqual(snap["prs"], [dict(pr, status="unknown")])
        self.assertTrue(snap["stale"])
        self.assertEqual(snap["refreshed_at"], 42)
        self.assertTrue(attention.needs_refresh(sid))
        attention.session_prs(sid, ".", "main")
        self.assertEqual(attention.read_snapshot(sid)["prs"], [])
        self.assertFalse(attention.needs_refresh(sid))

    @patch.object(attention, "BLOCK", "")
    def test_queued_failure_cannot_erase_concurrent_success(self):
        sid = "session:shared"
        branch = ("example/demo", "topic")
        pr = dict(url="https://github.com/example/demo/pull/7", number=7, state="MERGED")
        started, release = Event(), Event()
        def fetch(keys, cache):
            started.set()
            self.assertTrue(release.wait(3))
            return {branch: [pr]}
        with patch.object(attention, "github_batch", side_effect=fetch), ThreadPoolExecutor(2) as pool:
            first = pool.submit(attention.refresh_plans, [dict(key=branch, sid=sid)])
            self.assertTrue(started.wait(3))
            second = pool.submit(attention.refresh_plans, [dict(key=False, sid=sid)])
            release.set()
            first.result()
            second.result()
        snap = attention.read_snapshot(sid)
        self.assertEqual(snap["prs"], [dict(pr, status="unknown")])
        self.assertTrue(snap["stale"])
        self.assertTrue(attention.needs_refresh(sid))

    @patch.object(attention.time, "sleep")
    def test_recheck_calculating_prs_before_publishing_snapshots(self, sleep):
        keys = [("example/demo", i) for i in range(1, 7)]
        plans = []
        ready = {}
        for repo, number in keys:
            url = f"https://github.com/{repo}/pull/{number}"
            sid = f"task:{number}"
            plans.append(dict(key=None, sid=sid))
            (attention.session_dir(sid) / "item.url").write_text(url)
            ready[repo, number] = [dict(url=url, number=number, state="OPEN", isDraft=False,
                                        checksState="PASSED", reviewPending=False,
                                        mergeable="MERGEABLE", mergeStateStatus="CLEAN")]

        def statuses():
            return [attention.read_snapshot(p["sid"])["status"] for p in plans]

        calculating = {k: [dict(v[0], mergeable="UNKNOWN", mergeStateStatus="UNKNOWN")]
                       for k, v in ready.items()}
        calculating[keys[3]][0]["checksState"] = "PENDING"
        calculating[keys[4]][0]["incomplete"] = True
        calculating[keys[5]][0]["reviewPending"] = True

        def fetch(batch, pause):
            if len(batch) == len(keys):
                return calculating
            self.assertEqual(batch, keys[:3])
            self.assertEqual(statuses(), ["ready"] * len(keys))
            return {keys[0]: ready[keys[0]], keys[1]: calculating[keys[1]],
                    keys[2]: [dict(ready[keys[2]][0], mergeable="CONFLICTING", mergeStateStatus="DIRTY")]}

        with patch.object(attention, "github_batch", return_value=ready):
            attention.refresh_plans(plans)
        with patch.object(attention, "github_batch", side_effect=fetch) as gh:
            with patch.object(sys, "argv", ["--refresh"]):
                attention.refresh_plans(plans)
            attention.refresh_plans(plans)
            self.assertEqual(statuses(), ["ready", "blocked", "blocked", "blocked", "unknown", "blocked"])
            self.assertEqual(gh.call_count, 2)
            sleep.assert_called_once()

    @patch.object(attention.time, "sleep")
    def test_failed_mergeability_retry_marks_snapshot_stale(self, sleep):
        sid = "task:retry"
        key = ("example/demo", 1)
        pr = dict(url="https://github.com/example/demo/pull/1", number=1, state="OPEN",
                  isDraft=False, checksState="PASSED", reviewPending=False,
                  mergeable="UNKNOWN", mergeStateStatus="UNKNOWN")
        (attention.session_dir(sid) / "item.url").write_text(pr["url"])
        with patch.object(attention, "github_batch", side_effect=[{key: [pr]}, OSError]):
            attention.refresh_plans([dict(key=None, sid=sid)])
        snapshot = attention.read_snapshot(sid)
        self.assertTrue(snapshot["stale"])
        self.assertEqual(snapshot["status"], "unknown")
        sleep.assert_called_once()

    def test_detail_cache_tracks_requested_fields(self):
        key = ("example/demo", 7)
        with patch.object(attention, "github_batch", side_effect=[
                {key: [{"state": "OPEN"}]}, {key: [{"state": "OPEN", "mergeable": "MERGEABLE"}]}]):
            with patch.object(attention, "PR_FIELDS", "state"):
                attention.lookup([key], Path.home(), False)
            result = attention.lookup([key], Path.home(), False)
            self.assertEqual(result[key][0].get("mergeable"), "MERGEABLE")

    def test_pr_history_and_cache(self):
        with patch.object(attention, "run", return_value="git@github.com:Example/demo.git"):
            self.assertEqual(attention.branch_key(".", "topic"), ("example/demo", "topic"))
            self.assertIsNone(attention.branch_key(".", "main"))
        keys = [("example/demo", "topic" + str(i)) for i in range(9)]
        with patch.object(attention, "github_batch", side_effect=lambda chunk, _: {k: [] for k in chunk}) as batch:
            for _ in range(2):
                self.assertEqual(attention.lookup(keys + keys, Path.home(), False), dict.fromkeys(keys, []))
            self.assertEqual([len(c.args[0]) for c in batch.call_args_list], [8, 1])

    @patch.object(attention, "BLOCK", "")
    def test_two_sessions_share_branch_and_detail_queries(self):
        url = "https://github.com/example/demo/pull/7"
        branch = ("example/demo", "topic")
        pr = dict(url=url, number=7, state="OPEN", createdAt="2026-01-02")
        closed = dict(url=url[:-1]+"6", number=6, state="MERGED", createdAt="2026-01-01")
        plans = [dict(key=branch, sid="session:"+sid) for sid in ("a", "b")]
        for p in plans:
            (attention.session_dir(p["sid"]) / "item.url").write_text(url)
        def result(item):
            return subprocess.CompletedProcess([], 0, json.dumps({"data": {"r0": {"result": item}}}), "")
        details = dict(pr, reviewDecision="APPROVED", mergeStateStatus="CLEAN", mergeable="MERGEABLE",
                       isDraft=False, latestReviews={"nodes": []}, reviewRequests={"totalCount": 0}, commits={"nodes": [{"commit": {
            "statusCheckRollup": {"contexts": {"nodes": [{"conclusion": "SUCCESS"}]}}}}]})
        with patch.object(subprocess, "run", side_effect=[result({"nodes":[closed, pr]}), result(details)]) as gh:
            first = attention.refresh_plans(plans)
            self.assertEqual(first, ["1 Open  1 Merged  #7 CI passed 1/1  Approved"] * 2)
            self.assertEqual(attention.refresh_plans(plans), first)
            self.assertTrue(attention.read_snapshot("session:a")["prs"][0]["readyToMerge"])
            self.assertEqual(gh.call_count, 2)
            self.assertNotIn("statusCheckRollup", gh.call_args_list[0].kwargs["input"])
            self.assertIn("pullRequest(number:7)", gh.call_args_list[1].kwargs["input"])
            self.assertNotIn("pullRequest(number:6)", gh.call_args_list[1].kwargs["input"])

    def test_merge_readiness(self):
        clean = dict(state="OPEN", isDraft=False, mergeStateStatus="CLEAN", mergeable="MERGEABLE",
                     latestReviews=[], reviewRequests=0, statusCheckRollup=[])
        self.assertTrue(attention.summarize_pr(clean.copy())["readyToMerge"])
        self.assertIn("mergeStateStatus", attention.query_for([("example/demo", 1)]))
        for change in (dict(isDraft=True), dict(mergeStateStatus="BLOCKED"),
                       dict(mergeStateStatus="BEHIND"), dict(mergeable="CONFLICTING"),
                       dict(mergeable="UNKNOWN"), dict(reviewDecision="REVIEW_REQUIRED"),
                       dict(reviewDecision="CHANGES_REQUESTED"), dict(reviewRequests=1),
                       dict(statusCheckRollup=None), dict(statusCheckRollup=[{"status":"IN_PROGRESS"}]),
                       dict(statusCheckRollup=[{"conclusion":"FAILURE"}])):
            with self.subTest(change=change):
                self.assertFalse(attention.summarize_pr(clean | change)["readyToMerge"])

    def test_partial_error_does_not_retry_or_drop_other_results(self):
        keys = [("example/api", "main-a"), ("example/web", "main-b")]
        response = {"data": {"r0": None, "r1": {"result": {"nodes": []}}},
                    "errors": [{"path":["r0"], "type":"NOT_FOUND"}]}
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 1, json.dumps(response), "Not found")) as gh:
            for _ in range(2):
                self.assertEqual(attention.lookup(keys, Path.home(), False), {keys[1]: []})
            gh.assert_called_once()

    def test_low_quota_stops_remaining_batches_even_on_manual_refresh(self):
        keys = [("example/demo", str(i)) for i in range(10)]
        response = {"data": {"rateLimit": {"remaining": 3, "resetAt":"2099-01-01T00:00:00Z"}}}
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 0, json.dumps(response), "")) as gh:
            attention.lookup(keys, Path.home(), False)
            attention.lookup(keys, Path.home(), True)
            gh.assert_called_once()
            self.assertGreater(float((Path.home() / "retry-after").read_text()), time.time())

    @patch.object(attention, "BLOCK", "block:1")
    @patch.object(attention, "run", return_value="")
    def test_session_history(self, _run):
        sid = "session:demo"
        identity = json.dumps({"session_id": sid, "block_id": "block:1"})
        urls = [f"https://github.com/example/{repo}/pull/3" for repo in ["api", "web"]]
        with patch.object(attention, "run", return_value=identity):
            for url in urls + urls:
                attention.post_tool({"tool_input": {"command": "gh pr create --fill"},
                                     "tool_response": {"output": url + "\n"}})
            attention.post_tool({"tool_input": {"command": "gh pr view"},
                                 "tool_response": urls[0] + "1"})
        self.assertEqual(len(list(attention.session_dir(sid).glob("*.url"))), 2)
        prs = [dict(url=url, number=3, title="Demo", state=state)
               for url, state in zip(urls, ["OPEN", "MERGED"])]
        def fetch(keys, _):
            return {key: [pr for pr in prs if key[0] in pr["url"]] for key in keys}
        with patch.object(attention, "github_batch", side_effect=fetch):
            self.assertEqual(attention.session_prs(sid, None, None), "1 Open  1 Merged")
            self.assertEqual(attention.session_prs("session:other", None, None), "—")
        with patch.object(attention, "github_batch", side_effect=OSError), patch.object(sys, "argv", ["--refresh"]):
            self.assertEqual(attention.session_prs(sid, None, None), "Stale · 1 Open  1 Merged")


if __name__ == "__main__":
    if "--lua-fixtures" in sys.argv:
        for case in CASES:
            status = attention.aggregate_status(case["prs"], case["stale"])
            expected = attention.ICONS.get(case["aggregate"], "")
            print(status, expected + " " if expected else "")
    else:
        unittest.main()
