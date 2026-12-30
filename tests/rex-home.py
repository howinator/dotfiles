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

    def test_cancel_add(self):
        with patch.object(home, "choose", return_value=None), patch.object(home.att, "run", return_value=""):
            self.assertIsNone(home.add_repo(False))
            self.assertIsNone(home.add_repo(True))


if __name__ == "__main__":
    unittest.main()
