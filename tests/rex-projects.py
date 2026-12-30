"""Run with python3 -B tests/rex-projects.py. Uses temporary local Git repositories."""
import json
import os
import pty
import termios
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".config/rex"))
import attention as att
import home
import project_cli as cli
import projects as db
import project_board as board


class Projects(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        env = dict(HOME=str(self.home), ZDOTDIR=str(self.home), PATH=str(ROOT / "scripts") + ":" + os.environ["PATH"])
        for mock in [patch.dict(os.environ, env), patch.object(db, "ROOT", self.home / "projects")]:
            mock.start()
            self.addCleanup(mock.stop)
        (self.home / ".zshrc").write_text(f'source "{ROOT}/.shell/functions.bash"\n')
        self.repo = str(self.home / "sample repo")
        subprocess.run(["git", "init", "-q", "-b", "main", self.repo], check=True)
        cli.git(self.repo, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", "initial")
        self.sid = "session:demo"
        with db.edit() as data:
            p = db.create(data, self.sid, "demo/project", self.repo)
            self.pid = p["id"]
            self.first = db.propose(p, "one", "First task", self.repo, "main")
            self.first.update(window="w1", branch="main", root=self.repo)

    def project(self):
        return db.read()[self.pid]

    def test_escape_cancels_partial_prompt_and_restores_terminal(self):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        original = termios.tcgetattr(slave)
        with os.fdopen(os.dup(slave)) as stream, patch.object(sys, "stdin", stream):
            with patch("builtins.print", side_effect=lambda *a, **kw: os.write(master, b"partial\x1b")):
                with ThreadPoolExecutor(1) as pool:
                    result = pool.submit(cli.ask, "Name")
                    try:
                        with self.assertRaises(cli.Cancelled):
                            result.result(timeout=2)
                    finally:
                        os.write(master, b"\n")
        self.assertEqual(termios.tcgetattr(slave), original)

    def test_escape_navigates_back_without_closing_board(self):
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.screen.get_wch.side_effect = ["\x1b", "q"]
        ui.paint = ui.refresh_prs = Mock()
        ui.loading_prs = None
        with patch.object(board, "rows", return_value=[]), patch.object(att, "app_client", return_value="app"), patch.object(att, "run") as run:
            ui.board(self.pid, None)
        run.assert_called_once_with("rex", "-C", "app", "do", "client.navigate.back")
        self.assertEqual(ui.screen.get_wch.call_count, 2)

    def test_dependencies_and_lead(self):
        key = cli.plan(self.pid, "two", "Second", self.repo, "@one", ["one"])
        p = self.project()
        t = db.find(p, key)
        self.assertEqual(t["base"], "main")
        self.assertEqual(db.blockers(p, t), ["one"])
        with patch.object(cli, "windows", return_value={}), self.assertRaisesRegex(ValueError, "Waiting"):
            cli.launch(self.pid, key)
        self.assertFalse((self.home / ".worktrees").exists())
        db.mark_ready(p, p["tasks"][0])
        self.assertFalse(db.blockers(p, t))
        for name in ("one", "../escape", "-bad"):
            with self.assertRaises(ValueError):
                db.propose(p, name, "Rejected", self.repo, "main")
        lead = db.propose(p, "lead", "Lead", self.repo, "main", lead=True)
        self.assertIn("explicit approval", cli.prompt(p, lead))
        with self.assertRaises(ValueError):
            db.propose(p, "other", "Lead", self.repo, "main", lead=True)

    def test_shared_context(self):
        p = self.project()
        task = db.propose(p, "two", "Second", self.repo, "main")
        (db.ROOT / self.pid / "brief.md").write_text("Goal")
        db.decide(p, "Use tabs", p["tasks"][0])
        db.update(p, p["tasks"][0], "Handing off")
        row = home.task_row(dict(label="demo", panes=[]), task)
        self.assertIn("unread decisions", board.describe(p, row))
        task["context"] = "none"
        self.assertNotIn("Goal", cli.prompt(p, task))
        self.assertEqual(task["seen"], 0)
        task["context"] = "project"
        text = cli.prompt(p, task)
        for phrase in ("Goal", "Use tabs", "Handing off"):
            self.assertIn(phrase, text)
        self.assertNotIn("unread decisions", board.describe(p, row))

    def test_parallel_writers(self):
        def write(i):
            with db.edit() as data:
                db.decide(data[self.pid], str(i), None)
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(write, range(12)))
        self.assertEqual(self.project()["revision"], 12)
        self.assertEqual(len((db.ROOT / self.pid / "decisions.md").read_text().splitlines()), 12)

    def test_home_rows_and_pr_scope(self):
        with db.edit() as data:
            second = db.propose(data[self.pid], "two", "Second", self.repo, "main")
            second.update(window="w2", root=self.repo)
        identity = dict(session_id=self.sid, window_id="w2", block_id="b2")
        with patch.object(att, "BLOCK", "b2"), patch.object(att, "run", return_value=json.dumps(identity)):
            att.track(["https://github.com/example/demo/pull/2"])
        self.assertEqual(len(list(att.session_dir(db.cache_id(second)).glob("*.url"))), 1)
        self.assertFalse(list(att.session_dir(db.cache_id(self.first)).glob("*.url")))
        panes = [dict(id="b1", window="w1", state="blocked", selected=True, rank=1),
                 dict(id="b2", window="w2", state="idle", rank=5)]
        with patch.object(att, "run", return_value=json.dumps([dict(session_id=self.sid, label="Demo", panes=panes)])):
            rows = home.sessions()
        ui = home.Home.__new__(home.Home)
        ui.all_tasks, ui.selected, ui.prefs, ui.discovered = rows, [None, None], dict(pins=[], recent=[]), []
        ui.filter_tasks()
        self.assertEqual(ui.ids[1], [self.sid])
        ui.expanded = {self.sid}
        ui.filter_tasks()
        self.assertEqual(ui.ids[1], [self.sid, db.cache_id(self.first), db.cache_id(second)])
        self.assertEqual(ui.tasks[-1]["panes"][0]["id"], "b2")
        self.assertEqual(ui.tasks[-1]["block"], "b2")
        self.assertEqual(len(ui.tasks[-1]["panes"]), 1)
        ui.selected[1] = db.cache_id(second)
        with patch.object(att, "jump") as jump:
            ui.session_action("\n")
            jump.assert_called_once_with(self.sid, "b2", "w2")

    def test_real_worktree_retry_and_cleanup(self):
        key = cli.plan(self.pid, "two", "Second", self.repo, "@one", [])
        with patch.object(cli, "windows", return_value={"w1": {}}), patch.object(cli, "rex", side_effect=ValueError("offline")):
            with self.assertRaisesRegex(ValueError, "offline"):
                cli.launch(self.pid, key, False)
        root = db.find(self.project(), key)["root"]
        self.assertEqual(cli.git(root, "rev-parse", "HEAD"), cli.git(self.repo, "rev-parse", "main"))
        with patch.object(cli, "windows", return_value={"w1": {}}), patch.object(cli, "rex", return_value='{"window_id":"w2"}'):
            cli.launch(self.pid, key, False)
        with patch.object(cli, "windows", return_value={"w1": {}, "w2": {}}), patch.object(cli, "rex") as rex:
            with self.assertRaises(ValueError):
                cli.finish(self.sid, "w1", root)
            self.assertTrue(Path(root).exists())
            cli.finish(self.sid, "w2", root)
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
        self.assertFalse(Path(root).exists())
        self.assertEqual(db.find(self.project(), "one")["window"], "w1")
        self.assertTrue(db.find(self.project(), key)["finished"])


if __name__ == "__main__":
    unittest.main()
