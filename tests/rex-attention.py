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
            rows = [attention.describe({"session_id": s, "label": s}) for s in states]
        self.assertEqual([r[2].split("\t")[0] for r in sorted(rows)], states[::-1])

    def test_pr_history_and_cache(self):
        remote = "git@github.com:example/demo.git"
        prs = [{"number": 3, "state": "OPEN", "isDraft": True},
               {"number": 2, "state": "OPEN", "isDraft": False},
               {"number": 1, "state": "MERGED", "isDraft": False}]
        with tempfile.TemporaryDirectory() as home, patch.object(Path, "home", return_value=Path(home)):
            with patch.object(attention, "run", side_effect=[remote, json.dumps(prs), remote]):
                for _ in range(2):
                    self.assertEqual(attention.pull_requests(home, "feature"),
                                     "#3 Draft  #2 Open  #1 Merged")
                self.assertEqual(attention.pull_requests(home, "main"), "—")


if __name__ == "__main__":
    unittest.main()
