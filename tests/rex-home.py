"""Run with python3 -B tests/rex-home.py. No network or live Rex session required."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import home


class Launcher(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.repo = self.base / "sample repo"
        self.repo.mkdir()
        home.primary.cache_clear()

    def compose(self, keys):
        ui = home.Home.__new__(home.Home)
        ui.screen = Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.screen.get_wch.side_effect = keys
        ui.put = Mock()
        pool = Mock()
        pool.submit.return_value.result.return_value = (None, ["Agent output"])
        task = dict(session_id="s", label="demo", block="b", panes=[
            dict(id=b, records=[dict(app="codex", owner={"pid":i})])
            for i, b in enumerate(["a", "b"], 1)])
        with patch.object(home.review, "deliver") as deliver:
            ui.compose(task, pool)
        ui.put.assert_any_call(2, 2, "Agent output", 76)
        return deliver

    def test_follow_up(self):
        self.compose(list("hi\ny")).assert_called_once_with("s", "b", 2, "hi")
        self.compose(list("hi\t\x1b\n\x1b\x1b")).assert_not_called()
        self.compose(list("hi\x0e\t\n!\ny")).assert_called_once_with(
            "s", "a", 1, home.review.PROMPTS["Fix failing CI"] + " hi!")

    def test_discover_linked_worktree_once(self):
        def git(*args):
            subprocess.run(["git", "-C", self.repo, "-c", "user.name=Test",
                            "-c", "user.email=test@example.org", "-c", "commit.gpgSign=false",
                            "-c", "core.hooksPath=/dev/null", *args], check=True, capture_output=True)
        git("init")
        git("commit", "-m", "test", "--allow-empty")
        linked = self.base / "linked"
        git("worktree", "add", "--detach", str(linked))
        (linked / "subdir").mkdir()
        paths = f"{linked}/subdir\n{linked}\n{self.repo}\n{self.base}"
        run = home.att.run
        with patch.object(home.att, "run", side_effect=lambda *a: paths if a[0] == "zoxide" else run(*a)):
            self.assertEqual(home.discover(), [str(self.repo)])

    def test_sync_main(self):
        def git(repo, *args):
            return subprocess.check_output(["git", "-C", repo, "-c", "user.name=Test",
                "-c", "user.email=test@example.org", "-c", "commit.gpgSign=false",
                "-c", "core.hooksPath=/dev/null", *args], text=True).strip()
        origin = self.base / "origin"
        origin.mkdir()
        git(origin, "init", "-b", "main")
        git(origin, "commit", "--allow-empty", "-m", "initial")
        git(self.base, "clone", str(origin), str(self.repo))
        before = git(self.repo, "rev-parse", "HEAD")
        git(origin, "commit", "--allow-empty", "-m", "next")
        target = git(origin, "rev-parse", "HEAD")
        ui = home.Home.__new__(home.Home)
        ui.panel, ui.selected = 0, [str(self.repo), None]
        ui.action("f")
        self.assertEqual(git(self.repo, "rev-parse", "origin/main"), target)
        self.assertEqual(git(self.repo, "rev-parse", "HEAD"), before)
        git(self.repo, "switch", "-c", "topic")
        ui.action("p")
        self.assertEqual(git(self.repo, "rev-parse", "HEAD"), before)
        git(self.repo, "switch", "main")
        draft = self.repo / "draft"
        draft.write_text("local")
        ui.action("p")
        self.assertEqual(git(self.repo, "rev-parse", "HEAD"), before)
        draft.unlink()
        ui.action("p")
        self.assertEqual(git(self.repo, "rev-parse", "HEAD"), target)
        git(self.repo, "commit", "--allow-empty", "-m", "local")
        git(origin, "commit", "--allow-empty", "-m", "remote")
        ui.action("p")
        self.assertIn("diverged", ui.notice)
        self.assertEqual(git(self.repo, "log", "-1", "--format=%s"), "local")

    def test_launcher_arguments(self):
        (self.repo / ".git").mkdir()
        with patch.object(home.att, "run", return_value="session:demo") as run, patch.object(home.att, "jump") as jump:
            home.launch(str(self.repo))
            run.assert_called_once_with("rex", "new", "-c", str(self.repo), "--shell=none",
                                        "--", "/bin/zsh", "-lic", "_rexwt_start")
            jump.assert_called_once_with("session:demo")

    def test_layout_and_selection(self):
        ui = home.Home.__new__(home.Home)
        ui.screen = Mock()
        ui.prefs = {"pins": [str(self.repo)], "recent": [str(self.base)]}
        ui.discovered = [str(self.repo)]
        ui.tasks = [dict(session_id="session:1", label="repo/task", repo=str(self.repo),
                         state="done", pr="#1 Open", stamp=0)]
        ui.selected = [str(self.base), None]
        ui.notice, ui.loading_prs = "", False
        ui.update()
        self.assertEqual(ui.repos, [str(self.repo), str(self.base)])
        self.assertEqual(ui.selected[0], str(self.base))
        for height, width in [(9, 38), (18, 82), (18, 83), (60, 200)]:
            ui.screen.getmaxyx.return_value = (height, width)
            for ui.panel in [0, 1]:
                ui.screen.reset_mock()
                with patch.object(home.curses, "color_pair", return_value=0):
                    ui.draw()
                output = " ".join(call.args[2] for call in ui.screen.addstr.call_args_list)
                self.assertEqual("Repositories" in output, not ui.panel or width >= 83)
                self.assertEqual("Sessions" in output, bool(ui.panel) or width >= 83)

    def test_workspace_drawer(self):
        ui = home.Home.__new__(home.Home)
        ui.screen, ui.put = Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 40)
        tasks = [dict(session_id=sid, group=group, label=label, alert=False, state="idle", pr="")
                 for sid, group, label in [("a", "", "2 · active"), ("b", "Docs", "3 · first"),
                                           ("c", "Docs", "4 · second")]]
        with patch.object(home.att, "run", return_value='{"session_id":"c"}'), \
                patch.object(home, "sessions", return_value=tasks), patch.object(home.att, "jump") as jump:
            ui.screen.get_wch.side_effect = ["1"]
            ui.workspaces()
            jump.assert_called_once_with("b")
            jump.reset_mock()
            ui.screen.get_wch.side_effect = ["\t", "1"]
            ui.workspaces()
            jump.assert_called_once_with("a")
            jump.reset_mock()
            ui.screen.get_wch.side_effect = ["\t", "\x1b"]
            ui.workspaces()
            jump.assert_not_called()

    def test_group_order_and_search(self):
        ui = home.Home.__new__(home.Home)
        ui.picker, ui.selected = True, [None, None]
        ui.all_tasks = [dict(session_id=str(i), label=str(i), state="idle", repo=None, pr="", group=group)
                        for i, group in enumerate(["Backburner", "Docs", "", "Docs"])]
        ui.filter_tasks()
        self.assertEqual(ui.ids[1], ["2", "1", "3", "0"])
        self.assertEqual([name for i, name in ui.sections(1) if i is None],
                         ["Other sessions", "Group · Docs", "Group · Backburner"])
        ui.grouped = False
        ui.filter_tasks()
        self.assertEqual(ui.ids[1], ["0", "1", "2", "3"])
        ui.query = "docs"
        ui.filter_tasks()
        self.assertEqual(ui.ids[1], ["1", "3"])

    def test_assign_and_restore_group(self):
        task = dict(session_id="session:abc", label="demo", group="")
        with patch.object(home.att, "session_dir", return_value=self.base), \
                patch.object(home, "choose", side_effect=["Docs", "Writing", "Ungrouped"]) as choose, \
                patch.object(home.att, "run", side_effect=["ok", OSError(), "ok"]):
            home.assign_group(task, [task])
            self.assertEqual(choose.call_args.args[0], ["Ungrouped", "Backburner"])
            self.assertEqual(task["group"], "Docs")
            with self.assertRaises(ValueError):
                home.assign_group(task, [task])
            self.assertIn("Docs", choose.call_args.args[0])
            self.assertEqual((self.base / "group").read_text(), "Docs")
            home.assign_group(task, [task])
            self.assertEqual(task["group"], "")
        with self.assertRaises(ValueError):
            home.assign_group(dict(task, label="1 · 🚀"), [])

    def test_attention_layout_and_search(self):
        ui = home.Home.__new__(home.Home)
        ui.screen = Mock()
        ui.panel, ui.picker, ui.preview = 1, True, True
        ui.notice, ui.loading_prs = "", False
        ui.selected = [None, None]
        ui.all_tasks = [dict(session_id="session:1", label="demo/task", state="done",
                             repo=None, pr="#23 Open", compact_pr="#23", stamp=0, block="block:1")]
        ui.preview_key, ui.preview_lines = ("session:1", "block:1"), ["last line"]
        ui.filter_tasks()
        with patch.object(home.curses, "color_pair", return_value=0):
            for h, w in [(9, 38), (25, 80), (40, 160)]:
                ui.screen.reset_mock()
                ui.screen.getmaxyx.return_value = h, w
                ui.draw()
                output = " ".join(call.args[2] for call in ui.screen.addstr.call_args_list)
                self.assertIn("NEW RESULTS", output)
                self.assertIn("#23", output)
                self.assertEqual("last line" in output, h >= 17)
                self.assertNotIn("Repositories", output)
        ui.edit_query("z")
        self.assertIsNone(ui.target())
        ui.edit_query("\x15")
        for key in "#23":
            ui.edit_query(key)
        self.assertEqual(ui.target(), ui.preview_key)
        ui.edit_query("\x7f")
        self.assertEqual(ui.query, "#2")

    def test_picker_paints_before_pr_refresh(self):
        ui = home.Home.__new__(home.Home)
        ui.picker, ui.panel, ui.preview = True, 1, True
        ui.screen, ui.pending, ui.loading_prs = Mock(), None, None
        ui.selected, ui.tasks, ui.refresh = [None, None], [], 0
        ui.notice = ""
        ui.screen.get_wch.side_effect = [home.curses.error(), "\x1b"]
        pool = Mock()
        pool.submit.return_value.result.return_value = []
        with patch.object(ui, "draw"), patch.object(ui, "refresh_prs") as refresh:
            refresh.side_effect = lambda: ui.screen.refresh.assert_called_once()
            ui.run(pool)
        pool.submit.assert_called_once_with(home.sessions, True)
        refresh.assert_called_once()
        self.assertLess(ui.screen.timeout.call_args_list[0].args[0], 50)

    def test_cancel_add(self):
        with patch.object(home, "choose", return_value=None), patch.object(home.att, "run", return_value=""):
            self.assertIsNone(home.add_repo(False))
            self.assertIsNone(home.add_repo(True))


if __name__ == "__main__":
    unittest.main()
