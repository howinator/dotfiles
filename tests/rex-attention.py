"""Run with python3 -B tests/rex-attention.py. No Rex or GitHub access needed."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import attention


def pane(state, app="codex"):
    return {"id": state, "records": [{"app": app, "state": state,
                                     "updated_at": "2026-12-29T00:00:00Z"}]}


class Dashboard(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        mock = patch.object(Path, "home", return_value=Path(home.name))
        mock.start()
        self.addCleanup(mock.stop)

    def test_focus_waiting_agent(self):
        panes = [pane("working"), pane("error"), pane("blocked"), pane("idle")]
        state, _, target = attention.agent(panes)
        self.assertEqual(state, "blocked")
        self.assertEqual(target["id"], "blocked")
        self.assertEqual(attention.agent([pane("blocked", "cargo")])[0], "shell")
        self.assertEqual(attention.agent([])[0], "unknown")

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
        with patch.object(attention, "cached", return_value=new) as cached, patch.object(attention, "run") as run:
            self.assertEqual(attention.session_prs(sid, None, None), "2 Merged  latest #4")
            self.assertEqual(json.loads(snapshot.read_text()), [new, old])
            self.assertFalse(attention.needs_refresh(sid))
            attention.session_prs(sid, None, None)
            cached.assert_called_once_with(new["url"], "view", new["url"])
            run.assert_called_once()
            self.assertEqual(run.call_args.args[-1], "badges=" + sid)

    def test_pr_history_and_cache(self):
        remote = "git@github.com:example/demo.git"
        prs = [{"number": 3, "state": "OPEN", "isDraft": True},
               {"number": 2, "state": "OPEN", "isDraft": False},
               {"number": 1, "state": "MERGED", "isDraft": False}]
        with patch.object(attention, "run", side_effect=[remote, json.dumps(prs), remote]):
            for _ in range(2):
                unknown = dict(ci="CI ?", review="Review ?", attention=False)
                self.assertEqual(attention.pull_requests(Path.home(), "feature"),
                                 [dict(prs[0], **unknown), dict(prs[1], **unknown), prs[2]])
            self.assertEqual(attention.pull_requests(Path.home(), "main"), [])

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
        with patch.object(attention, "cached", side_effect=lambda url, *_: next(
                p for p in prs if p["url"] == url)):
            with patch.object(attention, "pull_requests", return_value=prs[:1]):
                self.assertEqual(attention.session_prs(sid, ".", "feature"), "1 Open  1 Merged")
            self.assertEqual(attention.session_prs(sid, None, None), "1 Open  1 Merged")
            self.assertEqual(attention.session_prs("session:other", None, None), "—")
        with patch.object(attention, "cached", side_effect=OSError):
            self.assertEqual(attention.session_prs(sid, None, None), "2 ?")


if __name__ == "__main__":
    unittest.main()
