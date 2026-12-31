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
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import ANY, Mock, patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".config/rex"))
import attention as att
import home
import handoff
import project_cli as cli
import project_close as close_ui
import projects as db
import project_reviews as reviews
import reviewer_chat as chat
import project_board as board
import project_lead as roles


class Projects(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        env = dict(HOME=str(self.home), ZDOTDIR=str(self.home), PATH=str(ROOT / "scripts") + ":" + os.environ["PATH"])
        for mock in [patch.dict(os.environ, env), patch.object(db, "ROOT", self.home / "projects"),
                     patch.object(home, "STATE", self.home / "attention/home.json")]:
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

    def test_session_moves_notify_original_thread_and_refresh_context(self):
        pane = dict(codex=True, id="b", pid=7, window="w1", thread="thread", path="sample",
                    state="idle", cwd=self.repo)
        with patch.object(roles, "snapshot", return_value=[pane]), patch.object(roles.agents, "annotate"), \
                patch.object(cli, "rex", return_value="standalone"), patch.object(cli, "migrate"), \
                patch.object(cli, "windows", side_effect=lambda sid: ["w1" if sid == self.sid else "temp"]), \
                patch.object(roles, "start_move") as worker, patch.object(roles.review, "deliver") as send, \
                patch.object(roles.delivery, "outcome", return_value={"status": "verified received"}):
            def job():
                project, task, address = worker.call_args.args
                self.assertEqual(address, ("b", 7, "thread"))
                return project["id"], task["id"], db.notice_change(task), *address

            def context(sid):
                with patch("builtins.print") as output:
                    for _ in range(2):
                        db.project_notice(dict(session_id=sid, window_id="w1"), joined=True)
                    output.assert_called_once()
                    return output.call_args.args[0]

            def draft(*args, transition):
                transition("draft_possible")

            send.side_effect = draft
            context(self.sid)
            cli.detach(self.pid, "one")
            leave = job()
            with patch.object(roles.delivery, "INBOX", self.home / "receipts"):
                roles.notify(*leave)
            self.assertIn("rex-agent status", self.project()["events"][-1]["message"])
            send.side_effect = None
            self.assertEqual(send.call_args.args[0], "standalone")
            self.assertIn("left the Rex project", send.call_args.args[3])
            self.assertIn("standalone", context("standalone"))
            cli.transfer(self.pid, "standalone", "w1", None)
            roles.notify(*leave)
            roles.notify(*job())
            self.assertEqual(send.call_count, 2)
            self.assertEqual(send.call_args.args[0], self.sid)
            self.assertIn("joined a Rex project", send.call_args.args[3])
            self.assertIn("rex-project skill", send.call_args.args[3])
            self.assertIn("demo/project, task one", context(self.sid))
            roles.notify(*job())
            self.assertEqual(send.call_count, 2)

    def test_unverified_import_falls_back_to_next_prompt(self):
        with db.edit() as data:
            data[self.pid]["tasks"][0]["root"] = "elsewhere"
        pane = dict(codex=True, window="w2", cwd=self.repo, pid=2)
        with patch.object(roles, "snapshot", return_value=[pane]), patch.object(roles.agents, "annotate"), \
                patch.object(cli, "rex") as rex, patch.object(cli, "migrate"):
            rex.side_effect = ValueError("move failed")
            with self.assertRaisesRegex(ValueError, "move failed"):
                cli.transfer(self.pid, "other", "w2", "two")
            self.assertEqual(rex.call_count, 1)
            self.assertEqual(rex.call_args.args[:2], ("window", "move"))
            rex.side_effect = None
            cli.transfer(self.pid, "other", "w2", "two")
            rex.assert_any_call("do", "-s", self.sid, str(ROOT / ".config/rex/project-cleanup.lua"), "source=other")
        self.assertIn("next prompt", self.project()["events"][-1]["message"])
        with patch("builtins.print") as output:
            db.project_notice(dict(session_id=self.sid, window_id="w2"), joined=True)
            self.assertIn("demo/project, task two", output.call_args.args[0])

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

    def test_untagged_escape_never_guesses_or_closes_board(self):
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.screen.get_wch.side_effect = ["\x1b", "q"]
        ui.paint = ui.refresh_prs = Mock()
        ui.loading_prs = None
        with patch.object(board, "rows", return_value=[]), patch.object(att, "app_client", return_value="app"), patch.object(att, "run") as run:
            ui.board(self.pid, None)
        run.assert_not_called()
        self.assertEqual(ui.screen.get_wch.call_count, 2)

    def test_board_switches_clients_on_each_key(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.paint, ui.refresh_prs = Mock(), Mock(), Mock()
        ui.loading_prs = None
        ui.screen.getmaxyx.return_value = (24, 80)
        row = dict(task=self.first, panes=[dict(codex=True)], block="-", pr="")
        clients = [dict(client_id="client:" + name, info=dict(kind="app"), connection_state="connected")
                   for name in ("mac", "phone", "new")]
        keys = iter([("mac", "enter"), ("phone", "enter"), ("new", "n"), ("mac", "shift+l")])
        pending = []

        def read():
            if not pending:
                action = next(keys, None)
                if not action:
                    return "q"
                token = (db.ROOT / ("input-" + att.BLOCK)).read_text().splitlines()[0]
                pending.extend(f"\x1d{token} client:{action[0]} {action[1]}\x1d")
            return pending.pop(0)

        ui.screen.get_wch.side_effect = read
        launches = []
        with patch.dict(os.environ, REX_CLIENT="client:creator"), patch.object(board, "rows", return_value=[row]), \
                patch("curses.endwin"), patch("builtins.print"), patch.object(cli, "rex") as rex, \
                patch.object(cli, "ask_task", side_effect=lambda *a: launches.append(cli.board_client.get())), \
                patch.object(roles, "choose", side_effect=lambda *a: launches.append(cli.board_client.get())):
            rex.return_value = json.dumps(dict(clients=clients))
            ui.board(self.pid, None)
        selects = [c.args for c in rex.call_args_list if c.args[0] != "client"]
        self.assertEqual(selects, [("-C", "client:" + name, "do", "session.select",
                                    "session_id=" + self.sid, "window_id=w1") for name in ("mac", "phone")])
        self.assertEqual(launches, ["client:new", "client:mac"])
        self.assertIsNone(cli.board_client.get())
        self.assertFalse((db.ROOT / ("input-" + att.BLOCK)).exists())

    def test_launch_selects_only_initiating_device_after_window_created(self):
        apps = [dict(client_id=name, info=dict(kind="app")) for name in ("mac", "phone")]
        with patch.dict(os.environ, REX_CLIENT="mac"), patch.object(cli, "windows", return_value={}), \
                patch.object(cli, "rex", side_effect=['{"window_id":"new"}', json.dumps(dict(clients=apps)), ""]) as rex:
            route = cli.board_client.set("phone")
            try:
                cli.launch(self.pid, "one")
            finally:
                cli.board_client.reset(route)
        create, listing, select = rex.call_args_list
        self.assertIn("--focus=false", create.args)
        self.assertEqual(listing.args[:2], ("client", "ls"))
        self.assertEqual(select.args, ("-C", "phone", "do", "session.select",
                                       "session_id=" + self.sid, "window_id=new"))

    def test_delayed_navigation_never_retargets_remaining_app(self):
        mac = dict(client_id="mac", info=dict(kind="app"))
        phone = dict(client_id="phone", info=dict(kind="app"))
        with patch.object(cli, "rex") as rex, patch.dict(os.environ, REX_CLIENT="phone"):
            for state in ("lost", "reconnecting", "gone"):
                apps = [mac] if state == "gone" else [mac, dict(phone, connection_state=state)]
                rex.return_value = json.dumps(dict(clients=apps))
                with self.assertRaises(RuntimeError):
                    cli.select_window(self.sid, "task")
            self.assertTrue(all(c.args[0] == "client" for c in rex.call_args_list))
            rex.return_value = json.dumps(dict(clients=[mac, phone]))
            cli.select_window(self.sid, "task")
            rex.assert_called_with("-C", "phone", "do", "session.select",
                                   "session_id=" + self.sid, "window_id=task")

    def test_leadership_menu_preserves_task_and_transfers_role(self):
        with db.edit() as data:
            other = db.propose(data[self.pid], "two", "Second", self.repo, "main")
            other.update(window="w2", root="other")
        panes = [dict(window="w" + i, id="b" + i, pid=int(i), thread="thread" + i, codex=True)
                 for i in ("1", "2")]

        def choose(choice, index=0):
            p = self.project()
            row = dict(task=p["tasks"][index], panes=[panes[index]])
            with patch.object(home, "choose", side_effect=lambda items, _: items[choice] if choice is not None else None):
                roles.choose(p, row)

        with patch.object(roles, "snapshot", return_value=panes), patch.object(roles.agents, "annotate"), \
                patch.object(subprocess, "Popen") as worker, patch.object(cli, "ask_task") as launch, \
                patch.object(att, "refresh_badges") as refresh:
            choose(None)
            worker.assert_not_called()
            choose(1)
            launch.assert_called_once_with(self.project(), lead=True)
            choose(0)
            lead = db.leader(self.project())
            self.assertEqual(dict(lead, lead=False, role_change=None), dict(self.first, role_change=None, role_notice="queued"))
            self.assertTrue(cli.prompt(self.project(), lead).startswith("First task"))
            self.assertIn("You are project lead", db.notice(self.project(), lead))
            self.assertEqual(worker.call_args.args[0][-3:], ["b1", "1", "thread1"])
            choose(0, 1)
            self.assertEqual(db.owner(self.project())["name"], "two")
            self.assertEqual(worker.call_count, 3)
            self.assertIn("Project lead: two", db.context(self.project()))
            choose(0, 1)
            self.assertIsNone(db.leader(self.project()))
            self.assertEqual(db.owner(self.project())["name"], "one")
            self.assertEqual(worker.call_count, 4)
            self.assertEqual(refresh.call_count, 3)
            refresh.assert_called_with(self.sid)
            panes.append(dict(panes[0], id="extra"))
            with self.assertRaisesRegex(ValueError, "one verified"):
                choose(0)
            self.assertIsNone(db.leader(self.project()))

    def test_role_notification_waits_and_never_redirects_or_retries(self):
        with db.edit() as data:
            data[self.pid]["tasks"][0].update(lead=True, role_change="change")
        pane = dict(codex=True, id="b", pid=7, window="w1", thread="thread", path="sample", state="idle")
        args = (self.pid, self.first["id"], "change", "b", "7", "thread")
        with patch.object(roles, "snapshot") as snapshot, patch.object(roles.agents, "annotate"), \
                patch.object(roles.time, "sleep") as sleep, patch.object(roles.review, "deliver") as send, \
                patch.object(roles.delivery, "outcome", return_value={"status": "verified received"}):
            snapshot.side_effect = [[dict(pane, state="working")], [dict(pane, state="blocked")], [pane]]
            roles.notify(*args)
            self.assertEqual(sleep.call_count, 2)
            send.assert_called_once()
            self.assertIn("project lead", send.call_args.args[3])
            self.assertIn("received", self.project()["events"][-1]["message"])
            self.assertEqual(roles.notification_banner(self.project(), None), "")
            send.reset_mock()
            snapshot.side_effect = None
            snapshot.return_value = [dict(pane, thread="replacement")]
            roles.notify(*args)
            send.assert_not_called()
            snapshot.return_value = [pane]
            send.side_effect = ValueError("existing draft")
            roles.notify(*args)
            send.assert_called_once()
            self.assertIn("next prompt", self.project()["events"][-1]["message"])
            self.assertIn("next prompt", roles.notification_banner(self.project(), None))
            with patch.object(roles.delivery, "INBOX", self.home / "receipts"):
                def uncertain(*args, transition):
                    transition("draft_possible")
                    raise ValueError("unknown")
                send.side_effect = uncertain
                roles.notify(*args)
                self.assertEqual(send.call_count, 2)
                self.assertIn("rex-agent status", self.project()["events"][-1]["message"])
                self.assertIn("Check draft", roles.notification_banner(self.project(), None))
            here = dict(session_id=self.sid, window_id="w1")
            with patch("builtins.print") as output:
                db.project_notice(here, joined=True)
                db.project_notice(here, joined=True)
                output.assert_called_once()
                self.assertIn("You are project lead", output.call_args.args[0])
                self.assertEqual(roles.notification_banner(self.project(), None), "")
                roles.notify(*args)
                with db.edit() as data:
                    data[self.pid]["tasks"][0].update(lead=False, role_change="removed")
                roles.notify(*args)
                self.assertEqual(send.call_count, 2)
                db.project_notice(here, joined=True)
                self.assertIn("not project lead", output.call_args.args[0])

    def test_project_pr_view(self):
        p = self.project()
        other = db.propose(p, "two", "Second", self.repo, "main")
        other.update(root="/removed", finished="finished", tab="Second task")
        def pr(repo, state, title):
            return dict(url=f"https://github.com/example/{repo}/pull/1", number=1, state=state,
                        title=title, createdAt="2026-12-20T00:00:00Z")
        draft = dict(pr("app", "OPEN", "New feature"), isDraft=True, ci="CI passed", review="Approved")
        merged = dict(pr("lib", "MERGED", "Earlier work"), closedAt="2026-12-22T00:00:00Z",
                      mergedAt="2026-12-22T00:00:00Z")
        for task, prs in [(self.first, [draft]), (other, [merged, draft])]:
            (att.session_dir(db.cache_id(task)) / "snapshot.json").write_text(json.dumps(prs))
        snapshot = att.project_snapshot(p)
        self.assertEqual([pr["title"] for pr in snapshot["prs"]], ["New feature", "Earlier work"])
        self.assertEqual(snapshot["prs"][0]["owners"], ["one", "Second task"])
        events = list(board.pr_activity(snapshot["prs"]))
        self.assertEqual(len(events), 3)
        self.assertEqual(events[-1][1], "Merged #1 · Earlier work")
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.refresh_prs, ui.paint, ui.put = Mock(), Mock(), Mock(), Mock()
        ui.loading_prs = None
        for size in [(11, 32), (25, 100)]:
            ui.screen.getmaxyx.return_value = size
            ui.screen.get_wch.side_effect = ["P", "\n", "\t", "M", "\n", "\x1b", "q"]
            ui.put.reset_mock()
            with patch.object(db, "read", return_value={self.pid: p}), patch.object(board, "rows", return_value=[]), \
                    patch.object(att, "browse_pr") as browse, patch.object(roles, "request_review") as request:
                ui.board(self.pid, None)
            request.assert_not_called()
            self.assertEqual([call.args[0] for call in browse.call_args_list], [draft["url"], merged["url"]])
            rendered = "\n".join(call.args[2] for call in ui.put.call_args_list)
            for text in ["#1", "Draft", "New feature", "Second task", "CI passed", "Approved", "Merged"]:
                self.assertIn(text, rendered)
            self.assertEqual("CHECKS / REVIEW" in rendered, size[1] == 100)
            for call in ui.put.call_args_list:
                y, x, _, width = call.args[:4]
                self.assertTrue(0 <= y < size[0] and 0 <= x <= x+width <= size[1])

    def test_pr_list_returns_after_verified_receipt_unless_interrupted(self):
        pr = dict(state="OPEN", url="https://github.com/example/app/pull/42")
        for key, notice, received, interrupt in [
            ("v", "✓ Review requested", True, []),
            ("M", "✓ Review & merge requested", True, []),
            ("M", "Cancelled", False, []),
            ("v", "Unconfirmed", False, []),
            ("M", "Unconfirmed", False, []),
            ("v", ValueError("Unsent"), False, []),
            ("M", ValueError("PR changed"), False, []),
            ("v", "✓ Review requested", True, ["j"]),
        ]:
            with self.subTest(key=key, notice=notice, interrupt=interrupt):
                ui = board.Board.__new__(board.Board)
                ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
                ui.screen.getmaxyx.return_value = (24, 80)
                screens = []
                ui.paint = lambda *args: screens.append(("overview", ui.notice))
                ui.draw_prs = lambda *args: screens.append(("prs", ui.notice))
                returns = received and not interrupt
                ui.screen.get_wch.side_effect = [
                    "P", key, *interrupt, board.curses.error(), *([] if returns else ["q"]), "q"]
                with patch.object(board, "rows", return_value=[]), \
                        patch.object(att, "project_snapshot", return_value={"prs": [pr]}), \
                        patch.object(roles, "request_review", side_effect=[
                            notice if isinstance(notice, Exception) else (notice, received)]) as request:
                    ui.board(self.pid, None)
                request.assert_called_once_with(ANY, pr, key == "M", ui.confirm_merge)
                self.assertEqual([c.args[0] for c in ui.screen.timeout.call_args_list],
                                 [900, 1200, 900] if received else [900])
                self.assertEqual(screens[2], ("prs", str(notice)))
                self.assertEqual(screens[3 + len(interrupt)][0], "overview" if returns else "prs")
                self.assertEqual(screens[-1], ("overview", ""))

    def test_review_popover_uses_one_key(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put = Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        pr = dict(url="https://github.com/example/app/pull/42", number=42, title="Fix navigation")
        for key in ("y", "n", "\x1b", "\n"):
            ui.screen.get_wch.side_effect = [key]
            self.assertEqual(ui.confirm_merge(pr, "lead", "a"*40, "main"), key == "y")
            ui.screen.timeout.assert_called_with(900)
        rendered = " ".join(call.args[2] for call in ui.put.call_args_list)
        for text in ("Fix navigation", "example/app#42", "aaaaaaaaaaaa → main", "no blockers", "y Send request"):
            self.assertIn(text, rendered)
        ui.screen.getmaxyx.return_value = (5, 32)
        with self.assertRaisesRegex(ValueError, "Enlarge"):
            ui.confirm_merge(pr, "lead", "a"*40, "main")

    def test_launch_hook_reserves_original_thread_and_resumed_pane_repairs_it(self):
        with db.edit() as data:
            db.find(data[self.pid], "one").update(context="none", lead=True, main_agent={"launching": True})
        cli.launch_prompt(self.project(), "w1", "b1")
        here = dict(session_id=self.sid, window_id="w1", block_id="b1", thread="root")
        with patch("builtins.print") as output:
            db.project_notice(dict(here, block_id="b2", thread="second"))
            self.assertIn("Secondary", output.call_args.args[0])
            db.project_notice(here)
            self.assertIn("You are project lead", output.call_args.args[0])
            db.project_notice(dict(here, thread="new"))
            self.assertIn("Secondary", output.call_args.args[0])
        p = self.project()
        task = db.leader(p)
        saved = task["main_agent"]
        first = dict(codex=True, window="w1", id="b1", pid=77, thread="root", title="Same", state="idle", rank=5)
        second = dict(first, id="b2", thread="second", pid=88, rank=1, state="blocked")
        self.assertEqual(roles.target([second, first], task), ("b1", 77, "root"))
        self.assertEqual(roles.target([dict(first, pid=98), second], task), ("b1", 98, "root"))
        row = home.task_row(dict(label="Demo", panes=[second, first]), task)
        self.assertEqual(row["block"], "b1")
        for invalid in ([second], [dict(first, thread="new")], [dict(first, window="w2")],
                        [dict(first, thread=None)], [first, dict(first, id="b3")]):
            db.remember_agents(p, invalid)
            self.assertEqual(task["main_agent"], saved)
            self.assertIsNone(roles.target(invalid, task))
        resumed = dict(first, id="b3", pid=99)
        with patch.object(att, "run", return_value=json.dumps([second, resumed])), \
                patch.object(roles.agents, "annotate"), patch("builtins.print"):
            db.project_notice(dict(here, block_id="b3"), joined=True)
        current = db.leader(self.project())
        self.assertNotEqual(saved["revision"], current["main_agent"]["revision"])
        self.assertEqual(roles.target([second, resumed], current), ("b3", 99, "root"))
        with patch.object(cli, "identity", return_value=here), patch.object(roles, "live_panes", return_value=[second, resumed]), \
                patch("builtins.print") as output:
            cli.run(cli.parser().parse_args(["agent", "one"]))
            self.assertEqual(json.loads(output.call_args.args[0]), dict(block="b3", thread="root", pid=99))

    def test_legacy_hook_waits_for_verification_and_handoff_uses_main(self):
        original = dict(id="first", pid=10, window="w1", codex=True, cwd=self.repo)
        verified = dict(original, thread="main", path="original")
        sibling = dict(verified, id="second", thread="other", path="secondary")
        here = dict(session_id=self.sid, window_id="w1", block_id="first", thread="main")
        with patch.object(att, "run", side_effect=[json.dumps([original]), json.dumps([sibling, verified])]), \
                patch.object(roles.agents, "annotate"), patch("builtins.print"):
            db.project_notice(here)
            self.assertIsNone(roles.target([sibling], db.find(self.project(), "one")))
            db.project_notice(here, joined=True)
        task = db.find(self.project(), "one")
        self.assertEqual(roles.target([sibling, verified], task), ("first", 10, "main"))
        with patch.object(att, "run", side_effect=[json.dumps([sibling, verified]), self.repo, json.dumps([sibling])]), \
                patch.object(roles.agents, "annotate"), patch.object(handoff, "conversation") as conversation:
            handoff.source_messages(self.sid, task)
            self.assertEqual(handoff.source_messages(self.sid, task), [])
            conversation.assert_called_once_with("original")

    def test_ambiguous_tab_recovery_requires_verified_choice(self):
        panes = [dict(codex=True, window="w1", id="b"+i, pid=int(i), title="Same", thread="t"+i) for i in "12"]
        p = self.project()
        db.remember_agents(p, panes)
        task = db.find(p, "one")
        db.remember_agents(p, panes[:1])
        self.assertIsNone(roles.target(panes[:1], task))
        with patch.object(home, "choose", side_effect=lambda items, _: items[-1]), \
                patch.object(cli, "ask", return_value="n") as confirm, patch.object(roles, "live_panes") as live:
            live.return_value = panes
            self.assertEqual(roles.choose_agent(p, task), "Cancelled")
            confirm.return_value = "y"
            live.side_effect = [panes, [dict(panes[-1], thread="replacement")]]
            with self.assertRaisesRegex(ValueError, "changed"):
                roles.choose_agent(p, task)
            live.side_effect = None
            self.assertEqual(db.find(self.project(), "one")["main_agent"], {})
            ui = board.Board.__new__(board.Board)
            ui.perform(p, dict(task=task), "B")
            self.assertEqual(roles.target(panes, db.find(self.project(), "one")), ("b2", 2, "t2"))
            with self.assertRaisesRegex(ValueError, "changed"):
                roles.choose_agent(p, task)

    def test_recovery_can_resume_closed_agent_without_sending(self):
        saved = "00000000-0000-0000-0000-000000000001"
        p = self.project()
        db.remember_agents(p, [dict(codex=True, window="w1", id="b1", pid=1, thread=saved)])
        task = db.find(p, "one")
        with patch.object(roles, "live_panes", return_value=[dict(window="w1", id="shell")]), \
                patch.object(home, "choose", side_effect=lambda items, _: items[0]), \
                patch.object(cli, "ask", return_value="y"), patch.object(cli, "rex") as rex:
            roles.choose_agent(p, task)
            self.assertEqual(rex.call_args.args[:5], ("split", "-s", self.sid, "-w", "w1"))
            self.assertEqual(rex.call_args.args[-1], saved)
            self.assertIn("codex resume", rex.call_args.args[-3])
            self.assertEqual(rex.call_count, 1)
            self.assertEqual(db.find(self.project(), "one")["main_agent"], task["main_agent"])

    def test_home_remembers_split_before_original_lead_exits(self):
        with db.edit() as data:
            db.find(data[self.pid], "one")["lead"] = True
        panes = [dict(window="w1", id="b1", pid=1, thread="main", codex=True, rank=1, state="blocked", selected=True),
                 dict(window="w1", id="b2", pid=2, thread="other", codex=True, rank=5, state="idle")]

        def snapshot(*args):
            visible = [v for v in panes if "exclude=" + v["id"] not in args]
            return json.dumps([dict(session_id=self.sid, label="Demo", panes=visible)])

        with patch.object(att, "BLOCK", "b1"), patch.object(att, "run", side_effect=snapshot), \
                patch.object(home.agents, "annotate"), patch.object(home, "sync_tabs"):
            row, = home.sessions()
        self.assertEqual(db.leader(self.project())["main_agent"], {})
        self.assertEqual([v["id"] for v in row["panes"]], ["b2"])
        self.assertEqual(row["block"], "b2")
        with patch.object(roles, "live_panes", return_value=panes[1:]), \
                patch.object(reviews, "github") as lookup, patch.object(roles.review, "deliver") as send:
            for merge in (False, True):
                with self.assertRaisesRegex(ValueError, "press B"):
                    roles.request_review(self.project(), dict(tasks=["two"]), merge, Mock())
            lookup.assert_not_called()
            send.assert_not_called()

    def test_split_lead_tab_is_ambiguous_even_with_one_named_thread(self):
        with db.edit() as data:
            db.find(data[self.pid], "one")["lead"] = True
        panes = [dict(window="w1", id="block:1", pid=1, thread="thread", codex=True),
                 dict(window="w1", id="block:2", pid=2, codex=True)]
        with patch.object(roles, "snapshot", return_value=panes), patch.object(roles.agents, "annotate"), \
                patch.object(roles.review, "deliver") as send:
            for merge in (False, True):
                with self.assertRaisesRegex(ValueError, "2 Codex panes"):
                    roles.request_review(self.project(), dict(tasks=["two"]), merge, Mock())
                panes[1]["thread"] = "other"
            send.assert_not_called()

    @contextmanager
    def review_setup(self):
        with db.edit() as data:
            p = data[self.pid]
            db.find(p, "one")["lead"] = True
            db.propose(p, "two", "Author", self.repo, "main").update(window="w2")
        main = dict(window="w1", id="b1", pid=1, thread="11111111-1111-1111-1111-111111111111",
                    codex=True, side_chat=True)
        author = dict(main, window="w2", id="b3", pid=3, path="unused", thread="33333333-3333-3333-3333-333333333333")
        db.remember_agents(self.project(), [main, author])
        panes = [dict(main, id="b2", pid=2, thread="other"), main, author]
        head = cli.git(self.repo, "rev-parse", "HEAD")
        self.pr = dict(number=42, tasks=["two"], url="https://github.com/example/app/pull/42", state="OPEN")
        (db.ROOT / "review-tests.json").write_text(json.dumps({"example/app": [["make", "test"]]}))
        self.remote = dict(self.pr, reviewRequests=dict(totalCount=0), headRefOid=head, baseRefName="main", baseRefOid=head,
                           isDraft=False, mergeStateStatus="CLEAN", reviewDecision=None,
                           latestReviews=dict(totalCount=0, nodes=[]),
                           commits=dict(nodes=[dict(commit=dict(oid=head, statusCheckRollup=dict(state="SUCCESS")))]))
        with patch.object(roles, "live_panes", return_value=panes), \
                patch.object(att, "project_snapshot", return_value=dict(prs=[self.pr], stale=False)), \
                patch.object(reviews, "github", return_value=self.remote) as github, \
                patch.object(roles.review, "deliver") as send:
            yield github
            send.assert_not_called()

    def submit_review(self, merge=True):
        with patch.object(subprocess, "Popen", return_value=Mock(pid=os.getpid())):
            notice, started = roles.request_review(self.project(), self.pr, merge, Mock(return_value=True))
        self.assertTrue(started)
        return notice.split()[-1]

    def test_pr_keys_with_side_chat_and_fresh_confirmation(self):
        with self.review_setup() as github:
            confirm = Mock(return_value=False)
            self.assertEqual(roles.request_review(self.project(), self.pr, True, confirm), ("Cancelled", False))
            with self.assertRaisesRegex(ValueError, "independent"):
                roles.request_review(self.project(), dict(self.pr, tasks=["one"]), False, confirm)
            for field in ("baseRefName", "baseRefOid", "headRefOid"):
                github.side_effect = [self.remote, dict(self.remote, **{field: "b"*40})]
                with self.assertRaisesRegex(ValueError, "PR changed"):
                    roles.request_review(self.project(), self.pr, True, Mock(return_value=True))
            github.side_effect = None
            first = self.submit_review(False)
            with self.assertRaisesRegex(ValueError, "already running"):
                self.submit_review()
            reviews.cancel(self.pid, first)
            second = self.submit_review()
            job = self.project()["reviews"][second]
            self.assertEqual(job["agent"]["block"], "b1")
            self.assertTrue(job["merge"])
            with db.edit() as data:
                db.leader(data[self.pid])["main_agent"]["revision"] = "changed"
            with patch.object(reviews, "review") as review:
                reviews.worker(self.pid, second)
                review.assert_not_called()
            self.assertIn("Lead changed", self.project()["reviews"][second]["error"])

    def review_events(self):
        return [dict(type="thread.started", thread_id="22222222-2222-2222-2222-222222222222"),
                  dict(type="item.completed", item=dict(type="command_execution", command="make test", exit_code=0)),
                  dict(type="item.completed", item=dict(type="agent_message", text=json.dumps(
                      dict(summary="Test change", tests="make test passed", commands=["make test"], findings="", approve=True, passed=True)))),
                  dict(type="turn.completed")]

    def mock_review(self, job):
        return reviews.verdict(map(json.dumps, self.review_events()), job)

    def test_review_fork_checkout_report_and_lead_handoff(self):
        with self.review_setup():
            key = self.submit_review(False)
            cli.git(self.repo, "update-ref", "refs/pull/42/head", "HEAD")
            cli.git(self.repo, "config", "--global", "url."+self.repo+".insteadOf", "https://github.com/example/app.git")
            binary = self.home / "codex"
            binary.write_text("""#!/bin/sh
set -eu
test -z "${REX_BLOCK-}${GH_TOKEN-}"
test "$(git rev-parse HEAD)" = "$EXPECTED"
case "$*" in *--no-subagents*|*--no-read-memories*) exit 1;; esac
for feature in multi_agent multi_agent_v2 memories hooks plugins apps; do
    case "$*" in *"--disable $feature "*) ;; *) exit 6;; esac
done
case "$*" in *'fork --json --output-schema '*'11111111-1111-1111-1111-111111111111'*) ;; *) exit 5;; esac
case "$*" in *'own command execution, including optional checks'*) ;; *) exit 7;; esac
cat <<'EVENTS'
""" + "\n".join(map(json.dumps, self.review_events())) + "\nEVENTS\n")
            binary.chmod(0o700)
            with patch.dict(os.environ, PATH=str(self.home)+":"+os.environ["PATH"], REX_BLOCK="block",
                            GIT_ALLOW_PROTOCOL="file", GH_TOKEN="test", EXPECTED=self.remote["headRefOid"]), \
                    patch.object(reviews, "feedback", return_value="received"), patch.object(reviews, "merge") as merge:
                reviews.worker(self.pid, key)
                merge.assert_not_called()
            job = self.project()["reviews"][key]
            self.assertEqual(job["state"], "Passed", job)
            self.assertIn("received", reviews.report(job))
            here = dict(session_id=self.sid, window_id="w1", block_id="b1", thread=job["agent"]["thread"])
            with patch("builtins.print") as output:
                db.project_notice(dict(here, thread="other"), True)
                self.assertNotIn(key, str(output.call_args_list))
                db.project_notice(here, True)
                db.project_notice(here, True)
                self.assertEqual(str(output.call_args_list).count(key), 1)

    def test_fork_startup_error_in_report(self):
        with self.review_setup(), patch.object(reviews, "checkout"), patch.object(reviews, "merge") as merge:
            key = self.submit_review()
            binary = self.home / "codex"
            binary.write_text("""#!/bin/sh
echo 'private diagnostic' >&2
echo 'Error: --no-subagents require a fresh local exec prompt' >&2
exit 1
""")
            binary.chmod(0o700)
            with patch.dict(os.environ, PATH=str(self.home)+":"+os.environ["PATH"]):
                reviews.worker(self.pid, key)
            job = self.project()["reviews"][key]
            self.assertEqual(job["state"], "Failed")
            self.assertIn("fresh local exec prompt", reviews.report(job))
            self.assertNotIn("private diagnostic", reviews.report(job))
            merge.assert_not_called()

    def test_review_merge_once_and_uncertain_response(self):
        with self.review_setup(), patch.object(reviews, "review", side_effect=self.mock_review), \
                patch.object(reviews, "verify_tests", return_value=True), \
                patch.object(reviews, "feedback"), patch.object(att, "run") as api:
            reviews.feedback.return_value = "verified received"
            for uncertain in (False, True):
                api.reset_mock()
                api.side_effect = TimeoutError("lost") if uncertain else None
                api.return_value = json.dumps(dict(merged=True, sha="123"))
                key = self.submit_review()
                reviews.worker(self.pid, key)
                reviews.worker(self.pid, key)
                api.assert_called_once()
                self.assertIn("sha="+self.remote["headRefOid"], api.call_args.args)
                self.assertIn("PUT", api.call_args.args)
                self.assertEqual(self.project()["reviews"][key]["state"], "Verify merge" if uncertain else "Merged")

    def test_review_stops_on_stale_target_failed_checks_and_cancellation(self):
        with self.review_setup() as github, patch.object(reviews, "review", side_effect=self.mock_review), \
                patch.object(reviews, "verify_tests", return_value=True), \
                patch.object(att, "run") as api:
            for change in (dict(headRefOid="b"*40), dict(baseRefOid="b"*40), dict(baseRefName="release"),
                           dict(mergeStateStatus="UNKNOWN"), dict(reviewDecision="CHANGES_REQUESTED"),
                           dict(reviewRequests=dict(totalCount=1)), dict(reviewRequests=None), dict(reviewRequests={}),
                           dict(latestReviews=dict(totalCount=1, nodes=[dict(state="CHANGES_REQUESTED")])),
                           dict(isDraft=True), dict(commits=dict(nodes=[]))):
                github.side_effect = None
                key = self.submit_review()
                github.side_effect = [self.remote, dict(self.remote, **change)]
                reviews.worker(self.pid, key)
                self.assertEqual(self.project()["reviews"][key]["state"], "Failed")
            github.side_effect = None
            key = self.submit_review()
            reviews.cancel(self.pid, key)
            reviews.worker(self.pid, key)
            self.assertEqual(self.project()["reviews"][key]["state"], "Cancelled")
            api.assert_not_called()

    def test_review_github_snapshot_and_checks(self):
        with self.review_setup():
            data = dict(data=dict(repository=dict(pullRequest=self.remote)))
        with patch.object(att, "run", return_value=json.dumps(data)) as api:
            pr = reviews.github(self.pr["url"])
            self.assertIn("number=42", api.call_args.args)
            self.assertIn("reviewRequests(first:1) { totalCount }", " ".join(api.call_args.args))
            self.assertTrue(reviews.ready(pr))
            self.assertFalse(reviews.ready({k: v for k, v in pr.items() if k != "reviewRequests"}))
            commit = pr["commits"]["nodes"][0]["commit"]
            for state in ("PENDING", "FAILURE", "ERROR"):
                commit["statusCheckRollup"]["state"] = state
                self.assertFalse(reviews.ready(pr))
            commit["statusCheckRollup"] = None
            self.assertTrue(reviews.ready(pr))
            commit["oid"] = "b"*40
            self.assertFalse(reviews.ready(pr))
            api.return_value = json.dumps(dict(data, errors=[dict(message="partial")]))
            with self.assertRaises(ValueError):
                reviews.github(self.pr["url"])

    def test_review_cancel_during_final_validation(self):
        with self.review_setup() as github, patch.object(reviews, "review", side_effect=self.mock_review), \
                patch.object(reviews, "verify_tests", return_value=True), \
                patch.object(att, "run") as api:
            key = self.submit_review()

            def cancel(url):
                if self.project()["reviews"][key].get("approve"):
                    reviews.cancel(self.pid, key)
                return self.remote

            github.side_effect = cancel
            reviews.worker(self.pid, key)
            self.assertEqual(self.project()["reviews"][key]["state"], "Cancelled")
            api.assert_not_called()

    def test_review_parallel_limit_recovery_and_expiry(self):
        with self.review_setup():
            ids = []
            for n in range(3):
                self.pr.update(number=n+1, url=f"https://github.com/example/app/pull/{n+1}")
                ids.append(self.submit_review())
            self.pr.update(number=30, url=self.pr["url"]+"0")
            with self.assertRaisesRegex(ValueError, "Three"):
                self.submit_review()
            with db.edit() as data:
                p = data[self.pid]
                p["reviews"][ids[0]]["expires"] = 0
                p["reviews"][ids[1]]["state"] = "Merging"
                with patch.object(os, "kill", side_effect=ProcessLookupError):
                    reviews.recover(p)
            self.assertEqual([j["state"] for j in self.project()["reviews"].values()],
                             ["Failed", "Verify merge", "Failed"])
            with self.assertRaises(ValueError):
                reviews.cancel(self.pid, ids[1])

    def test_review_requires_independent_result_and_executed_tests(self):
        with self.review_setup():
            key = self.submit_review()
            job = self.project()["reviews"][key]
            with self.assertRaisesRegex(ValueError, "independent"):
                reviews.bind(job, job["agent"]["thread"])
            with db.edit() as data:
                data[self.pid]["reviews"][key]["state"] = "Reviewing"
            job = self.project()["reviews"][key]
            result = dict(summary="Fix", tests="make test", commands=["make test"], findings="", approve=True, passed=True)
            for command, code, passed in (("git diff", 0, False), ("make test", 1, False),
                                          ("/bin/zsh -lc 'make test'", 0, True)):
                events = [dict(type="thread.started", thread_id="22222222-2222-2222-2222-222222222222"),
                          dict(type="item.completed", item=dict(type="command_execution", command=command, exit_code=code)),
                          dict(type="item.completed", item=dict(type="agent_message", text=json.dumps(result))),
                          dict(type="turn.completed")]
                self.assertEqual(reviews.verdict(map(json.dumps, events), job)["passed"], passed)
            with self.assertRaises(ValueError):
                reviews.verdict(map(json.dumps, events[:-1]), job)
            with self.assertRaises(ValueError):
                reviews.verdict(map(json.dumps, events + [dict(type="turn.failed")]), job)
            with self.assertRaises(ValueError):
                reviews.merge(dict(job, merge=False, passed=True, approve=True))

    def test_review_feedback_only_to_original_author(self):
        with self.review_setup():
            key = self.submit_review()
            job = self.project()["reviews"][key]
            job["state"] = "Changes requested"
            pane = dict(window="w2", id="b3", pid=3, codex=True, path="unused",
                        thread="33333333-3333-3333-3333-333333333333")
            with patch.object(roles, "live_panes", return_value=[pane]), \
                    patch.object(reviews.composer, "deliver", side_effect=ValueError("draft")) as send:
                self.assertIn("unsent", reviews.feedback(job))
                self.assertEqual(send.call_args.args, (self.sid, "b3", 3, "rex-project reviews " + key +
                                                       " · Fix, test, push for re-review. No merge.",
                                                       pane["thread"]))
                with db.edit() as data:
                    db.find(data[self.pid], "two")["lead"] = True
                self.assertIn("unavailable", reviews.feedback(job))
                send.assert_called_once()

    def test_worker_never_merges_inspection_or_superseded_success(self):
        with self.review_setup(), patch.object(att, "run") as api, patch.object(reviews, "feedback", return_value="unsent"), \
                patch.object(reviews, "verify_tests", return_value=True) as verify:
            for last in ("git diff", "make test", "/bin/zsh -lc 'make test'", "bash -c 'make test'"):
                events = self.review_events()
                if last == "git diff":
                    events[1]["item"]["command"] = last
                    report = json.loads(events[2]["item"]["text"])
                    events[2]["item"]["text"] = json.dumps(dict(report, commands=[last]))
                else:
                    events.insert(2, dict(type="item.completed", item=dict(
                        type="command_execution", command=last, exit_code=1)))
                key = self.submit_review()
                with patch.object(reviews, "review", side_effect=lambda job: reviews.verdict(map(json.dumps, events), job)):
                    reviews.worker(self.pid, key)
                job = self.project()["reviews"][key]
                if last == "git diff":
                    self.assertEqual(job["state"], "Unverified checks")
                    self.assertIn("Required but unreported · make test", reviews.report(job))
                else:
                    self.assertEqual(job["state"], "Tests incomplete or failed")
                    self.assertIn("Unsuccessful command · make test", reviews.report(job))
            verify.assert_not_called()
            api.assert_not_called()

    def test_optional_check_requires_separate_evidence(self):
        with self.review_setup(), patch.object(reviews, "feedback", return_value="received") as feedback, \
                patch.object(reviews, "verify_tests") as verify, patch.object(reviews, "merge") as merge:
            for command, merge_requested in (("git status; git diff --check", True), ("git diff --check", False)):
                events = self.review_events()
                report = json.loads(events[2]["item"]["text"])
                report["commands"].append("git diff --check")
                events[2]["item"]["text"] = json.dumps(report)
                events.insert(2, dict(type="item.completed", item=dict(
                    type="command_execution", command=command, exit_code=0)))
                key = self.submit_review(merge_requested)
                with patch.object(reviews, "review", side_effect=lambda job: reviews.verdict(map(json.dumps, events), job)):
                    reviews.worker(self.pid, key)
                job = self.project()["reviews"][key]
                if merge_requested:
                    self.assertEqual(job["state"], "Unverified checks")
                    self.assertFalse(job["passed"])
                    self.assertIn("No matching execution · git diff --check", reviews.report(job))
                    self.assertNotIn("Owner action", reviews.report(job))
                    feedback.assert_not_called()
                else:
                    self.assertEqual(job["state"], "Passed")
            verify.assert_not_called()
            merge.assert_not_called()

    def test_supervisor_failure_requests_owner_fix_without_merging(self):
        with self.review_setup(), patch.object(reviews, "review", side_effect=self.mock_review), \
                patch.object(reviews, "verify_tests", return_value=False), patch.object(att, "run") as api, \
                patch.object(reviews.composer, "deliver") as send, \
                patch.object(reviews.delivery, "outcome", return_value={"status": "verified received"}):
            key = self.submit_review()
            reviews.worker(self.pid, key)
            job = self.project()["reviews"][key]
            api.assert_not_called()
            self.assertEqual(job["state"], "Supervisor tests failed")
            self.assertIn("Owner action", reviews.report(job))
            send.assert_called_once_with(self.sid, "b3", 3,
                                         f"rex-project reviews {key} · Fix, test, push for re-review. No merge.",
                                         "33333333-3333-3333-3333-333333333333", transition=ANY)
            self.assertIn("two verified received", job["feedback"])

    def test_supervised_tests_use_trusted_argv_and_block_failures(self):
        with self.review_setup(), patch.object(reviews, "review", side_effect=self.mock_review), \
                patch.object(reviews, "checkout") as checkout, patch.object(att, "run") as api, \
                patch.object(reviews, "feedback", return_value="unsent"):
            for code in (1, 0):
                key = self.submit_review()
                api.return_value = json.dumps(dict(merged=True, sha="abc"))
                with patch.object(subprocess, "Popen") as launch:
                    child = launch.return_value.__enter__.return_value
                    child.poll.return_value = child.returncode = code
                    reviews.worker(self.pid, key)
                    launch.assert_called_once()
                    self.assertEqual(launch.call_args.args[0], ["codex", "sandbox", "-P", ":workspace", "--", "make", "test"])
                    self.assertEqual(launch.call_args.kwargs["cwd"], checkout.call_args.args[1])
                    self.assertNotEqual(str(checkout.call_args.args[1]), self.repo)
                job = self.project()["reviews"][key]
                self.assertIn(f"exit {code}", job["verification"])
                self.assertEqual(job["state"], "Supervisor tests failed" if code else "Merged")
                self.assertEqual(api.call_count, 0 if code else 1)
            api.reset_mock()
            plan = db.ROOT / "review-tests.json"
            for changed in (True, False):
                key = self.submit_review()
                if changed:
                    plan.unlink()
                reviews.worker(self.pid, key)
                self.assertIn("trusted test plan", self.project()["reviews"][key]["error"])
            api.assert_not_called()

    def test_background_reviews_start_from_both_pr_panels(self):
        with self.review_setup():
            self.pr.update(title="Fix", owners=["Author"], stale=False, ci="No checks", review="No review")
            for panel in ("P", "\t"):
                for key in ("v", "M"):
                    ui = board.Board.__new__(board.Board)
                    ui.screen, ui.refresh_prs, ui.paint, ui.put = Mock(), Mock(), Mock(), Mock()
                    ui.loading_prs = None
                    ui.screen.getmaxyx.return_value = (25, 100)
                    ui.screen.get_wch.side_effect = [panel, key, *(["y"] if key == "M" else []), "i", "q", "X", "\x1b", "q"]
                    with patch.object(board, "rows", return_value=[]), \
                            patch.object(subprocess, "Popen", return_value=Mock(pid=os.getpid())) as launch:
                        ui.board(self.pid, None)
                        launch.assert_called_once()
                    job = self.project()["reviews"][launch.call_args.args[0][-1]]
                    self.assertEqual(job["merge"], key == "M")
                    self.assertEqual(job["state"], "Cancelled")
                    self.assertIn("Review report", " ".join(c.args[2] for c in ui.put.call_args_list))

    @contextmanager
    def completed_chat(self):
        with self.review_setup(), patch.object(chat.agents, "CODEX", self.home / "codex"):
            key = self.submit_review()
            with db.edit() as data:
                job = data[self.pid]["reviews"][key]
                job.update(state="Merged", summary="Done", thread=self.review_events()[0]["thread_id"])
            folder = chat.agents.CODEX / "sessions/2026/01/01"
            folder.mkdir(parents=True)
            path = folder / f"rollout-test-{job['thread']}.jsonl"
            path.write_text(json.dumps(dict(payload=dict(id=job["thread"], source="exec", forked_from_id=job["agent"]["thread"]))))
            yield job, path

    def test_chat_reuses_fork_and_detached_revision_across_devices_and_reopen(self):
        with self.completed_chat() as (job, path):
            initial = self.project()
            cli.git(self.repo, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                    "commit", "--allow-empty", "-m", "new head")
            windows, launches, selections = {}, [], []
            pane = dict(window="chat1", id="block:review", codex=True, pid=44)
            sibling = dict(pane, id="block:other", pid=77)
            focuses = []
            def create(*args):
                if args[0] == "-C":
                    focuses.append(args)
                    return
                launches.append(args)
                wid = "chat" + str(len(launches))
                windows[wid] = {}
                return json.dumps(dict(window_id=wid))
            def select(sid, wid):
                selections.append((cli.board_client.get(), sid, wid))
            with patch.object(cli, "windows", return_value=windows), patch.object(cli, "rex", side_effect=create), \
                    patch.object(roles, "snapshot", return_value=[sibling, pane]), \
                    patch.object(chat.agents, "writers", return_value={44: chat.agents.Writer(job["thread"], path)}), \
                    patch.object(cli, "select_window", side_effect=select), patch.object(reviews, "merge") as merge:
                with ThreadPoolExecutor(2) as pool:
                    list(pool.map(lambda client: chat.open_chat(self.pid, job["id"], client),
                                  ["client:phone", "client:mac"]))
                self.assertCountEqual(selections, [(c, self.sid, "chat1") for c in ("client:phone", "client:mac")])
                focus, = focuses
                self.assertEqual(focus, ("-C", ANY, "focus", "-s", self.sid, pane["id"]))
                launch, = launches
                # Exercise the login shell with the real dotfiles wrapper loaded.
                binary = self.home / "codex-bin"
                binary.mkdir()
                fake = binary / "codex"
                fake.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
                fake.chmod(0o700)
                with (self.home / ".zshrc").open("a") as rc:
                    rc.write('export PATH="$HOME/codex-bin:$PATH"\n')
                argv = subprocess.check_output(launch[launch.index("/bin/zsh"):], text=True).splitlines()
                self.assertEqual(argv, list(launch[launch.index("rex-reviewer")+1:]))
                self.assertEqual(argv.count("--no-daemon"), 1)
                self.assertIn("--focus=false", launch)
                self.assertIn("resume", launch)
                self.assertIn("read-only", launch)
                self.assertEqual(launch[-1], job["thread"])
                self.assertNotIn(job["agent"]["thread"], launch)
                root = launch[launch.index("-C")+1]
                self.assertEqual(root, launch[launch.index("-c")+1])
                self.assertNotEqual(root, self.repo)
                self.assertEqual(cli.git(root, "rev-parse", "HEAD"), job["head"])
                self.assertEqual(cli.git(root, "branch", "--show-current"), "")
                windows.clear()
                changed = Path(root) / "untracked"
                changed.write_text("preserve")
                with self.assertRaisesRegex(ValueError, "checkout changed"):
                    chat.open_chat(self.pid, job["id"], "client:phone")
                self.assertEqual(changed.read_text(), "preserve")
                changed.unlink()
                chat.open_chat(self.pid, job["id"], "client:phone")
                self.assertEqual(launches, [launch, launch])
                self.assertEqual(selections[-1][-1], "chat2")
                merge.assert_not_called()
            after = self.project()
            self.assertEqual(after["reviews"][job["id"]].pop("chat_window"), "chat2")
            self.assertEqual(after, initial)

    def test_chat_rejects_changed_or_missing_checkout_under_live_reviewer(self):
        with self.completed_chat() as (job, _), patch.object(cli, "windows", return_value={"chat": {}}), \
                patch.object(chat, "reviewer_block", return_value="block:review"), \
                patch.object(cli, "select_window") as select, patch.object(cli, "rex") as rex:
            with db.edit() as data:
                data[self.pid]["reviews"][job["id"]]["chat_window"] = "chat"
            directory = db.ROOT / self.pid / "review-chats" / job["id"]
            directory.mkdir(parents=True)
            root = chat.checkout(self.project(), job, directory)

            def rejected(reason="checkout changed"):
                with self.assertRaisesRegex(ValueError, reason):
                    chat.open_chat(self.pid, job["id"], "client:phone")
                select.assert_not_called()
                rex.assert_not_called()

            dirty = root / "local"
            dirty.write_text("preserve")
            rejected()
            self.assertEqual(dirty.read_text(), "preserve")
            dirty.unlink()
            cli.git(root, "switch", "-c", "attached")
            rejected()
            cli.git(root, "switch", "--detach")
            cli.git(root, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                    "commit", "--allow-empty", "-m", "different revision")
            rejected()
            root.rename(directory / "moved")
            rejected("checkout missing")
            self.assertFalse(root.exists())

    def test_chat_rechecks_exec_writer_after_new_or_reviewer_pane_close(self):
        with self.completed_chat() as (job, path), patch.object(cli, "windows", return_value={"chat": {}}), \
                patch.object(cli, "select_window") as select, patch.object(cli, "rex") as rex:
            with db.edit() as data:
                data[self.pid]["reviews"][job["id"]]["chat_window"] = "chat"
            pane = dict(window="chat", id="block:review", codex=True, pid=44)
            other = dict(pane, id="block:sibling", pid=55)
            locks = chat.agents.CODEX / "thread-writer-locks"
            def files(rollout, thread):
                return f"n{rollout}\nn{locks}/{thread}.lock\n"
            original = files(path, job["thread"])
            replacement = job["agent"]["thread"]
            new_path = path.with_name(f"rollout-new-{replacement}.jsonl")
            new_path.write_text(json.dumps(dict(payload=dict(id=replacement, source="cli"))))
            switched = files(new_path, replacement)
            def visit(panes, records):
                with patch.object(roles, "snapshot", return_value=panes), patch.object(chat, "validate_checkout"), \
                        patch.object(att, "run", side_effect=["44 1 codex\n55 1 codex", records, records]):
                    chat.open_chat(self.pid, job["id"], "client:phone")
            for panes, records in [([pane], "p44\n" + switched),
                                   ([other], "p55\n" + switched),
                                   ([pane], "p44\n" + original + f"n{locks}/{replacement}.lock\n")]:
                with self.assertRaisesRegex(ValueError, "pane unavailable"):
                    visit(panes, records)
            select.assert_not_called()
            rex.assert_not_called()
            # Navigation can identify the exec fork without making it a delivery target.
            self.assertIsNone(chat.agents.writer({path, locks / (job["thread"] + ".lock")}))
            visit([other, pane], "p44\n" + original + "p55\n" + switched)
            select.assert_called_once_with(self.sid, "chat")
            rex.assert_called_once_with("-C", "client:phone", "focus", "-s", self.sid, pane["id"])
            path.unlink()
            with self.assertRaisesRegex(ValueError, "thread missing"):
                visit([other], "p55\n" + switched)
            self.assertEqual(select.call_count, 1)

    def test_chat_refuses_unverified_forks_busy_writers_and_missing_revisions(self):
        with self.completed_chat() as (job, path), patch.object(cli, "rex") as rex:
            def attempt(reason):
                with self.assertRaisesRegex(ValueError, reason):
                    chat.open_chat(self.pid, job["id"], "client:phone")
            lock = chat.agents.CODEX / "thread-writer-locks" / (job["thread"] + ".lock")
            lock.parent.mkdir()
            with lock.open("w") as writer:
                chat.fcntl.flock(writer, chat.fcntl.LOCK_EX)
                attempt("in use")
            with db.edit() as data:
                data[self.pid]["reviews"][job["id"]]["head"] = "f"*40
            with patch.dict(os.environ, GIT_ALLOW_PROTOCOL="file"):
                attempt("revision unavailable")
            path.write_text(json.dumps(dict(payload=dict(id=job["thread"], forked_from_id="wrong"))))
            attempt("unverifiable")
            path.unlink()
            attempt("missing")
            rex.assert_not_called()

    def test_chat_from_preview_pr_list_and_report(self):
        with self.completed_chat() as (job, _), patch.object(board, "rows", return_value=[]):
            ui = board.Board.__new__(board.Board)
            ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
            ui.paint, ui.draw_prs, ui.put = Mock(), Mock(), Mock()
            ui.screen.getmaxyx.return_value = (24, 80)
            pool = Mock()
            pool.submit.return_value.done.return_value = True
            def keys():
                for key in ("\t", "P", "i"):
                    yield key
                    token, mode = ui.input_path.read_text().splitlines()
                    self.assertEqual(mode, "i" if key == "i" else "pr")
                    yield from f"\x1d{token} client:phone c\x1d"
                yield from ["q", "q", "q"]
            ui.screen.get_wch.side_effect = keys()
            ui.board(self.pid, pool)
            self.assertEqual([c.args for c in pool.submit.call_args_list],
                             [(chat.open_chat, self.pid, job["id"], "client:phone")]*3)
            self.assertIn("Open reviewer in Codex", [c.args[2] for c in ui.put.call_args_list])

    def test_chat_stays_in_pr_list_until_codex_can_resume(self):
        with self.review_setup(), patch.object(board, "rows", return_value=[]):
            key = self.submit_review()
            with self.assertRaisesRegex(ValueError, "Starting"):
                chat.open_chat(self.pid, key, "client:mac")
            ui = board.Board.__new__(board.Board)
            ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
            ui.paint, ui.draw_prs, ui.put = Mock(), Mock(), Mock()
            ui.screen.getmaxyx.return_value = (24, 80)
            ui.draw_panel = Mock(return_value=0)
            pool = Mock()
            pool.submit.return_value.done.return_value = True

            def keys():
                yield "P"
                yield "c"
                self.assertIn("Review in progress", ui.notice)
                pool.submit.assert_not_called()
                with db.edit() as data:
                    data[self.pid]["reviews"][key].update(state="Passed", summary="Done")
                yield from f"\x1d{ui.input_token} client:mac c\x1d"
                yield from ["q", "q"]

            ui.screen.get_wch.side_effect = keys()
            ui.board(self.pid, pool)
            ui.draw_panel.assert_not_called()
            pool.submit.assert_called_once_with(chat.open_chat, self.pid, key, "client:mac")

    def test_review_report_and_cancel_in_pr_list(self):
        with self.review_setup():
            key = self.submit_review()
            self.pr.update(title="Fix", owners=["Author"], stale=False, ci="No checks", review="No review")
            ui = board.Board.__new__(board.Board)
            ui.screen, ui.refresh_prs, ui.paint, ui.put = Mock(), Mock(), Mock(), Mock()
            ui.loading_prs = None
            ui.screen.getmaxyx.return_value = (25, 100)
            ui.screen.get_wch.side_effect = ["P", "i", "q", "X", "q", "q"]
            with patch.object(board, "rows", return_value=[]):
                ui.board(self.pid, None)
            rendered = " ".join(c.args[2] for c in ui.put.call_args_list)
            self.assertIn("Review report", rendered)
            self.assertIn(key, rendered)
            self.assertEqual(self.project()["reviews"][key]["state"], "Cancelled")

    def test_overview_moves_inactive_tasks_and_keeps_selection(self):
        p = self.project()
        plan = db.propose(p, "plan", "Next", self.repo, "main")
        session = dict(label="demo", panes=[])
        closed = home.task_row(session, self.first)
        live = dict(closed, panes=[dict(codex=True)], state="done")
        planned = home.task_row(session, plan)
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.screen.get_wch.side_effect = ["r", "q"]
        ui.loading_prs = None
        ui.refresh_prs, ui.paint, ui.put = Mock(), Mock(), Mock()
        with patch.object(board, "rows", side_effect=[[live, planned], [closed, planned]]):
            ui.board(self.pid, None)
        self.assertEqual(ui.paint.call_args_list[0].args[1:3], ([live, planned], 0))
        self.assertEqual(ui.paint.call_args.args[1:3], ([planned, closed], 1))
        for state in ("finished", "cancelled", "detached"):
            row = dict(closed, task=dict(self.first, finished=state), compact_pr="#12", alert=False)
            self.assertTrue(board.inactive(row))
            ui.put.reset_mock()
            ui.task_list(p, [planned, row], 0, 90, 2, 0)
            fields = {c.args[2]: c.args[4] for c in ui.put.call_args_list if c.args[0] == 5}
            self.assertEqual(fields["one"], 2)
            self.assertEqual(fields["○ " + state], 2)
            self.assertEqual(fields["#12"], 2)

    def test_overview_pr_numbers_and_colors(self):
        p = self.project()
        cli.git(self.repo, "remote", "add", "origin", "git@github.com:Org/App.git")
        prs = [dict(number=n, url=f"https://github.com/{repo}/pull/{n}", state=state)
               for n, repo, state in [(1, "org/app", "MERGED"), (2, "fork/app", "OPEN"),
                                      (3, "org/lib", "CLOSED")]]
        prs[1].update(isDraft=False, mergeStateStatus="CLEAN", mergeable="MERGEABLE",
                      checksState="PASSED", reviewPending=False)
        snapshot = dict(prs=prs, stale=False)
        with patch.object(roles, "snapshot", return_value=[]), patch.object(board.agents, "annotate"), \
             patch.object(home, "sync_tabs"), patch.object(att, "read_snapshot", return_value=snapshot):
            row, = board.rows(p)
        parts = board.pr_parts(p, row)
        self.assertEqual("".join(text for text, _ in parts), "#1, #2 (fork/app), #3 (org/lib)")
        self.assertEqual([color for text, color in parts if text.startswith("#")], [6, 5, 2])
        self.assertEqual(board.pr_color(dict(prs[1], mergeable="CONFLICTING")), 3)
        self.assertEqual(board.pr_color(dict(prs[1], attention=True)), 3)
        self.assertEqual(board.pr_color(dict(prs[1], isDraft=True)), 0)
        self.assertEqual(board.pr_color(dict(state="OPEN")), 2)
        row["snapshot"]["stale"] = True
        self.assertEqual(set(color for _, color in board.pr_parts(p, row)), {2})

    def test_pr_list_colors_match_overview(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put, ui.loading_prs = Mock(), Mock(), None
        ui.notice = ""
        for case in json.loads((ROOT / "tests/rex-pr-status.json").read_text()):
            for pr, status in zip(case["prs"], case["statuses"], strict=True):
                item = dict(pr, stale=case["stale"], owners=["one"], title="Example")
                ui.pr_snapshot = dict(prs=[item], stale=case["stale"])
                for width in (48, 100):
                    with self.subTest(case=case["name"], width=width):
                        ui.put.reset_mock()
                        ui.screen.getmaxyx.return_value = (20, width)
                        ui.draw_prs([item], False, 0)
                        line = next(c for c in ui.put.call_args_list if "#" in c.args[2])
                        self.assertEqual(line.args[4], att.PR_COLORS[status])
                        self.assertEqual(board.pr_color(item), line.args[4])

    def test_overview_scroll_selected_cells(self):
        p = self.project()
        row = home.task_row(dict(label="demo", panes=[]), self.first)
        row["task"]["tab"] = "長い名前" * 8 + "tail"
        row["snapshot"] = dict(stale=False, prs=[
            dict(number=12, state="OPEN", url="https://github.com/org/other/pull/12")])
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put, ui.refresh_prs = Mock(), Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 40)
        ui.loading_prs = None
        ui.screen.get_wch.side_effect = [board.curses.KEY_RIGHT]*30 + [board.curses.KEY_LEFT, "j", "q"]
        frames = []

        def paint(project, items, index, groups):
            ui.put.reset_mock()
            ui.task_list(project, items, index, 32, 2, 0)
            frames.append("".join(c.args[2] for c in ui.put.call_args_list if c.args[0] == 4))

        ui.paint = paint
        with patch.object(board, "rows", return_value=[row]):
            ui.board(self.pid, None)
        self.assertIn("長い", frames[0])
        self.assertIn("tail", frames[-3])
        self.assertIn("other)", frames[-3])
        self.assertNotIn("tail", frames[-2])
        self.assertEqual(frames[0], frames[-1])

    def test_overview_auto_scroll_claimed_status(self):
        p = self.project()
        owner = p["tasks"][0]
        owner["name"] = "add-rex-pr-keybindings"
        plan = db.propose(p, "project-pr-view", "PR view", self.repo, "main")
        plan["claimed_by"] = owner["id"]
        row = home.task_row(dict(label="demo", panes=[]), plan)
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put, ui.refresh_prs = Mock(), Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.loading_prs = None
        frames = []

        def paint(project, items, index, groups):
            ui.put.reset_mock()
            ui.task_list(project, items, index, 72, 1, 0)
            frames.append("".join(c.args[2] for c in ui.put.call_args_list if c.args[0] == 4))

        ui.paint = paint
        limit = len("● Claimed by add-rex-pr-keybindings") - 17
        tick = board.curses.error()
        ui.screen.get_wch.side_effect = [tick]*(limit+1) + [board.curses.KEY_RIGHT, tick, "j", tick, "q"]
        with patch.object(db, "read", return_value={self.pid: p}), patch.object(board, "rows", return_value=[row]):
            ui.board(self.pid, None)
        self.assertIn("Claimed by", frames[0])
        self.assertIn("keybindings", frames[limit])
        self.assertEqual(frames[limit+1], frames[0])
        self.assertEqual(frames[-4], frames[-3])
        self.assertEqual(frames[-2:], frames[:2])
        ui.screen.timeout.assert_any_call(1200)
        ui.screen.timeout.assert_any_call(180)

    def test_pr_task_tab_targets_selected_owner_on_initiating_device(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
        ui.paint, ui.draw_prs = Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        first = dict(task=self.first, panes=[{}], block="b1", pr="")
        # A hidden owner must still be reachable from the project-wide PR list.
        second = dict(first, task=dict(self.first, name="two", window="w2", labels=["Backburner"]),
                      block="b2", state="blocked", alert=False)
        with db.edit() as data:
            data[self.pid]["hidden_labels"] = ["Backburner"]
        prs = [dict(state="OPEN", url="pr/1", tasks=["one"]),
               dict(state="OPEN", url="pr/2", tasks=["two"]),
               dict(state="MERGED", url="pr/3", tasks=["one", "two"], number=3)]

        def keys():
            for shortcut, client in [("\t", "phone"), ("P", "mac")]:
                yield shortcut
                yield "j" if shortcut == "\t" else "\t"
                token, mode = ui.input_path.read_text().splitlines()
                self.assertEqual(mode, "pr")
                yield from f"\x1d{token} client:{client} t\x1d"
                yield "\x1b"
            yield "q"

        ui.screen.get_wch.side_effect = keys()
        with patch.object(board, "rows", return_value=[first, second]), patch("curses.endwin"), \
                patch.object(att, "project_snapshot", return_value=dict(prs=prs, stale=False)), \
                patch.object(home, "choose", return_value="one") as choose, patch.object(att, "visit_block") as visit, \
                patch.object(cli, "select_window", side_effect=lambda *a: clients.append(cli.board_client.get())) as select:
            clients = []
            ui.board(self.pid, None)
            ui.open_pr_tab(self.project(), [dict(first, panes=[])], prs[0], "client:mac")
        self.assertIn("No open task tab", ui.notice)
        choose.assert_called_once_with(["one", "two"], ANY)
        self.assertEqual(clients, ["client:phone", "client:mac"])
        self.assertEqual([c.args for c in select.call_args_list], [(self.sid, "w2"), (self.sid, "w1")])
        self.assertEqual([c.args for c in visit.call_args_list], [(self.sid, "b2", "w2"), (self.sid, "b1", "w1")])
        self.assertIsNone(cli.board_client.get())

    def test_overview_merge_cancel_receives_plain_n_in_both_pr_lists(self):
        pr = dict(state="OPEN", number=42, url="https://github.com/example/app/pull/42")
        for shortcut in ("\t", "P"):
            with self.subTest(shortcut=shortcut):
                ui = board.Board.__new__(board.Board)
                ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
                ui.paint, ui.draw_prs, ui.put = Mock(), Mock(), Mock()
                ui.screen.getmaxyx.return_value = (24, 80)

                def keys():
                    self.assertTrue(ui.input_path.exists())
                    yield shortcut
                    yield "M"
                    # A published owner makes Rex wrap n in a client action frame.
                    self.assertFalse(ui.input_path.exists())
                    yield "n"
                    self.assertEqual(ui.notice, "Cancelled")
                    yield "\x1b"
                    self.assertTrue(ui.input_path.exists())
                    yield "q"

                def request(p, selected, merge, confirm):
                    self.assertTrue(merge)
                    self.assertFalse(confirm(selected, "lead", "a"*40, "main"))
                    return "Cancelled", False

                ui.screen.get_wch.side_effect = keys()
                with patch.object(board, "rows", return_value=[]), \
                        patch.object(att, "project_snapshot", return_value=dict(prs=[pr], stale=False)), \
                        patch.object(roles, "request_review", side_effect=request) as review:
                    ui.board(self.pid, None)
                review.assert_called_once()

    def test_overview_tab_reviews_cached_pr_and_scrolls_past_ten(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
        ui.screen.getmaxyx.return_value = (30, 160)
        prs = [dict(state="OPEN", number=i, title="Feature", owners=["one"], url=f"pr/{i}",
                    isDraft=i == 1, checksState="PENDING", stale=i == 2) for i in range(12)]
        ui.screen.get_wch.side_effect = ["\t", *["j"]*11, "M", "v", board.curses.error(), "q"]
        ui.draw_prs = Mock()
        with patch.object(board, "rows", return_value=[]), patch("curses.color_pair", return_value=0), \
                patch.object(att, "project_snapshot", return_value=dict(prs=prs, stale=False)) as snapshot, \
                patch.object(roles, "request_review", side_effect=[("Cancelled", False), ("✓ Sent", True)]) as request:
            ui.board(self.pid, None)
        snapshot.assert_called_once()
        ui.draw_prs.assert_not_called()
        self.assertEqual([(c.args[1], c.args[2], c.args[3]) for c in request.call_args_list],
                         [(prs[-1], True, ui.confirm_merge), (prs[-1], False, ui.confirm_merge)])
        output = "\n".join(c.args[2] for c in ui.screen.addstr.call_args_list)
        for label in ("🟡 #0", "⚪ #1", "Open PRs · 12/12", "🟡 #11", "Cancelled", "✓ Sent"):
            self.assertIn(label, output)
        self.assertNotIn("🟡 #2", output)
        self.assertEqual(ui.notice, "")

    def test_overview_tab_and_escape_restore_task_focus_on_small_screens(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.refresh_prs, ui.loading_prs = Mock(), Mock(), None
        ui.screen.getmaxyx.return_value = (11, 32)
        pr = dict(state="OPEN", number=42, title="Feature", owners=["one"], url="pr/42")
        ui.screen.get_wch.side_effect = ["\t", "\n", "\t", "\t", "\x1b", "v", "q", "q"]
        ui.draw_panel = Mock(return_value=0)
        with patch.object(board, "rows", return_value=[]), patch("curses.color_pair", return_value=0), \
                patch.object(att, "project_snapshot", return_value=dict(prs=[pr], stale=False)), \
                patch.object(att, "browse_pr") as browse, patch.object(roles, "request_review") as request:
            ui.board(self.pid, None)
        browse.assert_called_once_with(pr["url"])
        request.assert_not_called()
        ui.draw_panel.assert_called_once_with(ANY, ANY, "v", 0)
        self.assertTrue(any("#42" in c.args[2] for c in ui.screen.addstr.call_args_list))

    def test_overview_previews_newest_open_prs_with_owners(self):
        p = self.project()
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.notice = Mock(), ""
        items = [home.task_row(dict(label="demo", panes=[]), self.first)] * 15
        prs = [dict(number=i, title=f"Feature {i}", owners=[f"Agent {i}"],
                    state="MERGED" if i == 13 else "OPEN") for i in range(13, 0, -1)]
        ui.pr_snapshot = dict(prs=prs, stale=False)
        for h, w, count in [(18, 80, 3), (24, 80, 6), (30, 160, 10), (42, 80, 10), (60, 160, 10)]:
            ui.screen.getmaxyx.return_value = h, w
            frame = [[" "] * w for _ in range(h)]
            def draw(y, x, text, style):
                self.assertTrue(0 <= y < h and 0 <= x <= w-len(text))
                frame[y][x:x+len(text)] = text
            ui.screen.addstr.side_effect = draw
            with patch("curses.color_pair", return_value=0):
                ui.paint(p, items, 0, board.actions(p, items[0]))
            result = "\n".join("".join(row) for row in frame)
            self.assertIn(f"Open PRs · … {12-count} more", result)
            for i in range(12, 12-count, -1):
                self.assertIn(f"#{i}  Feature {i}", result)
                self.assertIn(f"Agent {i}", result)
            self.assertNotIn("Feature 13", result)
            self.assertNotIn(f"Feature {12-count}", result)
            self.assertIn("Selected task", result)
            if w == 160:
                self.assertIn("Project activity", result)

    def test_overview_layout(self):
        p = self.project()
        lead = db.propose(p, "lead", "Coordinate", "/example/second", "main", lead=True)
        lead["tab"] = "Long title " * 12
        items = [home.task_row(dict(label="demo", panes=[]), t) for t in p["tasks"]]
        items[-1].update(pr="#42 Open", compact_pr="#42")
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.notice = ""
        for h, w in [(18, 52), (24, 80), (25, 114), (42, 206)]:
            with self.subTest(width=w), patch("curses.color_pair", return_value=0):
                ui.screen.getmaxyx.return_value = h, w
                frame = [[" "] * w for _ in range(h)]

                def draw(y, x, text, style):
                    self.assertLess(y, h)
                    self.assertLessEqual(x + len(text), w)
                    frame[y][x:x+len(text)] = text

                ui.screen.addstr.side_effect = draw
                ui.paint(p, items, 1, board.actions(p, items[1]))
                lines = ["".join(line) for line in frame]
                selected = next(line for line in lines if "▸" in line)
                for part in ("Lead", "Planned", "#42"):
                    self.assertIn(part, selected)
                self.assertNotIn("second", selected)
                self.assertNotIn("REPOSITORY", lines[3])
                self.assertIn("v Project details", "\n".join(lines))
                self.assertIn("? More", "\n".join(lines))
                self.assertNotIn("revise", "\n".join(lines))
                self.assertIn(lead["branch"], "\n".join(lines))
                self.assertIn("╭─ Tasks · 2 of 2", lines[2])
                self.assertIn("╭─ Selected task", "\n".join(lines))
                if w == 206:
                    self.assertIn("╭─ Project activity", lines[2])
                    self.assertGreater(lines[3].index("STATUS") - lines[3].index("TASK"), 50)
                    self.assertEqual(selected.count("│"), 4)

    def test_activity_collapses_launch_steps_without_changing_history(self):
        p = self.project()
        p["tasks"][0]["tab"] = "First task"
        messages = ["Planned one", "Created worktree one", "Launched one",
                    "one · Finished the layout", "Decision · Keep one"]
        p["events"] = [dict(at=i, message=m) for i, m in enumerate(messages)]
        self.assertEqual(list(board.recent_activity(p)), [
            (4, "Decision · Keep one", ""), (3, "First task", "Finished the layout"),
            (2, "Launched First task", "")])
        self.assertEqual(len(p["events"]), 5)

    def test_claim_across_repos_and_complete(self):
        with db.edit() as data:
            p = data[self.pid]
            db.mark_ready(p, db.find(p, "one"))
            plan = db.propose(p, "view", "PR view", "/other", "main")
            db.propose(p, "next", "Follow up", self.repo, "main", ["view"])
        here = dict(session_id=self.sid, window_id="w1")
        with patch.object(cli, "identity", return_value=here), patch("builtins.print") as output:
            for _ in range(2):
                cli.run(cli.parser().parse_args(["claim", "view"]))
            cli.run(cli.parser().parse_args(["show", "view"]))
            self.assertEqual(json.loads(output.call_args.args[0])["claimant"], "one")
            p = self.project()
            row = dict(task=db.find(p, "view"), panes=[], pr="")
            self.assertNotIn("root", row["task"])
            self.assertIn("Claimed by one", board.describe(p, row))
            self.assertIn("Claimed by one", db.context(p))
            self.assertEqual(set(board.actions(p, row)["Selected task"]), {"t", "C", "F"})
            self.assertEqual(db.blockers(p, db.find(p, "next")), ["view"])
            with self.assertRaisesRegex(ValueError, "Claimed"):
                cli.launch(self.pid, "view")
            with self.assertRaisesRegex(ValueError, "Claimed"):
                cli.revise(self.pid, "view", "new", None)
            with self.assertRaisesRegex(ValueError, "Claimed"):
                db.propose(p, "stack", "Stack", "/other", plan["branch"])
            cli.run(cli.parser().parse_args(["complete", "view"]))
        p = self.project()
        self.assertFalse(db.blockers(p, db.find(p, "next")))
        self.assertIn("Completed by one", db.context(p))

    def test_competing_claims_and_release(self):
        with db.edit() as data:
            p = data[self.pid]
            second = db.propose(p, "two", "Second", self.repo, "main")
            second.update(window="w2", root="/second")
            db.propose(p, "view", "PR view", self.repo, "main")

        def claim(name):
            try:
                with db.edit() as data:
                    p = data[self.pid]
                    db.change_claim(p, db.find(p, "view"), db.find(p, name), "claim")
                return True
            except ValueError as exc:
                self.assertIn("Claimed by", str(exc))
                return False

        with ThreadPoolExecutor(2) as pool:
            self.assertEqual(sum(pool.map(claim, ["one", "two"])), 1)
        p = self.project()
        plan = db.find(p, "view")
        other = next(t for t in p["tasks"] if t.get("root") and t["id"] != plan["claimed_by"])
        with self.assertRaisesRegex(ValueError, "Only the claiming"):
            db.change_claim(p, plan, other, "release")
        here = dict(session_id=self.sid, window_id=other["window"])
        with patch("builtins.print") as output:
            for _ in range(2):
                db.project_notice(here, joined=True)
            self.assertEqual(sum("claimed view" in c.args[0] for c in output.call_args_list), 1)
        ui = board.Board.__new__(board.Board)
        with patch.object(cli, "ask", return_value="y"):
            ui.perform(p, dict(task=plan), "C")
        self.assertNotIn("claimed_by", db.find(self.project(), "view"))
        with patch.object(cli, "windows", return_value=["w1"]), patch.object(home, "choose", return_value="one"):
            ui.perform(p, dict(task=db.find(self.project(), "view")), "C")
        self.assertEqual(db.find(self.project(), "view")["claimed_by"], self.first["id"])

    def test_overview_one_enter_launches_saved_plan_without_prompt(self):
        key = cli.plan(self.pid, "two", "Second", self.repo, "main", [])
        row = dict(task=db.find(self.project(), key), panes=[], pr="")
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.paint, ui.refresh_prs = Mock(), Mock(), Mock()
        ui.loading_prs = None
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.screen.get_wch.side_effect = ["\n", "q"]
        with patch.object(board, "rows", return_value=[row]), patch("curses.endwin"), \
                patch.object(cli, "ask") as ask, patch.object(cli, "launch") as launch:
            ui.board(self.pid, None)
        ask.assert_not_called()
        launch.assert_called_once_with(self.pid, key)

    def test_overview_enter_confirms_restart_but_jumps_to_live_task(self):
        ui = board.Board.__new__(board.Board)
        row = dict(task=self.first, panes=[], block="block")
        with patch.object(cli, "ask", side_effect=["n", "y"]) as ask, \
                patch.object(cli, "launch") as launch, patch.object(cli, "select_window") as jump, \
                patch.object(subprocess, "run") as run:
            ui.perform(self.project(), row, "\n")
            launch.assert_not_called()
            ui.perform(self.project(), row, "\n")
            row["panes"] = [dict(codex=True)]
            jump.side_effect = subprocess.CalledProcessError(1, "rex")
            with self.assertRaises(subprocess.CalledProcessError):
                ui.perform(self.project(), row, "\n")
            run.assert_not_called()
            jump.side_effect = None
            jump.reset_mock()
            ui.perform(self.project(), row, "\n")
            run.assert_called_once_with(
                ["rex", "do", "-s", self.sid, str(ROOT / ".config/rex/attention.lua"),
                 "visit=" + self.sid, "block=block", "window=w1"], stdout=subprocess.DEVNULL)
        self.assertEqual(ask.call_count, 2)
        launch.assert_called_once_with(self.pid, self.first["id"])
        jump.assert_called_once_with(self.sid, self.first["window"])

    def test_overview_actions_follow_selection(self):
        p = self.project()
        plan = db.propose(p, "two", "Second", self.repo, "main", ["one"])
        row = dict(task=plan, panes=[], pr="")
        groups = board.actions(p, row)
        self.assertEqual(set(groups["Selected task"]), {"t", "E", "x"})
        self.assertIn("project lead", groups["Project"]["L"])
        self.assertEqual(groups["Project"]["+"], "Add existing session")
        self.assertIn("A", groups["Planning"])
        p["tasks"][0]["ready"] = True
        self.assertIn("Enter", board.actions(p, row)["Selected task"])
        row.update(task=p["tasks"][0], panes=[dict(codex=True)])
        with patch.object(cli, "confirm_close", None, create=True):
            self.assertEqual(set(board.actions(p, row)["Selected task"]), {"t", "Enter", "f", "B", "d", "D"})
        row["task"]["finished"] = "finished"
        self.assertEqual(set(board.actions(p, row)["Selected task"]), {"t"})

    def test_close_review_depends_on_live_task_and_cli(self):
        p = self.project()
        task = p["tasks"][0]
        row = dict(task=task, panes=[dict(codex=True)], pr="")
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        for root in (self.repo, str(self.home / "imported"), str(self.home / ".worktrees" / "task")):
            task["root"] = root
            with patch.object(cli, "confirm_close", None, create=True):
                self.assertEqual("x" in board.actions(p, row)["Selected task"], ".worktrees" in Path(root).parts)
            with patch.object(cli, "confirm_close", create=True) as review:
                self.assertEqual(board.actions(p, row)["Selected task"]["x"], "Review task closure")
                ui.screen.reset_mock()
                ui.perform(p, row, "x")
                self.assertEqual([c.args[0] for c in ui.screen.timeout.call_args_list], [-1, 900])
                review.assert_called_once_with(self.sid, "w1", screen=ui.screen)
                self.assertNotIn("x", board.actions(p, dict(row, panes=[]))["Selected task"])
                finished = dict(row, task=dict(task, finished="finished"))
                self.assertNotIn("x", board.actions(p, finished)["Selected task"])

    def test_overview_owns_keyboard_after_close_review(self):
        screen = Mock()
        with patch("curses.wrapper") as wrapper, patch.object(close_ui, "choose", return_value="") as choose:
            self.assertEqual(close_ui.confirm([], "Close tab", None, screen=screen), "")
            choose.assert_called_once_with(screen, [], "Close tab", "", False)
            wrapper.assert_not_called()

    def test_resize_screen_ignores_hidden_actions(self):
        row = dict(task=self.first, panes=[dict(codex=True)], pr="")
        for size in [(10, 80), (24, 31)]:
            ui = board.Board.__new__(board.Board)
            ui.screen = Mock()
            ui.screen.getmaxyx.return_value = size
            ui.screen.get_wch.side_effect = ["R", "?", "x", "f", "n", "q"]
            ui.loading_prs = None
            ui.refresh_prs, ui.put, ui.perform, ui.compose = Mock(), Mock(), Mock(), Mock()
            with patch.object(board, "rows", return_value=[row]), patch("curses.endwin"):
                ui.board(self.pid, None)
            ui.put.assert_called_with(0, 0, "Resize · q close", size[1])
            ui.perform.assert_not_called()
            ui.compose.assert_not_called()

    def test_project_details_and_more(self):
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.panel = 0  # Home stores its selected panel on the instance.
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.screen.get_wch.side_effect = ["?", "v", "e", "c", "j", "\x1b", "?", "\x1b", "q"]
        ui.refresh_prs, ui.put = Mock(), Mock()
        ui.loading_prs = None
        with patch.object(board, "rows", return_value=[]), patch("curses.endwin"), \
                patch.object(cli, "editor") as editor, patch.object(cli, "ask", return_value="Ship it"):
            ui.board(self.pid, None)
        editor.assert_called_once_with(self.pid)
        rendered = [call.args[2] for call in ui.put.call_args_list]
        for text in ("Brief", "Decisions", "- Ship it", "Planning", "Project", "one"):
            self.assertIn(text, rendered)
        self.assertEqual(self.project()["revision"], 1)

    def test_overview_lead_opens_menu(self):
        ui = board.Board.__new__(board.Board)
        p = self.project()
        with patch.object(roles, "choose") as choose:
            ui.perform(p, {"task": self.first}, "L")
        choose.assert_called_once_with(p, {"task": self.first})

    def test_overview_keeps_role_warning_above_tasks_until_resolved(self):
        p = self.project()
        t = p["tasks"][0]
        t.update(lead=True, role_change="current", role_notice="queued", tab="Explore")
        self.assertIn("pending", roles.notification_banner(p, t))
        t["role_notice"] = "draft"
        p["events"] = []
        ui = board.Board.__new__(board.Board)
        ui.screen = Mock()
        ui.screen.getmaxyx.return_value = (24, 80)
        ui.put = Mock()
        ui.notice = ""
        row = home.task_row(dict(label="demo", panes=[]), t)
        ui.paint(p, [row], 0, board.actions(p, row))
        ui.put.assert_any_call(1, 2, "Role message not sent · Check draft · Explore", 76, 3, bold=True)
        (db.ROOT / p["id"] / "brief.md").write_text("Project summary")
        ui.screen.getmaxyx.return_value = (42, 206)
        ui.paint(p, [row], 0, board.actions(p, row))
        ui.put.assert_any_call(1, 16, "Role message not sent · Check draft · Explore", 174, 3, bold=True)
        t["role_notice"] = "received"
        ui.paint(p, [row], 0, board.actions(p, row))
        ui.put.assert_any_call(1, 16, "Project summary", 174, 2)
        t["role_notice"] = "draft"
        other = dict(t, id="other", tab="Second", window="w2", role_notice="unknown")
        p["tasks"].append(other)
        self.assertIn("Check chat (+1) · Second", roles.notification_banner(p, other))
        other["role_notice"] = "queued"
        self.assertIn("Check draft (+1) · Explore", roles.notification_banner(p, other))
        t["finished"] = "detached"
        other.pop("window")
        self.assertEqual(roles.notification_banner(p, t), "")

    def test_late_delivery_cannot_overwrite_new_role_change(self):
        with db.edit() as data:
            data[self.pid]["tasks"][0].update(role_change="new", role_notice="queued")
        roles.save_result(self.pid, self.first["id"], "old", "draft", "stale warning")
        self.assertIn("pending", roles.notification_banner(self.project(), None))
        self.assertNotIn("stale warning", self.project()["events"][-1]["message"])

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

    def test_overview_yellow_task_names_mark_only_input_requests(self):
        p = self.project()
        db.decide(p, "Use tabs", None)
        task = p["tasks"][0]
        row = home.task_row(dict(label="demo", panes=[]), task)
        ui = Mock(horizontal=0)
        for state, seen, label, color in [
            ("done", 0, "one", 0),
            ("working", 0, "one", 0),
            ("blocked", 1, "◆ one", 3),
            ("blocked", 0, "◆ one", 3),
        ]:
            with self.subTest(state=state, seen=seen):
                task["seen"] = seen
                row.update(state=state, panes=[{}])
                ui.reset_mock()
                board.Board.task_list(ui, p, [row], 0, 100, 1, 0)
                ui.put.assert_any_call(4, 3, label, ANY, color, True)

        plan = db.propose(p, "two", "Second", self.repo, "main")
        row = home.task_row(dict(label="demo", panes=[]), plan)
        ui.reset_mock()
        board.Board.task_list(ui, p, [row], 0, 100, 1, 0)
        ui.put.assert_any_call(4, 3, "two", ANY, 0, True)
        ui.put.assert_any_call(4, ANY, "● Planned", ANY, 3, True)

        plan["after"] = [task["id"]]
        row = home.task_row(dict(label="demo", panes=[]), plan)
        ui.reset_mock()
        board.Board.task_list(ui, p, [row], 0, 100, 1, 0)
        ui.put.assert_any_call(4, 3, "two", ANY, 0, True)
        ui.put.assert_any_call(4, ANY, "● Waiting", ANY, 2, True)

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

    def test_interactive_names_are_automatic_and_unique(self):
        for _ in range(2):
            with patch.object(cli, "ask", side_effect=["Fix the picker"]) as ask:
                cli.ask_task(self.project(), planned=True)
                self.assertFalse(any("Tab name" in call.args[0] for call in ask.call_args_list))
        self.assertEqual([t["name"] for t in self.project()["tasks"]], ["one", "fix-the-picker", "fix-the-picker-2"])

    def test_one_prompt_launch_and_advanced(self):
        with patch.object(cli, "ask", side_effect=["Fix picker"]) as ask, patch.object(cli, "launch") as launch:
            cli.ask_task(self.project(), source_window="w1")
            ask.assert_called_once()
            task = db.find(self.project(), "fix-picker")
            launch.assert_called_once_with(self.pid, task["id"], source_window="w1")
            self.assertEqual(task["repo"], self.repo)
            self.assertEqual(task["base"], cli.default_base(self.repo))
            self.assertEqual(task["after"], [])
        with patch.object(cli, "ask", side_effect=["/advanced Stack test", "", "@one", "one"]):
            cli.ask_task(self.project(), planned=True)
        stacked = db.find(self.project(), "stack-test")
        self.assertEqual(stacked["after"], [self.first["id"]])
        self.assertEqual(stacked["base"], "main")
        with patch.object(cli, "ask", return_value="   "), patch.object(cli, "launch") as launch:
            cli.ask_task(self.project())
            launch.assert_not_called()

    def test_advanced_retries_only_the_invalid_field(self):
        answers = ["/advanced Keep this draft", "/no/such/checkout", "", "@task",
                   "unknown-branch", "1", "missing", "1, @one"]
        with patch.object(cli, "ask", side_effect=answers) as ask:
            cli.ask_task(self.project(), planned=True)
        self.assertEqual(ask.call_count, len(answers))
        task = db.find(self.project(), "keep-this-draft")
        self.assertEqual(task["prompt"], "Keep this draft")
        self.assertEqual(task["base"], "main")
        self.assertEqual(task["after"], [self.first["id"]])

    def test_advanced_blank_wait_launches_and_esc_cancels(self):
        with patch.object(cli, "ask", side_effect=["/advanced", "Feature", "", "", ""]), patch.object(cli, "launch") as launch:
            cli.ask_task(self.project())
            launch.assert_called_once()
        with patch.object(cli, "ask", side_effect=["/advanced Cancel", "", "", cli.Cancelled()]), self.assertRaises(cli.Cancelled):
            cli.ask_task(self.project())
        self.assertEqual(len(self.project()["tasks"]), 2)

    def test_project_notice_on_start_and_after_promotion(self):
        for role in ("normal", "lead", "private"):
            task = dict(self.first, lead=role == "lead", context="none" if role == "private" else "project")
            text = cli.prompt(self.project(), task)
            self.assertIn("rex-project/SKILL.md", text)
            self.assertIn(self.project()["name"], text)
            self.assertIn(self.first["name"], text)
        config = self.home / ".config/rex"
        config.parent.mkdir()
        config.symlink_to(ROOT / ".config/rex")
        registry = self.home / ".local/state/rex-projects"
        registry.parent.mkdir(parents=True)
        registry.symlink_to(db.ROOT)
        fake = self.home / "rex"
        fake.write_text("""#!/bin/sh
case "$*" in
  *whoami*) echo '{"session_id":"session:demo","block_id":"b","window_id":"w1"}' ;;
  *) echo "$@" ;;
esac
""")
        fake.chmod(0o755)
        env = dict(os.environ, REX_BLOCK="b", PATH=str(self.home) + ":" + os.environ["PATH"])
        output = subprocess.check_output(["sh", str(config / "session-start.sh")], env=env, text=True)
        self.assertIn("--feature-session-naming=false", output)
        self.assertIn(db.notice(self.project(), self.first), output)
        with db.edit() as data:
            db.find(data[self.pid], "one")["main_agent"] = dict(block="b", starting=True)
        thread = "00000000-0000-0000-0000-000000000001"
        subprocess.check_output(["sh", str(config / "session-start.sh")], env=env, text=True,
                                input=json.dumps(dict(session_id=thread)))
        self.assertEqual(db.find(self.project(), "one")["main_agent"]["thread"], thread)
        cmd = [sys.executable, "-B", str(config / "projects.py"), "--joined"]
        self.assertIn("rex-project/SKILL.md", subprocess.check_output(cmd, env=env, text=True))
        self.assertEqual(subprocess.check_output(cmd, env=env, text=True), "")
        env["REX_BLOCK"] = "wrong"
        self.assertNotIn("rex-project/SKILL.md", subprocess.check_output(
            ["sh", str(config / "session-start.sh")], env=env, text=True))

    def test_tab_title_follows_agent_and_preserves_manual_labels(self):
        panes = [dict(window="w1", codex=True, title="Review picker")]
        view = dict(windows=[dict(window_id="w1", label="❓ 🟡 one")])
        with patch.object(att, "run", return_value=json.dumps(view)) as run:
            home.sync_tabs(self.project(), panes)
            run.assert_called_with("rex", "window", "rename", "-s", self.sid, "--", "w1", "❓ 🟡 Review picker")
        self.assertEqual(db.find(self.project(), "one")["tab"], "Review picker")
        view["windows"][0]["label"] = "3 · 👑 ❓ Review picker"
        panes[0]["title"] = "Updated"
        with patch.object(att, "run", return_value=json.dumps(view)) as run:
            home.sync_tabs(self.project(), panes)
            self.assertEqual(run.call_args.args[-1], "3 · 👑 ❓ Updated")
        self.assertEqual(db.find(self.project(), "one")["tab"], "Updated")
        view["windows"][0]["label"] = "3 · Personal"
        panes[0]["title"] = "Other"
        with patch.object(att, "run", return_value=json.dumps(view)) as run:
            home.sync_tabs(self.project(), panes)
            self.assertEqual(run.call_count, 1)

    def test_rename_checks_owner_thread_after_new_in_same_pane(self):
        thread = "00000000-0000-0000-0000-000000000001"
        other = "00000000-0000-0000-0000-000000000002"
        with db.edit() as data:
            project = data[self.pid]
            project["overview"] = "board"
            db.owner(project)["main_agent"] = dict(block="b", thread=thread, revision="r")
        here = dict(block_id="b", session_id=self.sid, window_id="w1")
        registry = self.home / ".local/state/rex-projects"
        registry.parent.mkdir(parents=True)
        registry.symlink_to(db.ROOT)
        fake = self.home / "rex"
        fake.write_text("#!/bin/sh\necho '" + json.dumps(here) + "'\n")
        fake.chmod(0o700)
        env = dict(os.environ, REX_BLOCK="b", CODEX_THREAD_ID=thread, PATH=str(self.home) + ":" + os.environ["PATH"])
        for source, code in ((other, 2), (None, 2), (thread, 0)):
            event = dict(session_id=source, tool_input=dict(command="rex session rename Shared"))
            result = subprocess.run([sys.executable, "-B", db.__file__, "--guard-rename"], env=env,
                                    input=json.dumps(event), text=True, capture_output=True)
            self.assertEqual(result.returncode, code, result.stderr)
        args = cli.parser().parse_args(["rename", "Shared"])
        with patch.object(cli, "identity", return_value=here), patch.object(cli, "rex") as rex, \
                patch.dict(os.environ, CODEX_THREAD_ID=other):
            with self.assertRaisesRegex(ValueError, "project owner"):
                cli.run(args)
            os.environ.pop("CODEX_THREAD_ID")
            with self.assertRaises(ValueError):
                cli.run(args)
            rex.assert_not_called()
            self.assertEqual(self.project()["name"], "demo/project")
            os.environ["CODEX_THREAD_ID"] = thread
            cli.run(args)
            here.update(window_id="board", block_id="overview")
            os.environ.pop("CODEX_THREAD_ID")
            cli.run(args)
            self.assertEqual(rex.call_count, 2)

    def test_rename_guard(self):
        with db.edit() as data:
            p = data[self.pid]
            db.propose(p, "two", "Task", self.repo, "main").update(window="w2")
        who = dict(block_id="b", session_id=self.sid, window_id="w2")
        with patch.object(subprocess, "check_output", return_value=json.dumps(who)):
            for command in ("rex session rename new", "cd dir && rex rename task"):
                with self.assertRaises(SystemExit) as err:
                    db.guard_rename(command, "b")
                self.assertEqual(err.exception.code, 2)
            db.guard_rename("rex window rename new", "b")
        with patch.object(cli, "identity", return_value=who), self.assertRaises(ValueError):
            cli.run(cli.parser().parse_args(["rename", "wrong"]))
        who["window_id"] = "w1"
        with patch.object(subprocess, "check_output", return_value=json.dumps(who)):
            db.guard_rename("rex session rename new", "b")
        with patch.object(cli, "identity", return_value=who), patch.object(cli, "rex"):
            cli.run(cli.parser().parse_args(["rename", "Shared"]))
        self.assertEqual(self.project()["name"], "Shared")
        with db.edit() as data:
            p = data[self.pid]
            lead = db.propose(p, "lead", "Coordinate", self.repo, "main", lead=True)
            lead.update(window="w3")
            self.assertIs(db.owner(p), lead)
            lead.update(finished="finished")
            self.assertEqual(db.owner(p)["name"], "one")

    def test_handoff_filters_rollout(self):
        path = self.home / "messages"
        with path.open("w") as out:
            for role, phase, text in [("user", None, "# AGENTS.md instructions"),
                                      ("user", None, "Fix picker"), ("developer", None, "internal"),
                                      ("assistant", "commentary", "working"),
                                      ("assistant", "final_answer", "Picker fixed")]:
                part = dict(type="input_text" if role == "user" else "output_text", text=text)
                item = dict(type="message", role=role, phase=phase, content=[part])
                print(json.dumps(dict(type="response_item", payload=item)), file=out)
            print(json.dumps(dict(type="response_item", payload={"type":"function_call_output","output":"secret"})), file=out)
            out.write('{"partial"')
        self.assertEqual(handoff.conversation(path), [["user", "Fix picker"], ["assistant", "Picker fixed"]])

    def test_handoff_with_or_without_notes(self):
        for note in ("", "Keep old shortcut"):
            with patch.object(handoff, "source_messages", return_value=[]), patch.object(handoff, "summarize", return_value="Summary") as model:
                result = handoff.generate(self.project(), self.first, note)
                self.assertEqual(result, "Summary")
                self.assertEqual(model.call_args.args[0]["notes"], note)
        with patch.object(handoff, "source_messages", return_value=[]), patch.object(handoff, "summarize", side_effect=OSError):
            fallback = handoff.generate(self.project(), self.first, "Keep old shortcut")
            self.assertIn("Local fallback", fallback)
            self.assertIn("Keep old shortcut", fallback)

    def test_launch_handoff_and_opt_out(self):
        with db.edit() as data:
            p = data[self.pid]
            p["handoff"] = "Shared overview"
            db.propose(p, "two", "Second", self.repo, "main").update(window="w2", source=self.first["id"])
            db.propose(p, "three", "Third", self.repo, "main").update(window="w3", context="none")
        with patch.object(handoff, "generate", return_value="Task summary") as model:
            text = cli.launch_prompt(self.project(), "w2")
            self.assertIn("Task summary", text)
            self.assertIn("Shared overview", text)
            self.assertEqual(model.call_args.args[1]["name"], "one")
            self.assertNotIn("Shared overview", cli.launch_prompt(self.project(), "w3"))
            model.assert_called_once()
        self.assertEqual(db.find(self.project(), "two")["handoff"], "Task summary")

    def test_parallel_writers(self):
        def write(i):
            with db.edit() as data:
                db.decide(data[self.pid], str(i), None)
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(write, range(12)))
        self.assertEqual(self.project()["revision"], 12)
        self.assertEqual(len((db.ROOT / self.pid / "decisions.md").read_text().splitlines()), 12)

    def test_overview_label_keys_restore_last_task(self):
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put, ui.refresh_prs = Mock(), Mock(), Mock()
        ui.loading_prs = None
        ui.screen.getmaxyx.return_value = (24, 90)
        ui.screen.get_wch.side_effect = ["t", *"Docs", "\n", "\x1b", "H", "H", "q"]
        with patch.object(roles, "snapshot", return_value=[]), patch("curses.endwin"), \
                patch.object(cli, "ask", side_effect=AssertionError("unexpected prompt")), \
                patch.object(home, "choose", side_effect=["Hide Docs", "Show Docs"]):
            ui.board(self.pid, None)
        rendered = [call.args[2] for call in ui.put.call_args_list]
        self.assertIn("H to show hidden tasks", rendered)
        self.assertEqual(self.project()["hidden_labels"], [])
        self.assertEqual(self.project()["tasks"][0]["labels"], ["Docs"])

    def test_inline_tags_keep_selection_on_resize(self):
        with db.edit() as data:
            db.set_labels(data[self.pid], self.first["id"], "Docs")
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put = Mock(), Mock()
        ui.screen.getmaxyx.side_effect = [(24, 90), (24, 90), (12, 45), (12, 45)]
        ui.screen.get_wch.side_effect = [board.curses.KEY_DOWN, board.curses.KEY_RESIZE, "\n", "\x1b"]
        ui.edit_tags(self.project(), self.first)
        self.assertEqual(self.project()["tasks"][0]["labels"], [])

    def test_inline_tags_toggle_existing_create_and_keep_other_edits(self):
        with db.edit() as data:
            p = data[self.pid]
            db.set_labels(p, self.first["id"], "Docs")
            db.propose(p, "two", "Second", self.repo, "main")["labels"] = ["Review"]
        directory = home.STATE.parent / "session:other"
        directory.mkdir(parents=True)
        (directory / "group").write_text("Shared\n")
        ui = board.Board.__new__(board.Board)
        ui.screen, ui.put = Mock(), Mock()
        ui.screen.getmaxyx.return_value = (24, 90)

        def keys():
            yield board.curses.KEY_DOWN
            with db.edit() as data:
                db.set_labels(data[self.pid], self.first["id"], "Docs, Work")
            yield from ["\n", board.curses.KEY_DOWN, "\n", *"sha", "\n",
                        *"bad!", "\n", "\x15", *"New tag", "\n", "\x1b"]

        ui.screen.get_wch.side_effect = keys()
        ui.edit_tags(p, p["tasks"][0])
        rendered = [call.args[2] for call in ui.put.call_args_list]
        self.assertIn("✓ Docs", rendered)
        self.assertIn("+ Create New tag", rendered)
        self.assertEqual(self.project()["tasks"][0]["labels"], ["Work", "Review", "Shared", "New tag"])

    def test_overview_treats_mixed_case_tags_as_one_filter(self):
        with db.edit() as data:
            project = data[self.pid]
            project["tasks"][0]["labels"] = ["Docs"]
            db.propose(project, "two", "Second", self.repo, "main")["labels"] = ["docs"]
            project["hidden_labels"] = ["DOCS", "dOcS", "Other"]

        for action, remaining in [("Show Docs", ["Other"]), ("Hide Docs", ["Docs", "Other"])]:
            with patch.object(home, "choose", return_value=action) as choose:
                board.filter_labels(self.project())
            options = choose.call_args.args[0]
            self.assertEqual([opt for opt in options if opt.casefold().endswith(" docs")], [action])
            project = self.project()
            self.assertEqual(project["hidden_labels"], remaining)
            self.assertEqual([db.hidden(project, task) for task in project["tasks"]],
                             [action == "Hide Docs"] * 2)

    def test_show_tag_named_all_is_distinct_from_reset_in_both_menus(self):
        with db.edit() as data:
            db.set_labels(data[self.pid], self.first["id"], "all, Docs")

        def choose(options, prompt):
            choice = next(actions)
            self.assertEqual(options.count(choice), 1)
            return choice

        for menu, hidden in [
            (lambda: home.filter_tags([dict(project=self.project())]), home.hidden_tags),
            (lambda: board.filter_labels(self.project()), lambda: self.project()["hidden_labels"]),
        ]:
            actions = iter(["Hide Docs", "Hide all", "Show all", "Reset filters"])
            with patch.object(home, "choose", side_effect=choose):
                menu()
                menu()
                self.assertCountEqual(hidden(), ["Docs", "all"])
                menu()
                self.assertEqual(hidden(), ["Docs"])
                menu()
                self.assertEqual(hidden(), [])

    def test_project_filters_overlap_and_restore_from_empty(self):
        with db.edit() as data:
            p = data[self.pid]
            db.set_labels(p, self.first["id"], "Docs, backburner, docs")
            self.assertEqual(p["tasks"][0]["labels"], ["Docs", "Backburner"])
        def toggle(choice):
            with patch.object(home, "choose", return_value=choice):
                board.filter_labels(self.project())
        toggle("Hide Docs")
        toggle("Hide Backburner")
        toggle("Show Docs")
        toggle(None)
        p = self.project()
        row = dict(task=p["tasks"][0], state="error", alert=True, panes=[{}])
        self.assertEqual(board.visible_rows(p, [row]), ([], " · 1 hidden · Attention 1"))
        self.assertIn("H", board.actions(p, None)["Project"])
        toggle("Reset filters")
        self.assertEqual(board.visible_rows(self.project(), [row]), ([row], ""))
        self.assertEqual(self.project()["tasks"][0]["window"], "w1")
        db.set_labels(p, self.first["id"], "Docs")
        self.assertFalse(db.hidden(p, row["task"]))
        with self.assertRaises(ValueError):
            db.set_labels(p, self.first["id"], "a,,b")
        db.set_labels(p, self.first["id"], "")
        self.assertEqual(row["task"]["labels"], [])

    def test_global_tags_inherit_without_changing_project_or_task_identity(self):
        folder = home.STATE.parent / self.sid
        folder.mkdir(parents=True)
        (folder / "group").write_text("Personal\nRex")
        pane = dict(id="b1", window="w1", state="blocked", selected=True, rank=1)
        session = dict(session_id=self.sid, label="Demo", panes=[pane])
        ui = home.Home.__new__(home.Home)
        ui.picker, ui.selected = True, [None, None]
        with patch.object(att, "run", return_value=json.dumps([session])):
            ui.all_tasks = home.sessions()
        ui.filter_tasks()
        key = db.cache_id(self.first)
        with patch.object(home, "choose", side_effect=["Docs, Backburner", "Hide Docs", "Hide Rex",
                                                      "Show Docs", "Reset filters", "× Clear tags"]), \
                patch.object(att, "run") as run:
            home.assign_tags(ui.tasks[1], ui.all_tasks)
            self.assertEqual(self.project()["tasks"][0]["labels"], ["Docs", "Backburner"])
            home.filter_tags(ui.all_tasks)
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [self.sid])
            self.assertEqual(board.visible_rows(self.project(), ui.tasks[0]["children"])[0], [])
            home.filter_tags(ui.all_tasks)
            home.filter_tags(ui.all_tasks)
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [])
            ui.query = "Rex"
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [self.sid, key])
            self.assertTrue(all(row["hidden"] for row in ui.tasks))
            self.assertEqual(board.visible_rows(self.project(), [ui.tasks[1]])[0], [])
            home.filter_tags(ui.all_tasks)
            home.assign_tags(ui.tasks[1], ui.all_tasks)
            self.assertEqual(home.session_tags(self.sid), ["Personal", "Rex"])
            self.assertEqual(self.project()["tasks"][0]["labels"], [])
            ui.query = ""
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [self.sid, key])
            self.assertEqual(ui.tasks[1]["window"], "w1")
            run.assert_not_called()

    def test_hidden_task_remains_searchable_and_contributes_alerts(self):
        with db.edit() as data:
            p = data[self.pid]
            db.set_labels(p, self.first["id"], "Docs")
            p["hidden_labels"] = ["Docs"]
        pane = dict(id="b1", window="w1", state="blocked", selected=True, rank=1)
        session = dict(session_id=self.sid, label="Demo", panes=[pane])
        ui = home.Home.__new__(home.Home)
        ui.selected, ui.expanded = [None, None], {self.sid}
        ui.prefs, ui.discovered = dict(pins=[], recent=[]), []
        with patch.object(att, "run", return_value=json.dumps([session])), \
                patch.object(home, "snapshot_label", return_value=("PR alert", "!", True)):
            ui.all_tasks = home.sessions()
        for ui.picker in (False, True):
            ui.query = ""
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [self.sid])
            self.assertTrue(ui.tasks[0]["alert"])
            self.assertEqual(ui.tasks[0]["state"], "blocked")
            self.assertIn("1 hidden", ui.tasks[0]["label"])
            ui.query = "Docs"
            ui.filter_tasks()
            self.assertEqual(ui.ids[1], [db.cache_id(self.first)])
            self.assertIn("(hidden)", ui.tasks[0]["label"])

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

    def checkout(self):
        root = self.home / ".worktrees/sample-two"
        cli.git(self.repo, "worktree", "add", "-q", "-b", "two", str(root))
        with db.edit() as data:
            task = db.propose(data[self.pid], "two", "Second", self.repo, "main")
            task.update(window="w2", root=str(root), branch="two")
        return root

    @contextmanager
    def close_tabs(self, pid=None):
        tabs = {"w1": {}, "w2": {"layers": [{"blocks": [{"block_id": "b"}]}]}}
        panes = [dict(window="w2", id="b", pid=pid, codex=bool(pid))]
        with patch.object(cli, "windows", return_value=tabs), patch.object(close_ui, "current_panes", return_value=panes):
            yield tabs, panes

    def test_safe_cleanup_checks_lock_before_hook_and_local_files_after(self):
        root = self.checkout()
        hook = Path(self.repo) / ".tmux-window.sh"
        hook.write_text('ondestroy() { echo saved > "$1/local.dat"; }\n"$@"\n')
        (Path(self.repo) / ".git/info/exclude").write_text("local.dat\n")
        command = [ROOT / "scripts/cleanwt", "--safe", root]
        cli.git(self.repo, "worktree", "lock", str(root))
        result = subprocess.run(command, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("locked", result.stderr)
        self.assertFalse((root / "local.dat").exists())
        cli.git(self.repo, "worktree", "unlock", str(root))
        result = subprocess.run(command, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("local files", result.stderr)
        self.assertEqual((root / "local.dat").read_text(), "saved\n")
        self.assertEqual(cli.git(root, "status", "--porcelain"), "")

    def test_changed_panes_or_agents_abort_before_close(self):
        root = self.checkout()
        for change in ("added", "replaced", "new agent", "changed pid", "unknown pid", "new turn", "agent exited"):
            with self.subTest(change=change), self.close_tabs(pid=45) as (tabs, panes), \
                    patch.object(cli, "rex") as rex, patch.object(close_ui, "confirm", return_value="y"):
                original = close_ui.identities(panes, "w2")
                if change == "added":
                    tabs["w2"]["layers"][0]["blocks"].append({"block_id": "extra"})
                elif change == "replaced":
                    panes[0]["id"] = "new"
                elif change == "new agent":
                    original["b"] = None
                elif change == "changed pid":
                    panes[0]["pid"] = 46
                elif change == "unknown pid":
                    panes[0]["pid"] = None
                elif change == "new turn":
                    original["b"]["busy"] = False
                    panes[0]["state"] = "working"
                else:
                    panes[0]["codex"] = False
                with patch.object(close_ui, "users", return_value=(["Original"], [], original)):
                    with self.assertRaisesRegex(ValueError, "Review the tab again"):
                        cli.confirm_close(self.sid, "w2")
                rex.assert_not_called()
                self.assertTrue(root.exists())
                self.assertEqual(db.find(self.project(), "two")["window"], "w2")

    def test_close_only_preserves_lead_blockers_and_relaunch(self):
        root = self.checkout()
        (root / "draft").write_text("pending")
        with db.edit() as data:
            p = data[self.pid]
            db.find(p, "two")["lead"] = True
            plan = db.propose(p, "extra", "Extra", self.repo, "main")
            db.change_claim(p, plan, db.find(p, "two"), "claim")
            db.propose(p, "next", "Depends on two", self.repo, "main", ["two"])
        with self.close_tabs(), patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(close_ui, "confirm", return_value="c") as confirm, patch.object(cli, "rex") as rex:
            cli.confirm_close(self.sid, "w2")
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
        rows, action, _ = confirm.call_args.args
        self.assertEqual(action, "Finish task + close tab + keep worktree")
        self.assertIn((close_ui.ACCENT, "UNBLOCK", "next"), rows)
        self.assertIn((close_ui.ACCENT, "REMOVE", "Project lead role"), rows)
        kept = list(close_ui.close_only_rows(rows))
        self.assertIn((close_ui.KEEP, "KEEP", "Project lead role"), kept)
        self.assertFalse(any(tag == "UNBLOCK" for _, tag, _ in kept))
        p = self.project()
        self.assertEqual(db.leader(p)["name"], "two")
        self.assertIn((close_ui.KEEP, "KEEP", "Unfinished claim on extra"), kept)
        self.assertEqual(db.find(p, "extra")["claimed_by"], db.leader(p)["id"])
        self.assertNotIn("window", db.leader(p))
        self.assertEqual(db.blockers(p, db.find(p, "next")), ["two"])
        with patch.object(cli, "windows", return_value={"w1": {}}), patch.object(cli, "rex", return_value='{"window_id":"w3"}'):
            cli.launch(self.pid, "two", False)
        self.assertEqual(db.leader(self.project())["window"], "w3")
        self.assertEqual((root / "draft").read_text(), "pending")

    def test_review_distinguishes_agents_and_shared_subdirectories(self):
        root = self.checkout()
        sessions = [
            dict(session_id=self.sid, label="Project", panes=[
                dict(window="w2", id="b", pid=45, codex=True, label="First agent", state="working", cwd=str(root)),
                dict(window="w1", cwd=self.repo)]),
            dict(session_id="elsewhere", label="Sibling session", panes=[
                dict(window="other", codex=True, label="Review agent", state="idle", cwd=str(root / "src")),
                dict(window="unrelated", cwd=str(root) + "-copy")])]
        info = dict(windows=[dict(window_id="other", label="Tests")])
        with patch.object(att, "run", side_effect=[json.dumps(sessions), json.dumps(info)]):
            closing, staying, reviewed = close_ui.users(db.read(), self.sid, "w2", root, "")
        self.assertEqual(closing, ["Codex   First agent  ·  working"])
        self.assertEqual(staying, ["Sibling session  /  Tests  ·  Codex   Review agent  ·  idle"])
        with self.close_tabs(pid=45), \
                patch.object(close_ui, "users", return_value=(closing, staying, reviewed)), \
                patch.object(close_ui, "confirm", return_value="y") as confirm, patch.object(cli, "rex"):
            cli.confirm_close(self.sid, "w2")
        self.assertIn("keep worktree", confirm.call_args.args[1])
        self.assertTrue(confirm.call_args.kwargs["warning"])
        self.assertTrue(db.find(self.project(), "two")["finished"])
        self.assertTrue(root.exists())

    def test_close_lists_only_selected_task_prs(self):
        folder = att.session_dir(db.cache_id(self.first))
        url = "https://github.com/team/api/pull/7"
        prs = [dict(url=url, state="MERGED", title="Ship"),
               dict(url=url.replace("api", "web"), state="OPEN", checksState="FAILED", ci="CI failed 1/2",
                    review="Changes requested", title="Fix\nlayout")]
        (folder / "snapshot.json").write_text(json.dumps(dict(prs=prs, stale=False)))
        (folder / "old.url").write_text(url.lower())
        (folder / "new.url").write_text(url + "1")
        (att.session_dir(self.sid) / "other.url").write_text(url + "2")
        rows = close_ui.review("Review", self.project(), None, None, None, [], [], False,
                               self.first, sid=self.sid)
        lines = [line for _, _, line in close_ui.render(close_ui.close_only_rows(rows), 100)]
        self.assertEqual([line for line in lines if "team/" in line], [
            "🟣 Merged  team/api#7 · Ship",
            "🟡 Open  team/web#7 · CI failed 1/2  Changes requested · Fix layout",
            "Unknown  team/api#71 · Awaiting refresh"])

    def test_close_uses_shared_pr_status_cases(self):
        cases = json.loads((ROOT / "tests/rex-pr-status.json").read_text())
        snapshot = att.session_dir(self.sid) / "snapshot.json"
        for case in cases:
            with self.subTest(case=case["name"]):
                prs = case["prs"]
                snapshot.write_text(json.dumps(dict(prs=prs, stale=case["stale"])))
                rows = close_ui.review("Review", None, None, None, None, [], [], True, None, sid=self.sid)
                lines = [line for _, _, line in rows if "team/app#" in line]
                self.assertEqual(len(lines), len(prs))
                for pr, icon, line in zip(prs, case["icons"], lines, strict=True):
                    state = "Unknown" if pr["state"] == "?" else att.pr_state(pr)
                    expected = f"{icon} {state}  team/app#{pr['number']}".lstrip()
                    self.assertEqual(line.split(" · ", 1)[0], expected)

    def test_close_missing_or_stale_history(self):
        snapshot = att.session_dir(self.sid) / "snapshot.json"
        self.assertEqual(close_ui.pr_rows(self.sid), [])
        pr = dict(url="https://github.com/team/app/pull/5", state="MERGED")
        snapshot.write_text(json.dumps(dict(prs=[pr], stale=True)))
        rows = close_ui.pr_rows(self.sid)
        self.assertIn("STALE", rows[1][2])
        self.assertEqual(rows[-1][2], "Merged  team/app#5")
        snapshot.write_text("{")
        self.assertEqual(close_ui.pr_rows(self.sid)[-1][2], "Pull request status unavailable")

    def test_review_uses_one_verb_per_action(self):
        def actions(rows):
            return [tag for _, tag, _ in rows if tag]

        root = self.home / "repo"
        rows = close_ui.review("Review", self.project(), root, "topic", None, ["Codex"], [], False, self.first)
        self.assertEqual(actions(rows), ["CLOSE", "KEEP", "DELETE", "KEEP", "STOP"])
        kept = list(close_ui.close_only_rows(rows))
        self.assertEqual(actions(kept), ["CLOSE", "KEEP", "KEEP", "KEEP", "STOP"])
        self.assertFalse(any("unused" in text for _, _, text in kept))
        shared = close_ui.review("Review", self.project(), root, "topic", "shared", ["Codex"], ["Sibling"], False, self.first)
        self.assertNotIn("DELETE", actions(shared))
        self.assertEqual(shared[-1], (close_ui.KEEP, "KEEP", "Sibling"))

    def test_review_names_only_plans_that_can_start_after_finishing(self):
        p = self.project()
        task = db.find(p, "one")
        db.propose(p, "another", "Other blocker", self.repo, "main")
        db.propose(p, "tests", "Run tests", self.repo, "main", ["one"])
        db.propose(p, "deploy", "Deploy", self.repo, "main", ["one", "another"])
        db.propose(p, "old", "Cancelled", self.repo, "main", ["one"])["finished"] = "cancelled"

        def unblocked():
            rows = close_ui.review("Review", p, None, None, None, [], [], False, task)
            return [name for _, tag, name in rows if tag == "UNBLOCK"]

        self.assertEqual(unblocked(), ["tests"])
        task["ready"] = True
        self.assertEqual(unblocked(), [])

    def test_routine_cleanup_has_no_danger_colors(self):
        rows = close_ui.review("Review", self.project(), self.home / "repo", "topic", None,
                               ["Terminal"], [], False, self.first)
        self.assertTrue(all(color in (0, close_ui.ACCENT, close_ui.KEEP) for color, _, _ in rows))
        screen = Mock()
        screen.getmaxyx.return_value = (24, 90)
        for colors, red in [(8, 1), (256, 203)]:
            screen.get_wch.side_effect = ["y"]
            with patch("curses.curs_set"), patch("curses.set_escdelay"), patch("curses.has_colors", return_value=True), \
                    patch("curses.use_default_colors"), patch("curses.COLORS", colors, create=True), \
                    patch("curses.init_pair") as init, patch("curses.color_pair", return_value=0):
                close_ui.choose(screen, rows, close_ui.action_label(self.first, True))
                self.assertNotIn(red, [call.args[1] for call in init.call_args_list])

    def test_unfinished_claim_warns_before_any_input(self):
        self.checkout()
        self.claim_plans("project-pr-view")
        screen = Mock()
        screen.getmaxyx.return_value = (24, 80)
        for colors, red in [(8, 1), (256, 203)]:
            screen.reset_mock()
            screen.get_wch.return_value = "\x1b"
            with self.close_tabs(), patch.object(cli, "rex") as rex, patch("curses.curs_set"), \
                    patch("curses.set_escdelay"), patch("curses.has_colors", return_value=True), \
                    patch("curses.use_default_colors"), patch("curses.COLORS", colors, create=True), \
                    patch("curses.init_pair") as init, patch("curses.color_pair", side_effect=lambda i: i), \
                    patch("curses.A_BOLD", 8, create=True), \
                    patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})):
                cli.confirm_close(self.sid, "w2", screen=screen)
                rex.assert_not_called()
                init.assert_any_call(close_ui.ALERT, red, -1)
                screen.addstr.assert_any_call(ANY, ANY, "Unfinished claim on project-pr-view", close_ui.ALERT | 8)
                screen.addstr.assert_any_call(ANY, ANY, "[y] Review claims before finishing", ANY)
                screen.addstr.assert_any_call(ANY, ANY, close_ui.ASK_OWNER, ANY)
                screen.get_wch.side_effect = ["a"]
                with patch.object(roles, "ask_owner", return_value="received") as request:
                    self.assertEqual(cli.confirm_close(self.sid, "w2", screen=screen), "received")
                    request.assert_called_once()
                    rex.assert_not_called()
                screen.get_wch.side_effect = None

    def test_close_only_and_narrow_review(self):
        root = self.checkout()
        with self.close_tabs(), \
                patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(close_ui, "confirm", return_value="c") as confirm, patch.object(cli, "rex"):
            cli.confirm_close(self.sid, "w2")
        rows, action, _ = confirm.call_args.args
        self.assertEqual(action, "Finish task + close tab + delete worktree")
        self.assertNotIn("finished", db.find(self.project(), "two"))
        self.assertTrue(root.exists())
        lines = list(close_ui.render(rows, 25))
        self.assertTrue(all(len(prefix + text) <= 25 for _, prefix, text in lines))
        self.assertIn("~/.worktrees/sample-two", "".join(text for _, _, text in lines))
        screen = Mock()
        screen.getmaxyx.return_value = (12, 40)
        with patch("curses.curs_set"), patch("curses.set_escdelay"), patch("curses.has_colors", return_value=False):
            self.assertFalse(confirm.call_args.kwargs["warning"])
            for keys, result in [(["\x1b"], ""), (["j", "c", "\n"], "c"), (["y"], "y"), (["Y"], "y")]:
                screen.get_wch.side_effect = keys
                self.assertEqual(close_ui.choose(screen, rows, action), result)
            for keys, result in [(["y", "\x1b"], ""), (["y", "\n"], "y")]:
                screen.get_wch.side_effect = keys
                self.assertEqual(close_ui.choose(screen, rows, action, warning="Interrupt Codex"), result)

    def test_dirty_worktree_requires_enter_but_ignored_files_do_not(self):
        root = self.checkout()
        (Path(self.repo) / ".git/info/exclude").write_text("cache.dat\n")
        (root / "cache.dat").write_text("ignored")
        screen = Mock()
        screen.getmaxyx.return_value = (24, 100)
        with self.close_tabs(), patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(cli, "rex") as rex, patch("curses.curs_set"), patch("curses.set_escdelay"), \
                patch("curses.has_colors", return_value=False):
            self.assertFalse(cli.worktree_warning(root))
            data = db.read()
            self.assertEqual(cli.keep_reason(data, db.find(data[self.pid], "two"), root), "Ignored files only")
            draft = root / "draft"
            draft.write_text("new")
            for stage in ("untracked", "staged", "modified"):
                if stage == "staged":
                    cli.git(root, "add", "draft")
                elif stage == "modified":
                    cli.git(root, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                            "-c", "commit.gpgsign=false", "commit", "-qm", "draft")
                    draft.write_text("changed")
                screen.get_wch.side_effect = ["y", "\x1b"]
                cli.confirm_close(self.sid, "w2", screen=screen)
                rex.assert_not_called()
            screen.get_wch.side_effect = ["y", "\n"]
            cli.confirm_close(self.sid, "w2", screen=screen)
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
            self.assertEqual(draft.read_text(), "changed")

    def test_dirty_after_review_cancels_quick_close(self):
        root = self.checkout()
        def changed(*args, **kwargs):
            self.assertFalse(kwargs["warning"])
            (root / "draft").write_text("late edit")
            return "y"
        with self.close_tabs(), patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(cli, "rex") as rex, patch.object(close_ui, "confirm", side_effect=changed):
            with self.assertRaisesRegex(ValueError, "Git status changed"):
                cli.confirm_close(self.sid, "w2")
            rex.assert_not_called()

    def test_close_from_layer(self):
        self.check_layer(False)

    def test_close_with_claim_from_layer(self):
        self.check_layer(True)

    def check_layer(self, claimed):
        registry = self.home / ".local/state/rex-projects"
        registry.parent.mkdir(parents=True)
        registry.symlink_to(db.ROOT)
        root = self.checkout()
        fake = self.home / "rex"
        fake.write_text("""#!/bin/sh
case "$1 $2" in
  'whoami --json') echo '{"block_id":"b2","window_id":"w2","session_id":"session:demo"}' ;;
  'session inspect') echo '{"windows":[{"window_id":"w1"},{"window_id":"w2","label":"Review","layers":[{"blocks":[{"block_id":"b"},{"block_id":"b2"}]}]}]}' ;;
  'do -s') echo '[{"window":"w2","id":"b","codex":true,"pid":45,"state":"idle"}]' ;;
  'do '*) echo '[{"session_id":"session:demo","panes":[{"window":"w2","id":"b","codex":true,"pid":45,"label":"Review","state":"idle"}]}]' ;;
  'window close') echo "$@" >>"$HOME/closed" ;;
  *) exit 3 ;;
esac
""")
        fake.chmod(0o700)
        env = dict(os.environ, PATH=str(self.home) + ":" + os.environ["PATH"], REX_BLOCK="b2")
        def close(answer):
            return subprocess.run(["rex-project", "_close"], cwd=root, env=env, text=True,
                                  input=answer, capture_output=True, check=True).stdout
        self.assertIn("CLOSE   Tab · Review", close("\n"))
        self.assertFalse((self.home / "closed").exists())
        if claimed:
            self.claim_plans("extra")
            initial = close("\n")
            self.assertIn("Unfinished claim on extra", initial)
            self.assertIn(close_ui.ASK_OWNER, initial)
            self.assertIn("CLAIM   extra", close("y\n\x1b\n"))
            self.assertFalse((self.home / "closed").exists())
        self.assertIn("Finish task", close("c\n"))
        if claimed:
            self.assertEqual(db.claim_label(self.project(), db.find(self.project(), "extra")), "Claimed by two")
        self.assertEqual((self.home / "closed").read_text(), "window close -s session:demo w2\n")
        self.assertTrue(root.exists())
        self.assertNotIn("window", db.find(self.project(), "two"))
        self.assertNotIn("finished", db.find(self.project(), "two"))
        with db.edit() as data:
            db.find(data[self.pid], "two")["window"] = "w2"
        (self.home / "closed").write_text("")
        self.assertIn("KEEP    Project · demo/project · all other tabs", close("y\nf\n" if claimed else "y\n"))
        if claimed:
            self.assertEqual(db.claim_label(self.project(), db.find(self.project(), "extra")), "Completed by two")
        self.assertEqual((self.home / "closed").read_text(), "window close -s session:demo w2\n")
        self.assertFalse(root.exists())
        self.assertEqual(db.find(self.project(), "one")["window"], "w1")
        self.assertTrue(db.find(self.project(), "two")["finished"])
        self.assertTrue(cli.git(self.repo, "branch", "--list", "two"))

    def test_last_tab_opens_overview_first(self):
        tabs = {"w1": {"layers": [{"blocks": [{"block_id": "b"}]}]}}
        def rex(*args):
            if args[:2] == ("window", "new"):
                tabs["board"] = {}
                return '{"window_id":"board"}'
            if args[:2] == ("window", "close"):
                self.assertIn("board", tabs)
                del tabs[args[-1]]
        with patch.object(cli, "windows", return_value=tabs), patch.object(cli, "rex", side_effect=rex), \
                patch.object(close_ui, "current_panes", return_value=[dict(window="w1", id="b")]):
            cli.finish(self.sid, "w1", self.repo, {"b": None})
            self.assertEqual(list(tabs), ["board"])
            with self.assertRaises(ValueError):
                cli.confirm_close(self.sid, "board")
        self.assertEqual(self.project()["overview"], "board")
        self.assertTrue(Path(self.repo).exists())

    def test_failed_close_keeps_task_and_checkout(self):
        root = self.checkout()
        with self.close_tabs(), patch.object(cli, "rex", side_effect=ValueError):
            with self.assertRaises(ValueError):
                cli.finish(self.sid, "w2", root, {"b": None})
        self.assertTrue(root.exists())
        self.assertEqual(db.find(self.project(), "two")["window"], "w2")

    def test_protected_checkout(self):
        root = self.checkout()
        data = db.read()
        task = db.find(data[self.pid], "two")
        link = self.home / ".config/rex/init.lua"
        link.parent.mkdir(parents=True)
        link.symlink_to(root / "init.lua")
        self.assertIn("live link", cli.keep_reason(data, task, root))
        link.unlink()
        other = db.create(data, "other", "other", self.repo)
        db.propose(other, "shared", "Existing agent", self.repo, "main").update(root=str(root))
        self.assertIn("another task", cli.keep_reason(data, task, root))
        (root / "draft").write_text("pending")
        with self.close_tabs(), patch.object(cli, "rex") as rex:
            cli.finish(self.sid, "w2", root, {"b": None})
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
        self.assertEqual((root / "draft").read_text(), "pending")

    def claim_plans(self, *names):
        with db.edit() as data:
            p = data[self.pid]
            for name in names:
                plan = db.propose(p, name, "Extra", self.repo, "main")
                db.change_claim(p, plan, db.find(p, "two"), "claim")

    def test_claim_prompt_and_close_guards(self):
        root = self.checkout()
        self.claim_plans("alpha", "beta")
        (root / "draft").write_text("dirty")
        screen = Mock()
        screen.getmaxyx.return_value = (24, 80)
        with self.close_tabs(), patch.object(cli, "rex") as rex, patch("curses.curs_set"), \
                patch("curses.set_escdelay"), patch("curses.has_colors", return_value=False), \
                patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})):
            for keys in ("yf\x1b", "y\n\x1b"):
                screen.get_wch.side_effect = list(keys)
                cli.confirm_close(self.sid, "w2", screen=screen)
                rex.assert_not_called()
                for name in ("alpha", "beta"):
                    self.assertEqual(db.claim_label(self.project(), db.find(self.project(), name)), "Claimed by two")
            screen.get_wch.side_effect = list("y\nf")
            cli.confirm_close(self.sid, "w2", screen=screen)
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
        p = self.project()
        for name in ("alpha", "beta"):
            self.assertEqual(db.claim_label(p, db.find(p, name)), "Completed by two")
        self.assertTrue(db.find(p, "two")["finished"])
        self.assertTrue((root / "draft").exists())

    def test_claim_changes_during_close(self):
        self.checkout()
        def change(*args, **kwargs):
            if kwargs.get("claims"):
                self.claim_plans("late")
            elif not cli.outstanding(self.project(), db.find(self.project(), "two")):
                self.claim_plans("first")
            return "f" if kwargs.get("claims") else "y"
        with self.close_tabs(), patch.object(cli, "rex") as rex, \
                patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(close_ui, "confirm", side_effect=change):
            for _ in range(2):
                with self.assertRaisesRegex(ValueError, "Claims changed"):
                    cli.confirm_close(self.sid, "w2")
            rex.assert_not_called()
        p = self.project()
        self.assertEqual(set(cli.outstanding(p, db.find(p, "two")).values()), {"first", "late"})

    def test_failed_close_preserves_claims(self):
        root = self.checkout()
        self.claim_plans("extra")
        p = self.project()
        claims = cli.outstanding(p, db.find(p, "two"))
        with self.close_tabs(), patch.object(cli, "rex", side_effect=ValueError("close failed")):
            for action in ("complete", "release"):
                with self.assertRaisesRegex(ValueError, "close failed"):
                    cli.finish(self.sid, "w2", root, {"b": None}, claims=claims, resolution=action)
                self.assertEqual(self.project(), p)

    def test_ask_claim_owner_never_closes(self):
        self.checkout()
        self.claim_plans("extra")
        pane = dict(id="b", window="w2", codex=True, pid=42, thread="thread")
        users = (["Agent"], [], {"b": dict(pid=42, busy=False)})
        with self.close_tabs(), patch.object(cli, "rex") as rex, patch.object(close_ui, "users", return_value=users), \
                patch.object(close_ui, "confirm", side_effect=["y", "a"] * 5), \
                patch.object(roles, "snapshot", return_value=[pane]), patch.object(roles.agents, "annotate"), \
                patch.object(roles.delivery, "Delivery") as attempt, patch.object(roles.delivery, "outcome") as outcome, \
                patch.object(roles.review, "deliver") as deliver:
            attempt.return_value.key = "receipt"
            for status, expected in [("verified received", "received"), ("submitted", "rex-agent status receipt")]:
                outcome.return_value = dict(status=status)
                self.assertIn(expected, cli.confirm_close(self.sid, "w2"))
                deliver.assert_called_with(self.sid, "b", 42, ANY, "thread", transition=ANY)
            deliver.side_effect = ValueError("draft")
            attempt.return_value.attempted = True
            self.assertIn("Unconfirmed", cli.confirm_close(self.sid, "w2"))
            attempt.return_value.attempted = False
            with self.assertRaisesRegex(ValueError, "not sent"):
                cli.confirm_close(self.sid, "w2")
            pane["pid"] = 43
            with self.assertRaisesRegex(ValueError, "Cannot verify"):
                cli.confirm_close(self.sid, "w2")
            self.assertEqual(deliver.call_count, 4)
            rex.assert_not_called()
        p = self.project()
        self.assertEqual(db.find(p, "two")["window"], "w2")
        self.assertEqual(db.claim_label(p, db.find(p, "extra")), "Claimed by two")

    def test_finish_releases_only_unfinished_claims(self):
        root = self.checkout()
        with db.edit() as data:
            p = data[self.pid]
            actor = db.find(p, "two")
            for name in ("open", "done"):
                plan = db.propose(p, name, "Extra", self.repo, "main")
                db.change_claim(p, plan, actor, "claim")
            db.change_claim(p, plan, actor, "complete")
        with self.close_tabs(), patch.object(cli, "rex"), patch.object(cli, "in_use", return_value=True), \
                patch.object(close_ui, "users", return_value=(["Terminal"], [], {"b": None})), \
                patch.object(close_ui, "confirm", side_effect=["y", "r"]) as confirm:
            cli.confirm_close(self.sid, "w2")
            self.assertEqual(confirm.call_args.args[0], [(close_ui.ALERT, "CLAIM", "open")])
        p = self.project()
        self.assertNotIn("claimed_by", db.find(p, "open"))
        self.assertEqual(db.claim_label(p, db.find(p, "done")), "Completed by two")

    def test_missing_process_inventory_keeps_checkout(self):
        root = self.checkout()
        with self.close_tabs(), patch.object(cli, "rex"), \
                patch.object(cli, "in_use", side_effect=OSError):
            cli.finish(self.sid, "w2", root, {"b": None})
        self.assertTrue(root.exists())
        self.assertTrue(db.find(self.project(), "two")["finished"])

    def test_process_in_subdirectory_preserves_checkout(self):
        root = self.checkout()
        subdir = root / "sub"
        subdir.mkdir()
        with subprocess.Popen(["sleep", "30"], cwd=subdir) as agent:
            try:
                with self.close_tabs(), patch.object(cli, "rex"):
                    cli.finish(self.sid, "w2", root, {"b": None})
            finally:
                agent.terminate()
        self.assertTrue(root.exists())
        self.assertIn("another process", self.project()["events"][-1]["message"])

    def test_real_worktree_retry_and_cleanup(self):
        key = cli.plan(self.pid, "two", "Second", self.repo, "@one", [])
        with patch.object(cli, "windows", return_value={"w1": {}}), patch.object(cli, "rex", side_effect=ValueError("offline")):
            with self.assertRaisesRegex(ValueError, "offline"):
                cli.launch(self.pid, key, False)
        root = db.find(self.project(), key)["root"]
        self.assertEqual(cli.git(root, "rev-parse", "HEAD"), cli.git(self.repo, "rev-parse", "main"))
        with patch.object(cli, "windows", return_value={"w1": {}}), patch.object(cli, "rex", return_value='{"window_id":"w2"}'):
            cli.launch(self.pid, key, False)
        with self.close_tabs(), patch.object(cli, "rex") as rex:
            with self.assertRaises(ValueError):
                cli.finish(self.sid, "w1", root, {"b": None})
            self.assertTrue(Path(root).exists())
            cli.finish(self.sid, "w2", root, {"b": None})
            rex.assert_called_once_with("window", "close", "-s", self.sid, "w2")
        self.assertFalse(Path(root).exists())
        self.assertEqual(db.find(self.project(), "one")["window"], "w1")
        self.assertTrue(db.find(self.project(), key)["finished"])


if __name__ == "__main__":
    unittest.main()
