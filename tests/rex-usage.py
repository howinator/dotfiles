"""Run with python3 -B tests/rex-usage.py. Never touch installed counters."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stdout
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".config/rex"))
import attention
import home
import project_board as board
import rex_usage as usage


class Usage(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        settings = patch.multiple(usage, ROOT=Path(tmp.name) / "private", active=True)
        settings.start()
        self.addCleanup(settings.stop)

    def counts(self):
        return usage.update("report")[-1]

    def report(self):
        output = io.StringIO()
        with redirect_stdout(output):
            usage.report(usage.update("report"))
        return output.getvalue()

    def test_inventory_and_privacy(self):
        for value in ("session:personal", "/private/project", "draft", "p", "leader.copy"):
            usage.hit(value)
        self.assertFalse(usage.ROOT.exists())
        with patch.object(usage.time, "time", return_value=100):
            usage.hit("home.jump")
        with patch.object(usage.time, "time", return_value=604900):
            usage.hit("home.jump")
            lines = {line.split()[0]: line for line in self.report().splitlines()}
        self.assertTrue(usage.controls.keys() <= lines.keys())
        self.assertIn("untracked", lines["leader.copy"])
        self.assertRegex(lines["home.filter"], r"0 +0.00 +never")
        self.assertRegex(lines["home.jump"], r"2 +2.00 +1970-01-08 00:01:40")
        self.assertEqual(self.counts(), {"home.jump": (2, 604900)})
        self.assertEqual(usage.ROOT.stat().st_mode & 0o077, 0)

    def test_disable_resume_clear(self):
        with patch.object(usage.time, "time") as now:
            now.return_value = 100
            usage.hit("home.jump")
            now.return_value = 110
            usage.update("disable")
            now.return_value = 200
            usage.hit("home.jump")
            self.assertEqual(usage.update("disable"), (100, 110, 10, {"home.jump": (1, 100)}))
            usage.update("enable")
            now.return_value = 205
            self.assertEqual(usage.update("report")[2], 15)
            usage.update("disable")
            now.return_value = 210
            self.assertEqual(usage.update("clear"), (210, 210, 0, {}))
            usage.hit("home.jump")
            self.assertEqual(self.counts(), {})
            usage.update("enable")
            usage.hit("dashboard.jump")
            self.assertEqual(self.counts(), {"dashboard.jump": (1, 210)})

    def test_concurrent_writers_and_storage_error(self):
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(usage.hit, ["overview.help"] * 40))
        self.assertEqual(self.counts()["overview.help"][0], 40)
        with patch.object(usage, "ROOT", usage.ROOT / "counts.sqlite" / "oops"):
            usage.hit("overview.help")
        self.assertEqual(self.counts()["overview.help"][0], 40)

    def test_recommendations_require_exposure(self):
        with patch.object(usage.time, "time") as now:
            now.return_value = 100
            for _ in range(10):
                usage.hit("home_prs.open")
            self.assertNotIn("Consider removing", self.report())
            now.return_value += 28 * 86400
            self.assertIn("Consider removing the home_ctrl_prs.open", self.report())
            self.assertIn("Hide the browser hint", self.report())
            usage.hit("home_prs.browse")
            usage.hit("home_ctrl_prs.open")
            self.assertIn("Consider simplifying", self.report())
            self.assertNotIn("Hide the browser hint", self.report())
            self.assertEqual(len(self.counts()), 3)

    def test_picker_cancel_failed_browser_and_success(self):
        pr = dict(title="private title", url="https://github.com/example/private/pull/1",
                  number=1, state="OPEN")
        def choose(args, **kwargs):
            return subprocess.CompletedProcess(args, 0, kwargs["input"])
        with patch.object(subprocess, "run", return_value=Mock(returncode=130)), usage.route("home"):
            attention.pick_pr([pr], False)
        with patch.object(subprocess, "run", side_effect=choose):
            with usage.route("dashboard"), patch.object(attention, "browse_pr", side_effect=OSError):
                with self.assertRaises(OSError):
                    attention.pick_pr([pr], False)
            with usage.route("home_ctrl"), patch.object(attention, "browse_pr", return_value=True):
                attention.pick_pr([pr], False)
        self.assertEqual(set(self.counts()), {"home_prs.open", "dashboard_prs.open",
                                              "home_ctrl_prs.open", "home_ctrl_prs.browse"})
        self.assertNotIn(b"private", (usage.ROOT / "counts.sqlite").read_bytes())

    def test_search_text_and_failed_jump(self):
        ui = home.Home.__new__(home.Home)
        ui.panel, ui.picker, ui.selected, ui.ids = 1, True, [None, "id"], [[], ["id"]]
        ui.filter_tasks = Mock()
        ui.tasks = [dict(session_id="session:private", block="block:private")]
        for character in "pfrd/ private":
            self.assertIsNone(ui.session_key(character))
        ui.selected[1] = "id"
        with patch.object(attention, "jump", side_effect=OSError):
            with self.assertRaises(OSError):
                ui.action("\n")
        self.assertFalse(usage.ROOT.exists())
        with patch.object(attention, "jump"):
            ui.action("\n")
        self.assertEqual(set(self.counts()), {"dashboard.jump"})

    def test_manual_refresh_requires_success_and_resets(self):
        ui = home.Home.__new__(home.Home)
        for status, manual in [(1, True), (0, False), (0, True), (0, False)]:
            ui.loading_prs = Mock(returncode=status)
            if manual:
                ui.refresh_event = "home.refresh"
            ui.finish_refresh()
        self.assertEqual(self.counts()["home.refresh"][0], 1)

    def test_help_and_overview_routes(self):
        ui = board.Board.__new__(board.Board)
        project = dict(id="project", sid="private")
        with patch.object(board.cli, "editor"):
            with usage.route("help"):
                ui.perform(project, None, "e")
            with usage.route("overview"):
                ui.perform(project, None, "e")
        self.assertEqual(set(self.counts()), {"help.brief", "overview.brief"})

    def test_overview_receipts(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.paint, ui.draw_prs = Mock(), Mock()
        ui.screen.get_wch.side_effect = ["\t", "M", "P", "v", "q", "q"]
        pr = dict(state="OPEN", url="https://github.com/example/private/pull/1")
        with patch.object(board.db, "ROOT", usage.ROOT.parent), \
                patch.object(board.db, "read", return_value={"project": dict(sid="private", tasks=[])}), \
                patch.object(board, "rows", return_value=[]), \
                patch.object(attention, "project_snapshot", return_value={"prs": [pr]}), \
                patch.object(board.project_lead, "request_review", side_effect=[("Cancelled", False), ("ok", True)]):
            ui.board("project", None)
        self.assertEqual(set(self.counts()), {"preview.open", "preview.full", "prs.review",
                                              "prs.close", "overview.quit"})


if __name__ == "__main__":
    unittest.main()
